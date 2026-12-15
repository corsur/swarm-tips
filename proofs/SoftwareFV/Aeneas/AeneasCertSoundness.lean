/-
Copyright (c) 2026 Swarm Tips Research. All rights reserved.
Authors: corsur

End-to-end `ℝ`-soundness verification of the Aeneas-extracted dyadic-rational
interval arithmetic and 1D IVT + Krawczyk polynomial root-certificate checker
in `AeneasCert.lean`.

## Trusted Computing Base (TCB)
This proof verifies the Aeneas-extracted Lean 4 model (`AeneasCert.lean`)
against exact `ℚ` and `ℝ` polynomial semantics (`Polynomial ℝ`, IVT, MVT,
and Rolle's theorem from Mathlib). The full trust chain from Rust source
(`crates/aeneas-cert/src/lib.rs`) to executed binary includes:
1. `rustc` (Rust compilation of `#![no_std]` source to machine code),
2. `Charon` (extraction of Rust MIR to LLBC),
3. `Aeneas` (translation of LLBC to `AeneasCert.lean` and its `Aeneas` stdlib),
4. Lean 4 and independent external kernel checkers (`con-leche`, `con-ron`,
   `nanoda_bin`) verifying this proof module under standard axioms
   `{propext, Classical.choice, Quot.sound}`.

Note: `aeneas-cert` is pre-audit; this companion proof does not alter
`AeneasCert.lean` or claim end-to-end compiler verification of `rustc`.
-/
import Aeneas
import AeneasCert
import Mathlib.Data.Rat.Defs
import Mathlib.Algebra.Polynomial.Derivative
import Mathlib.Analysis.Calculus.Deriv.Polynomial
import Mathlib.Analysis.Calculus.Deriv.MeanValue
import Mathlib.Analysis.Calculus.LocalExtr.Rolle
import Mathlib.Topology.Order.IntermediateValue
import Mathlib.Tactic.Linarith
import Mathlib.Tactic.Ring
import Mathlib.Tactic.NormNum

open Aeneas Aeneas.Std Result ControlFlow Error
open aeneas_cert

/-! ## 1. Exact `ℚ` and `ℝ` Denotations (`BH-01` Contract) -/

namespace aeneas_cert

/-- Valid dyadic exponent invariant: `e ∈ [-60, 60]`. -/
def Dyadic.Valid (d : aeneas_cert.Dyadic) : Prop :=
  (-60 : ℤ) ≤ d.e.val ∧ d.e.val ≤ (60 : ℤ)

/-- Exact rational value of a dyadic rational `m * 2^e`. -/
def Dyadic.toRat (d : aeneas_cert.Dyadic) : ℚ :=
  (d.m.val : ℚ) * (2 : ℚ) ^ (d.e.val : ℤ)

/-- Exact real value of a dyadic rational. -/
noncomputable def Dyadic.toReal (d : aeneas_cert.Dyadic) : ℝ :=
  (d.toRat : ℝ)

/-- Valid closed interval invariant: valid endpoints and `lo ≤ hi`. -/
def Interval.Valid (iv : Interval) : Prop :=
  Dyadic.Valid iv.lo ∧ Dyadic.Valid iv.hi ∧ iv.lo.toRat ≤ iv.hi.toRat

/-- Membership of a rational number in a closed dyadic interval. -/
def Interval.memRat (x : ℚ) (iv : Interval) : Prop :=
  iv.lo.toRat ≤ x ∧ x ≤ iv.hi.toRat

/-- Membership of a real number in a closed dyadic interval. -/
def Interval.memReal (x : ℝ) (iv : Interval) : Prop :=
  iv.lo.toReal ≤ x ∧ x ≤ iv.hi.toReal

/-- Strict `0..=deg` real polynomial represented by the first `deg + 1` slots of `coeffs`. -/
noncomputable def polyOfCoeffs (coeffs : Array aeneas_cert.Dyadic 8#usize) (deg : ℕ) :
    Polynomial ℝ :=
  ∑ k ∈ Finset.range (deg + 1),
    Polynomial.C
      (if h : k < 8 then (coeffs.val[k]'(by rw [coeffs.property]; exact h)).toReal else 0) *
      Polynomial.X ^ k

end aeneas_cert

namespace AeneasCertSoundness

/-! ## 2. Basic WP, `optPost`, `try_branch`, Checked-Op, Cast, and Shift Helpers -/

/-- Postcondition lift for fallible `Option`-returning functions (`none` is always safe). -/
def optPost {α : Type _} (P : α → Prop) : Option α → Prop
  | none => True
  | some x => P x

@[simp] theorem optPost_none {α : Type _} {P : α → Prop} : optPost P none = True := rfl
@[simp] theorem optPost_some {α : Type _} {P : α → Prop} (x : α) : optPost P (some x) = P x := rfl

theorem optPost_mono {α : Type _} {P Q : α → Prop} (h : ∀ x, P x → Q x) :
    ∀ o, optPost P o → optPost Q o
  | none, _ => trivial
  | some x, hx => h x hx

theorem spec_iff_exists_ok {α : Type _} {m : Result α} {p : α → Prop} :
    WP.spec m p ↔ ∃ r, m = ok r ∧ p r := by
  constructor
  · intro h
    cases m using Result.cases with
    | ret r => exact ⟨r, rfl, (WP.spec_ok r).mp h⟩
    | vis i k => exact False.elim ((WP.spec_vis i k).mp h)
    | div => exact False.elim (WP.spec_div.mp h)
  · rintro ⟨r, rfl, hr⟩
    exact (WP.spec_ok r).mpr hr

theorem eq_ok_of_spec_eq {α : Type _} {m : Result α} {v : α}
    (h : m ⦃ r => r = v ⦄) : m = ok v := by
  rcases spec_iff_exists_ok.mp h with ⟨r, hr, rfl⟩
  exact hr

theorem spec_of_eq_ok {α : Type _} {m : Result α} {v : α} {p : α → Prop}
    (hm : m ⦃ p ⦄) (heq : m = ok v) : p v := by
  rw [heq] at hm
  exact (WP.spec_ok v).mp hm

/-- Generic specification combinator for Rust `?` (`Try::branch` + `FromResidual`) on `Option`. -/
theorem try_branch_spec {α β : Type _} {m : Result (Option α)} {P : α → Prop}
    {k : core.ops.control_flow.ControlFlow (Option Never) α → Result (Option β)} {Q : β → Prop}
    (hm : m ⦃ optPost P ⦄)
    (hcont : ∀ x, P x → k (core.ops.control_flow.ControlFlow.Continue x) ⦃ optPost Q ⦄)
    (hbreak : k (core.ops.control_flow.ControlFlow.Break none) ⦃ optPost Q ⦄ := by
      simp [core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual]) :
    (Std.bind m fun o =>
      Std.bind (core.option.Option.Insts.CoreOpsTry_traitTry.branch o) k)
    ⦃ optPost Q ⦄ := by
  refine WP.spec_bind hm ?_
  intro o ho
  cases o with
  | none =>
    simp only [core.option.Option.Insts.CoreOpsTry_traitTry.branch, bind_ok]
    exact hbreak
  | some x =>
    simp only [core.option.Option.Insts.CoreOpsTry_traitTry.branch, bind_ok]
    exact hcont x ho

/-- Variant of `try_branch_spec` when the `Option` value is already pure. -/
theorem try_branch_opt_spec {α β : Type _} {o : Option α} {P : α → Prop}
    {k : core.ops.control_flow.ControlFlow (Option Never) α → Result (Option β)} {Q : β → Prop}
    (ho : optPost P o)
    (hcont : ∀ x, P x → k (core.ops.control_flow.ControlFlow.Continue x) ⦃ optPost Q ⦄)
    (hbreak : k (core.ops.control_flow.ControlFlow.Break none) ⦃ optPost Q ⦄ := by
      simp [core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual]) :
    (Std.bind (core.option.Option.Insts.CoreOpsTry_traitTry.branch o) k)
    ⦃ optPost Q ⦄ := by
  cases o with
  | none =>
    simp only [core.option.Option.Insts.CoreOpsTry_traitTry.branch, bind_ok]
    exact hbreak
  | some x =>
    simp only [core.option.Option.Insts.CoreOpsTry_traitTry.branch, bind_ok]
    exact hcont x ho

/-- Variant of `try_branch_spec` when the `Option` is wrapped in `lift`. -/
theorem try_branch_lift_spec {α β : Type _} {o : Option α} {P : α → Prop}
    {k : core.ops.control_flow.ControlFlow (Option Never) α → Result (Option β)} {Q : β → Prop}
    (ho : optPost P o)
    (hcont : ∀ x, P x → k (core.ops.control_flow.ControlFlow.Continue x) ⦃ optPost Q ⦄)
    (hbreak : k (core.ops.control_flow.ControlFlow.Break none) ⦃ optPost Q ⦄ := by
      simp [core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual]) :
    (Std.bind (lift o) fun o' =>
      Std.bind (core.option.Option.Insts.CoreOpsTry_traitTry.branch o') k)
    ⦃ optPost Q ⦄ := by
  simp only [lift, bind_ok]
  exact try_branch_opt_spec ho hcont hbreak

private theorem i128_checked_add_opt (a b : Std.I128) :
    optPost (fun z : Std.I128 => z.val = a.val + b.val) (I128.checked_add a b) := by
  have h := I128.checked_add_bv_spec a b
  change match I128.checked_add a b with | some _ => _ | none => _ at h
  cases hc : I128.checked_add a b with
  | none => trivial
  | some z => rw [hc] at h; exact h.2.2.1

private theorem i128_checked_sub_opt (a b : Std.I128) :
    optPost (fun z : Std.I128 => z.val = a.val - b.val) (I128.checked_sub a b) := by
  have h := I128.checked_sub_bv_spec a b
  change match I128.checked_sub a b with | some _ => _ | none => _ at h
  cases hc : I128.checked_sub a b with
  | none => trivial
  | some z => rw [hc] at h; exact h.2.2.1

private theorem i128_checked_mul_opt (a b : Std.I128) :
    optPost (fun z : Std.I128 => z.val = a.val * b.val) (I128.checked_mul a b) := by
  have h := I128.checked_mul_bv_spec a b
  change match I128.checked_mul a b with | some _ => _ | none => _ at h
  cases hc : I128.checked_mul a b with
  | none => trivial
  | some z => rw [hc] at h; exact h.2.2.1

private theorem i64_checked_sub_opt (a b : Std.I64) :
    optPost (fun z : Std.I64 => z.val = a.val - b.val) (I64.checked_sub a b) := by
  have h := I64.checked_sub_bv_spec a b
  change match I64.checked_sub a b with | some _ => _ | none => _ at h
  cases hc : I64.checked_sub a b with
  | none => trivial
  | some z => rw [hc] at h; exact h.2.2.1

private theorem i32_checked_add_opt (a b : Std.I32) :
    optPost (fun z : Std.I32 => z.val = a.val + b.val) (I32.checked_add a b) := by
  have h := I32.checked_add_bv_spec a b
  change match I32.checked_add a b with | some _ => _ | none => _ at h
  cases hc : I32.checked_add a b with
  | none => trivial
  | some z => rw [hc] at h; exact h.2.2.1

private theorem i32_checked_sub_opt (a b : Std.I32) :
    optPost (fun z : Std.I32 => z.val = a.val - b.val) (I32.checked_sub a b) := by
  have h := I32.checked_sub_bv_spec a b
  change match I32.checked_sub a b with | some _ => _ | none => _ at h
  cases hc : I32.checked_sub a b with
  | none => trivial
  | some z => rw [hc] at h; exact h.2.2.1

private theorem i128_val_bounds (v : Std.I128) :
    -(2 ^ 127 : ℤ) ≤ v.val ∧ v.val ≤ (2 ^ 127 - 1 : ℤ) := by
  have hv := v.hBounds
  simp only [IScalarTy.numBits] at hv
  omega

private theorem i64_val_bounds (v : Std.I64) :
    -(2 ^ 63 : ℤ) ≤ v.val ∧ v.val ≤ (2 ^ 63 - 1 : ℤ) := by
  have hv := v.hBounds
  simp only [IScalarTy.numBits] at hv
  omega

private theorem i64_cast_i128_val (x : Std.I64) :
    (IScalar.cast .I128 x).val = x.val := by
  have hx := i64_val_bounds x
  have hmin : IScalar.min .I128 = -(2 ^ 127 : ℤ) := by simp [I128.min, I128.numBits]
  have hmax : IScalar.max .I128 = (2 ^ 127 - 1 : ℤ) := by simp [I128.max, I128.numBits]
  have hspec := IScalar.cast_inBounds_spec .I128 x ⟨by omega, by omega⟩
  simp only [lift, WP.spec_ok] at hspec
  exact hspec

private theorem i32_hcast_u32_val (x : Std.I32) (h0 : 0 ≤ x.val) :
    (IScalar.hcast .U32 x).val = x.val.toNat := by
  have hx := x.hBounds
  simp only [IScalarTy.numBits] at hx
  have hmax : (UScalar.max .U32 : ℤ) = (2 ^ 32 - 1 : ℤ) := by simp [U32.max, U32.numBits]
  have hspec := IScalar.hcast_inBounds_spec .U32 x ⟨h0, by omega⟩
  simp only [lift, WP.spec_ok] at hspec
  omega

private theorem i32_hcast_u32_int_val (x : Std.I32) (h0 : 0 ≤ x.val) :
    ((IScalar.hcast .U32 x).val : ℤ) = x.val := by
  rw [i32_hcast_u32_val x h0]
  omega

private theorem usize_hcast_i64_val (k : Std.Usize) (hk : k.val ≤ 7) :
    (UScalar.hcast .I64 k).val = (k.val : ℤ) := by
  have hmax : IScalar.max .I64 = (2 ^ 63 - 1 : ℤ) := by simp [I64.max, I64.numBits]
  have hspec := UScalar.hcast_inBounds_spec .I64 k (by omega)
  simp only [lift, WP.spec_ok] at hspec
  exact hspec

private theorem wrapping_shl_one_i128_val (shift : Std.U32) (h : shift.val ≤ 126) :
    (core.num.I128.wrapping_shl 1#i128 shift).val = (2 : ℤ) ^ shift.val := by
  have hbv := core.num.I128.wrapping_shl_bv_eq 1#i128 shift
  change (core.num.I128.wrapping_shl 1#i128 shift).bv.toInt = (2 : ℤ) ^ shift.val
  rw [hbv]
  have hmod : shift.val % 128 = shift.val := Nat.mod_eq_of_lt (by omega)
  rw [hmod]
  have h1bv : I128.bv 1#i128 = BitVec.ofNat 128 1 := by decide
  rw [h1bv]
  have hpow_lt : 2 ^ shift.val < 2 ^ 127 := Nat.pow_lt_pow_right (by omega) (by omega)
  have hpow_lt128 : 2 ^ shift.val < 2 ^ 128 := lt_trans hpow_lt (by decide)
  have hnat : ((BitVec.ofNat 128 1).shiftLeft shift.val).toNat = 2 ^ shift.val := by
    change ((BitVec.ofNat 128 1) <<< shift.val).toNat = 2 ^ shift.val
    rw [BitVec.toNat_shiftLeft, BitVec.toNat_ofNat]
    have h1lt : 1 % 2 ^ 128 = 1 := by decide
    rw [h1lt, Nat.shiftLeft_eq, one_mul, Nat.mod_eq_of_lt hpow_lt128]
  rw [BitVec.toInt_eq_toNat_of_lt (by rw [hnat]; omega), hnat]
  norm_cast

private theorem zpow_two_pos (e : ℤ) : (0 : ℚ) < (2 : ℚ) ^ e :=
  zpow_pos (by norm_num : (0 : ℚ) < 2) e

private theorem zpow_two_ne_zero (e : ℤ) : (2 : ℚ) ^ e ≠ 0 :=
  ne_of_gt (zpow_two_pos e)

private theorem zpow_two_mono {a b : ℤ} (h : a ≤ b) :
    (2 : ℚ) ^ a ≤ (2 : ℚ) ^ b :=
  zpow_le_zpow_right₀ (by norm_num : (1 : ℚ) ≤ 2) h

private theorem dyadic_zero_toRat :
    ({ m := 0#i64, e := 0#i32 } : aeneas_cert.Dyadic).toRat = 0 := by
  unfold aeneas_cert.Dyadic.toRat
  have hm : (0#i64 : Std.I64).val = 0 := by decide
  simp [hm]

private theorem dyadic_one_toRat :
    ({ m := 1#i64, e := 0#i32 } : aeneas_cert.Dyadic).toRat = 1 := by
  unfold aeneas_cert.Dyadic.toRat
  have hm : (1#i64 : Std.I64).val = 1 := by decide
  have he : (0#i32 : Std.I32).val = 0 := by decide
  simp [hm, he]

private theorem dyadic_zero_valid :
    ({ m := 0#i64, e := 0#i32 } : aeneas_cert.Dyadic).Valid := by
  unfold aeneas_cert.Dyadic.Valid; decide

private theorem dyadic_one_valid :
    ({ m := 1#i64, e := 0#i32 } : aeneas_cert.Dyadic).Valid := by
  unfold aeneas_cert.Dyadic.Valid; decide

private theorem dyadic_toRat_eq_zero_iff (d : aeneas_cert.Dyadic) :
    d.toRat = 0 ↔ d.m.val = 0 := by
  unfold aeneas_cert.Dyadic.toRat
  constructor
  · intro h
    have h0 : (d.m.val : ℚ) = 0 := (mul_eq_zero.mp h).resolve_right (zpow_two_ne_zero _)
    exact_mod_cast h0
  · intro h; simp [h]

private theorem dyadic_toRat_pos_iff (d : aeneas_cert.Dyadic) :
    0 < d.toRat ↔ 0 < d.m.val := by
  unfold aeneas_cert.Dyadic.toRat
  have hp := zpow_two_pos d.e.val
  constructor
  · intro h
    have hm : (0 : ℚ) < (d.m.val : ℚ) := (mul_pos_iff_of_pos_right hp).mp h
    exact_mod_cast hm
  · intro h
    have hm : (0 : ℚ) < (d.m.val : ℚ) := by exact_mod_cast h
    exact mul_pos hm hp

private theorem dyadic_toRat_neg_iff (d : aeneas_cert.Dyadic) :
    d.toRat < 0 ↔ d.m.val < 0 := by
  unfold aeneas_cert.Dyadic.toRat
  have hp := zpow_two_pos d.e.val
  constructor
  · intro h
    have hm : (d.m.val : ℚ) < 0 := by nlinarith
    exact_mod_cast hm
  · intro h
    have hm : (d.m.val : ℚ) < 0 := by exact_mod_cast h
    exact mul_neg_of_neg_of_pos hm hp

/-! ## 3. Primitive Function Specifications -/

theorem valid_exp_spec (e : Std.I32) :
    valid_exp e ⦃ b => b = true ↔ (-60 : ℤ) ≤ e.val ∧ e.val ≤ 60 ⦄ := by
  unfold valid_exp MIN_EXP MAX_EXP
  by_cases h1 : e ≥ (-60)#i32
  · simp only [h1, ↓reduceIte, WP.spec_ok]
    constructor
    · intro h2
      have h1' : (-60 : ℤ) ≤ e.val := by simpa [ge_iff_le] using h1
      have h2' : e.val ≤ (60 : ℤ) := by simpa [decide_eq_true_eq] using h2
      exact ⟨h1', h2'⟩
    · rintro ⟨_, h2⟩
      simp [decide_eq_true_eq]
      exact h2
  · simp only [h1, ↓reduceIte, WP.spec_ok]
    constructor
    · intro h; cases h
    · rintro ⟨hlo, _⟩
      exact absurd hlo (by simpa [ge_iff_le] using h1)

theorem cmp_i128_spec (a b : Std.I128) :
    cmp_i128 a b ⦃ c =>
      (c.val < 0 ↔ a.val < b.val) ∧
      (c.val = 0 ↔ a.val = b.val) ∧
      (0 < c.val ↔ b.val < a.val) ⦄ := by
  unfold cmp_i128
  by_cases hlt : a < b
  · have hlt' : a.val < b.val := by simpa using hlt
    simp only [hlt, ↓reduceIte, WP.spec_ok]
    have hc : ((-1)#i8 : Std.I8).val = -1 := by decide
    rw [hc]; omega
  · have hge : ¬ (a.val < b.val) := by simpa using hlt
    simp only [hlt, ↓reduceIte]
    by_cases hgt : a > b
    · have hgt' : b.val < a.val := by simpa [gt_iff_lt] using hgt
      simp only [hgt, ↓reduceIte, WP.spec_ok]
      have hc : (1#i8 : Std.I8).val = 1 := by decide
      rw [hc]; omega
    · have hle : ¬ (b.val < a.val) := by simpa [gt_iff_lt] using hgt
      simp only [hgt, ↓reduceIte, WP.spec_ok]
      have hc : (0#i8 : Std.I8).val = 0 := by decide
      rw [hc]; omega

theorem pow2_i128_spec (shift : Std.U32) :
    pow2_i128 shift ⦃ optPost fun v => shift.val ≤ 126 ∧ v.val = (2 : ℤ) ^ shift.val ⦄ := by
  unfold pow2_i128
  by_cases h : shift > 126#u32
  · simp [h]
  · have hle : shift.val ≤ 126 := by
      have : ¬ (126 < shift.val) := by simpa [gt_iff_lt] using h
      omega
    simp only [h, ↓reduceIte, lift, bind_ok, WP.spec_ok, optPost_some]
    exact ⟨hle, wrapping_shl_one_i128_val shift hle⟩

theorem div_pos_outward_spec (num denom : Std.I128) (round_up : Bool) :
    div_pos_outward num denom round_up ⦃ optPost fun r =>
      0 < denom.val ∧
      (if round_up then num.val ≤ r.val * denom.val else r.val * denom.val ≤ num.val) ⦄ := by
  unfold div_pos_outward
  by_cases hd : denom ≤ 0#i128
  · simp [hd]
  · simp only [hd, ↓reduceIte]
    have hd_pos : 0 < denom.val := by
      have : ¬ denom.val ≤ 0 := by simpa using hd
      omega
    have hdiv := I128.checked_div_bv_spec num denom
    have hrem := I128.checked_rem_bv_spec num denom
    change match I128.checked_div num denom with | some _ => _ | none => _ at hdiv
    change match I128.checked_rem num denom with | some _ => _ | none => _ at hrem
    cases hq : I128.checked_div num denom with
    | none =>
      simp [lift, core.option.Option.Insts.CoreOpsTry_traitTry.branch,
        core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual]
    | some q =>
      rw [hq] at hdiv
      rcases hdiv with ⟨_, _, hq_val, _⟩
      cases hr : I128.checked_rem num denom with
      | none =>
        simp [lift, core.option.Option.Insts.CoreOpsTry_traitTry.branch,
          core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual]
      | some r =>
        rw [hr] at hrem
        rcases hrem with ⟨_, hr_val, _⟩
        have h_ediv : denom.val * q.val + r.val = num.val := by
          rw [hq_val, hr_val]
          exact Int.mul_tdiv_add_tmod num.val denom.val
        have hr_lt : r.val < denom.val := by
          rw [hr_val]
          exact Int.tmod_lt_of_pos num.val hd_pos
        have hr_gt : -denom.val < r.val := by
          rw [hr_val]
          have hneg := Int.tmod_lt_of_pos (-num.val) hd_pos
          rw [Int.neg_tmod] at hneg
          omega
        simp only [lift, bind_ok, core.option.Option.Insts.CoreOpsTry_traitTry.branch]
        cases round_up with
        | true =>
          simp only [↓reduceIte]
          by_cases hrpos : r > 0#i128
          · simp only [hrpos, ↓reduceIte, WP.spec_ok]
            have hadd := I128.checked_add_bv_spec q 1#i128
            change match I128.checked_add q 1#i128 with | some _ => _ | none => _ at hadd
            cases hq1 : I128.checked_add q 1#i128 with
            | none => trivial
            | some q1 =>
              rw [hq1] at hadd
              rcases hadd with ⟨_, _, hq1_val, _⟩
              have hq1_val' : q1.val = q.val + 1 := by simpa using hq1_val
              exact ⟨hd_pos, by nlinarith⟩
          · simp only [hrpos, ↓reduceIte, WP.spec_ok, optPost_some]
            have hr_le : r.val ≤ 0 := by
              have : ¬ (0 < r.val) := by simpa [gt_iff_lt] using hrpos
              omega
            exact ⟨hd_pos, by nlinarith⟩
        | false =>
          simp only [Bool.false_eq_true, ↓reduceIte]
          by_cases hrneg : r < 0#i128
          · simp only [hrneg, ↓reduceIte, WP.spec_ok]
            have hsub := I128.checked_sub_bv_spec q 1#i128
            change match I128.checked_sub q 1#i128 with | some _ => _ | none => _ at hsub
            cases hq1 : I128.checked_sub q 1#i128 with
            | none => trivial
            | some q1 =>
              rw [hq1] at hsub
              rcases hsub with ⟨_, _, hq1_val, _⟩
              have hq1_val' : q1.val = q.val - 1 := by simpa using hq1_val
              exact ⟨hd_pos, by nlinarith⟩
          · simp only [hrneg, ↓reduceIte, WP.spec_ok, optPost_some]
            have hr_ge : 0 ≤ r.val := by
              have : ¬ (r.val < 0) := by simpa using hrneg
              omega
            exact ⟨hd_pos, by nlinarith⟩

private theorem div_pow2_outward_tail_spec
    (val : Std.I128) (shift : Std.U32) (round_up : Bool)
    (hval_ne : val.val ≠ 0) :
    (if shift >= 127#u32
     then
       if val > 0#i128
       then if round_up then ok (some 1#i128) else ok (some 0#i128)
       else if round_up then ok (some 0#i128) else ok (some (-1)#i128)
     else
       do
         let o ← pow2_i128 shift
         let cf ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o
         match cf with
         | core.ops.control_flow.ControlFlow.Continue val1 =>
           div_pos_outward val val1 round_up
         | core.ops.control_flow.ControlFlow.Break residual =>
           core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
             Std.I128 residual)
    ⦃ optPost fun r =>
      if round_up then
        (val.val : ℚ) ≤ (r.val : ℚ) * (2 : ℚ) ^ (shift.val : ℤ)
      else
        (r.val : ℚ) * (2 : ℚ) ^ (shift.val : ℤ) ≤ (val.val : ℚ) ⦄ := by
  by_cases hge : shift >= 127#u32
  · simp only [hge, ↓reduceIte]
    have hsh : 127 ≤ shift.val := by simpa [ge_iff_le] using hge
    have hvb := i128_val_bounds val
    have hpow127 : (2 : ℚ) ^ (127 : ℤ) ≤ (2 : ℚ) ^ (shift.val : ℤ) :=
      zpow_two_mono (by omega)
    by_cases hvpos : val > 0#i128
    · have hvpos' : 0 < val.val := by simpa [gt_iff_lt] using hvpos
      simp only [hvpos, ↓reduceIte]
      cases round_up with
      | true =>
        simp only [↓reduceIte, WP.spec_ok, optPost_some]
        have h1 : (1#i128 : Std.I128).val = 1 := by decide
        rw [h1]; push_cast; rw [one_mul]
        have hv_lt : (val.val : ℚ) ≤ (2 : ℚ) ^ (127 : ℤ) := by
          have : val.val ≤ 2 ^ 127 := by omega
          exact_mod_cast this
        linarith
      | false =>
        simp only [Bool.false_eq_true, ↓reduceIte, WP.spec_ok, optPost_some]
        have h0 : (0#i128 : Std.I128).val = 0 := by decide
        rw [h0]; push_cast; rw [zero_mul]
        exact_mod_cast (le_of_lt hvpos')
    · have hvneg : val.val < 0 := by
        have : ¬ (0 < val.val) := by simpa [gt_iff_lt] using hvpos
        omega
      simp only [hvpos, ↓reduceIte]
      cases round_up with
      | true =>
        simp only [↓reduceIte, WP.spec_ok, optPost_some]
        have h0 : (0#i128 : Std.I128).val = 0 := by decide
        rw [h0]; push_cast; rw [zero_mul]
        exact_mod_cast (le_of_lt hvneg)
      | false =>
        simp only [Bool.false_eq_true, ↓reduceIte, WP.spec_ok, optPost_some]
        have hm1 : ((-1)#i128 : Std.I128).val = -1 := by decide
        rw [hm1]; push_cast
        have hv_ge : -((2 : ℚ) ^ (127 : ℤ)) ≤ (val.val : ℚ) := by
          have : -(2 ^ 127 : ℤ) ≤ val.val := hvb.1
          exact_mod_cast this
        linarith
  · simp only [hge, ↓reduceIte]
    refine try_branch_spec (pow2_i128_spec shift) ?_
    intro d hd
    refine WP.spec_mono (div_pos_outward_spec val d round_up) (optPost_mono fun r hr => ?_)
    rcases hr with ⟨_, hineq⟩
    have hdq : (d.val : ℚ) = (2 : ℚ) ^ (shift.val : ℤ) := by
      rw [hd.2]; norm_cast
    cases round_up with
    | true =>
      simp only [↓reduceIte] at hineq ⊢
      have hq : (val.val : ℚ) ≤ (r.val : ℚ) * (d.val : ℚ) := by exact_mod_cast hineq
      rwa [hdq] at hq
    | false =>
      simp only [Bool.false_eq_true, ↓reduceIte] at hineq ⊢
      have hq : (r.val : ℚ) * (d.val : ℚ) ≤ (val.val : ℚ) := by exact_mod_cast hineq
      rwa [hdq] at hq

theorem div_pow2_outward_spec (val : Std.I128) (shift : Std.U32) (round_up : Bool) :
    div_pow2_outward val shift round_up ⦃ optPost fun r =>
      if round_up then
        (val.val : ℚ) ≤ (r.val : ℚ) * (2 : ℚ) ^ (shift.val : ℤ)
      else
        (r.val : ℚ) * (2 : ℚ) ^ (shift.val : ℤ) ≤ (val.val : ℚ) ⦄ := by
  unfold div_pow2_outward
  by_cases hsh0 : shift = 0#u32
  · simp only [hsh0, ↓reduceIte, WP.spec_ok, optPost_some]
    cases round_up <;> simp
  · rw [ite_eq_right hsh0]
    by_cases hv0 : val = 0#i128
    · simp only [hv0, ↓reduceIte, WP.spec_ok, optPost_some]
      have hz : (0#i128 : Std.I128).val = 0 := by decide
      cases round_up <;> simp [hz]
    · rw [ite_eq_right hv0]
      have hval_ne : val.val ≠ 0 := by
        intro h
        apply hv0
        have hz : (0#i128 : Std.I128).val = 0 := by decide
        exact IScalar.eq_of_val_eq (h.trans hz.symm)
      by_cases hsh127 : shift = 127#u32
      · rw [ite_eq_left hsh127]
        by_cases hmin : val = core.num.I128.MIN
        · rw [ite_eq_left hmin]
          simp only [WP.spec_ok, optPost_some, hsh127, hmin]
          have hvmin : (core.num.I128.MIN : Std.I128).val = -(2 ^ 127) := by decide
          have hm1 : ((-1)#i128 : Std.I128).val = -1 := by decide
          have hs127 : ((127#u32 : Std.U32).val : ℤ) = 127 := by decide
          cases round_up <;> (simp only [↓reduceIte, Bool.false_eq_true, hvmin, hm1, hs127]; norm_num)
        · rw [ite_eq_right hmin]
          exact div_pow2_outward_tail_spec val shift round_up hval_ne
      · rw [ite_eq_right hsh127]
        exact div_pow2_outward_tail_spec val shift round_up hval_ne

private theorem rat_div2_step_le (v next_v : ℤ) (e : ℤ) (h : v ≤ next_v * 2) :
    (v : ℚ) * (2 : ℚ) ^ e ≤ (next_v : ℚ) * (2 : ℚ) ^ (e + 1) := by
  have hpow : (2 : ℚ) ^ (e + 1) = (2 : ℚ) * (2 : ℚ) ^ e := by
    rw [zpow_add_one₀ (by norm_num : (2 : ℚ) ≠ 0), mul_comm]
  have hpos : (0 : ℚ) ≤ (2 : ℚ) ^ e := le_of_lt (zpow_two_pos e)
  have hv : (v : ℚ) ≤ (next_v : ℚ) * 2 := by exact_mod_cast h
  rw [hpow, ← mul_assoc]
  exact mul_le_mul_of_nonneg_right hv hpos

private theorem rat_div2_step_ge (v next_v : ℤ) (e : ℤ) (h : next_v * 2 ≤ v) :
    (next_v : ℚ) * (2 : ℚ) ^ (e + 1) ≤ (v : ℚ) * (2 : ℚ) ^ e := by
  have hpow : (2 : ℚ) ^ (e + 1) = (2 : ℚ) * (2 : ℚ) ^ e := by
    rw [zpow_add_one₀ (by norm_num : (2 : ℚ) ≠ 0), mul_comm]
  have hpos : (0 : ℚ) ≤ (2 : ℚ) ^ e := le_of_lt (zpow_two_pos e)
  have hv : (next_v : ℚ) * 2 ≤ (v : ℚ) := by exact_mod_cast h
  rw [hpow, ← mul_assoc]
  exact mul_le_mul_of_nonneg_right hv hpos

theorem shrink_to_i64_loop_spec
    (round_up : Bool) (min_i64 max_i64 v0 : Std.I128) (e0 : Std.I32)
    (steps0 : Std.U32) (ok0 : Bool) :
    shrink_to_i64_loop round_up min_i64 max_i64 v0 e0 steps0 ok0 ⦃ res =>
      res.2.2 = true →
      ok0 = true ∧
      (if round_up then
        (v0.val : ℚ) * (2 : ℚ) ^ (e0.val : ℤ) ≤ (res.1.val : ℚ) * (2 : ℚ) ^ (res.2.1.val : ℤ)
      else
        (res.1.val : ℚ) * (2 : ℚ) ^ (res.2.1.val : ℤ) ≤ (v0.val : ℚ) * (2 : ℚ) ^ (e0.val : ℤ)) ⦄ := by
  unfold shrink_to_i64_loop
  let target : ℚ := (v0.val : ℚ) * (2 : ℚ) ^ (e0.val : ℤ)
  let measure : Std.I128 × Std.I32 × Std.U32 × Bool → ℕ :=
    fun s => if s.2.2.2 then (66 - s.2.2.1.val) + 1 else 0
  let inv : Std.I128 × Std.I32 × Std.U32 × Bool → Prop :=
    fun s => s.2.2.2 = true →
      ok0 = true ∧
      (if round_up then target ≤ (s.1.val : ℚ) * (2 : ℚ) ^ (s.2.1.val : ℤ)
       else (s.1.val : ℚ) * (2 : ℚ) ^ (s.2.1.val : ℤ) ≤ target)
  let post : Std.I128 × Std.I32 × Bool → Prop :=
    fun res => res.2.2 = true →
      ok0 = true ∧
      (if round_up then target ≤ (res.1.val : ℚ) * (2 : ℚ) ^ (res.2.1.val : ℤ)
       else (res.1.val : ℚ) * (2 : ℚ) ^ (res.2.1.val : ℤ) ≤ target)
  refine Aeneas.Std.loop.spec_decr_nat measure inv post _ (v0, e0, steps0, ok0) ?_ ?_
  · rintro ⟨v, e, steps, ok1⟩ hinv
    dsimp only []
    unfold shrink_to_i64_loop.body
    cases ok1 with
    | false =>
      simp only [Bool.false_eq_true, ↓reduceIte, WP.spec_ok, post]; intro h; cases h
    | true =>
      simp only [↓reduceIte]
      have hinv' := hinv rfl
      dsimp only at hinv'
      by_cases hlt : v < min_i64
      · simp only [hlt, ↓reduceIte]
        by_cases hsteps : steps < 66#u32
        · simp only [hsteps, ↓reduceIte]
          have hsteps_lt : steps.val < 66 := by simpa using hsteps
          refine WP.spec_bind (Pₘ := post) ?_ ?_
          · by_cases he : e ≥ MAX_EXP
            · simp only [he, ↓reduceIte, WP.spec_ok, post]; intro h; cases h
            · simp only [he, ↓reduceIte]
              refine WP.spec_bind (div_pos_outward_spec v 2#i128 round_up) ?_
              intro o ho
              cases o with
              | none => simp only [WP.spec_ok, post]; intro h; cases h
              | some next_v =>
                simp only [lift, bind_ok]
                have hadd := I32.checked_add_bv_spec e 1#i32
                change match I32.checked_add e 1#i32 with | some _ => _ | none => _ at hadd
                cases he1 : I32.checked_add e 1#i32 with
                | none => simp only [bind_ok, uncurry, WP.spec_ok, post]; intro h; cases h
                | some next_e =>
                  rw [he1] at hadd
                  rcases hadd with ⟨_, _, hne_val, _⟩
                  have hne_val' : next_e.val = e.val + 1 := by simpa using hne_val
                  simp only [bind_ok, uncurry, WP.spec_ok, post]
                  intro _
                  refine ⟨hinv'.1, ?_⟩
                  rcases ho with ⟨_, ho_ineq⟩
                  have h2 : (2#i128 : Std.I128).val = 2 := by decide
                  rw [h2] at ho_ineq
                  rw [hne_val']
                  cases round_up with
                  | true =>
                    simp only [↓reduceIte] at ho_ineq hinv' ⊢
                    exact le_trans hinv'.2 (rat_div2_step_le v.val next_v.val e.val ho_ineq)
                  | false =>
                    simp only [Bool.false_eq_true, ↓reduceIte] at ho_ineq hinv' ⊢
                    exact le_trans (rat_div2_step_ge v.val next_v.val e.val ho_ineq) hinv'.2
          · rintro ⟨v1, e1, ok2⟩ hok2
            simp only [uncurry, lift, bind_ok]
            have hadd := U32.checked_add_bv_spec steps 1#u32
            cases hs : U32.checked_add steps 1#u32 with
            | none =>
              simp only [WP.spec_ok, inv, measure]
              exact ⟨fun h => Bool.noConfusion h, by simp⟩
            | some next_s =>
              rw [hs] at hadd
              rcases hadd with ⟨_, hns_val, _⟩
              have hns_val' : next_s.val = steps.val + 1 := by simpa using hns_val
              simp only [WP.spec_ok, inv, measure]
              refine ⟨hok2, ?_⟩
              cases ok2 with
              | false => simp
              | true => simp; omega
        · simp only [hsteps, ↓reduceIte, WP.spec_ok]; exact hinv
      · simp only [hlt, ↓reduceIte]
        by_cases hgt : v > max_i64
        · simp only [hgt, ↓reduceIte]
          by_cases hsteps : steps < 66#u32
          · simp only [hsteps, ↓reduceIte]
            have hsteps_lt : steps.val < 66 := by simpa using hsteps
            refine WP.spec_bind (Pₘ := post) ?_ ?_
            · by_cases he : e ≥ MAX_EXP
              · simp only [he, ↓reduceIte, WP.spec_ok, post]; intro h; cases h
              · simp only [he, ↓reduceIte]
                refine WP.spec_bind (div_pos_outward_spec v 2#i128 round_up) ?_
                intro o ho
                cases o with
                | none => simp only [WP.spec_ok, post]; intro h; cases h
                | some next_v =>
                  simp only [lift, bind_ok]
                  have hadd := I32.checked_add_bv_spec e 1#i32
                  change match I32.checked_add e 1#i32 with | some _ => _ | none => _ at hadd
                  cases he1 : I32.checked_add e 1#i32 with
                  | none => simp only [bind_ok, uncurry, WP.spec_ok, post]; intro h; cases h
                  | some next_e =>
                    rw [he1] at hadd
                    rcases hadd with ⟨_, _, hne_val, _⟩
                    have hne_val' : next_e.val = e.val + 1 := by simpa using hne_val
                    simp only [bind_ok, uncurry, WP.spec_ok, post]
                    intro _
                    refine ⟨hinv'.1, ?_⟩
                    rcases ho with ⟨_, ho_ineq⟩
                    have h2 : (2#i128 : Std.I128).val = 2 := by decide
                    rw [h2] at ho_ineq
                    rw [hne_val']
                    cases round_up with
                    | true =>
                      simp only [↓reduceIte] at ho_ineq hinv' ⊢
                      exact le_trans hinv'.2 (rat_div2_step_le v.val next_v.val e.val ho_ineq)
                    | false =>
                      simp only [Bool.false_eq_true, ↓reduceIte] at ho_ineq hinv' ⊢
                      exact le_trans (rat_div2_step_ge v.val next_v.val e.val ho_ineq) hinv'.2
            · rintro ⟨v1, e1, ok2⟩ hok2
              simp only [uncurry, lift, bind_ok]
              have hadd := U32.checked_add_bv_spec steps 1#u32
              cases hs : U32.checked_add steps 1#u32 with
              | none =>
                simp only [WP.spec_ok, inv, measure]
                exact ⟨fun h => Bool.noConfusion h, by simp⟩
              | some next_s =>
                rw [hs] at hadd
                rcases hadd with ⟨_, hns_val, _⟩
                have hns_val' : next_s.val = steps.val + 1 := by simpa using hns_val
                simp only [WP.spec_ok, inv, measure]
                refine ⟨hok2, ?_⟩
                cases ok2 with
                | false => simp
                | true => simp; omega
          · simp only [hsteps, ↓reduceIte, WP.spec_ok]; exact hinv
        · simp only [hgt, ↓reduceIte, WP.spec_ok]; exact hinv
  · intro hok0
    refine ⟨hok0, ?_⟩
    cases round_up <;> simp [target]

theorem shrink_to_i64_spec (val : Std.I128) (exp : Std.I32) (round_up : Bool) :
    shrink_to_i64 val exp round_up ⦃ optPost fun d =>
      d.Valid ∧
      (if round_up then
        (val.val : ℚ) * (2 : ℚ) ^ (exp.val : ℤ) ≤ d.toRat
      else
        d.toRat ≤ (val.val : ℚ) * (2 : ℚ) ^ (exp.val : ℤ)) ⦄ := by
  unfold shrink_to_i64
  simp only [lift, bind_ok]
  refine WP.spec_bind (shrink_to_i64_loop_spec round_up _ _ val exp 0#u32 true) ?_
  rintro ⟨v, e, ok1⟩ hloop
  simp only [uncurry]
  cases ok1 with
  | false => simp
  | true =>
    simp only [↓reduceIte]
    have hloop' := (hloop rfl).2
    by_cases hlt : v < IScalar.cast .I128 core.num.I64.MIN
    · simp [hlt]
    · simp only [hlt, ↓reduceIte]
      by_cases hgt : v > IScalar.cast .I128 core.num.I64.MAX
      · simp [hgt]
      · simp only [hgt, ↓reduceIte]
        refine WP.spec_bind (valid_exp_spec e) ?_
        intro b hb
        cases b with
        | false => simp
        | true =>
          simp only [↓reduceIte]
          have he_valid : (-60 : ℤ) ≤ e.val ∧ e.val ≤ 60 := hb.mp rfl
          by_cases hv0 : v = 0#i128
          · simp only [hv0, ↓reduceIte, WP.spec_ok, optPost_some]
            refine ⟨dyadic_zero_valid, ?_⟩
            have hv0_val : v.val = 0 := by simp [hv0]
            rw [dyadic_zero_toRat]
            simp only [hv0_val, Int.cast_zero, zero_mul] at hloop'
            exact hloop'
          · simp only [hv0, ↓reduceIte, WP.spec_ok, optPost_some]
            have hmin_le : (-2 ^ (64 - 1) : ℤ) ≤ v.val := by
              have h1 : ¬ (v.val < (IScalar.cast .I128 core.num.I64.MIN).val) := by simpa using hlt
              have hmin : (IScalar.cast .I128 core.num.I64.MIN).val = -2 ^ 63 := by decide
              omega
            have hmax_lt : v.val < (2 ^ (64 - 1) : ℤ) := by
              have h1 : ¬ ((IScalar.cast .I128 core.num.I64.MAX).val < v.val) := by
                simpa [gt_iff_lt] using hgt
              have hmax : (IScalar.cast .I128 core.num.I64.MAX).val = 2 ^ 63 - 1 := by decide
              omega
            have hcast : (IScalar.cast .I64 v).val = v.val :=
              IScalar.val_mod_pow_inBounds .I64 v hmin_le hmax_lt
            refine ⟨he_valid, ?_⟩
            have htoRat : ({ m := IScalar.cast .I64 v, e := e } : aeneas_cert.Dyadic).toRat =
                (v.val : ℚ) * (2 : ℚ) ^ (e.val : ℤ) := by
              unfold aeneas_cert.Dyadic.toRat; simp only [hcast]
            rw [htoRat]
            exact hloop'

theorem pack_i128_spec (val : Std.I128) (exp : Std.I32) (round_up : Bool) :
    pack_i128 val exp round_up ⦃ optPost fun d =>
      d.Valid ∧
      (if round_up then
        (val.val : ℚ) * (2 : ℚ) ^ (exp.val : ℤ) ≤ d.toRat
      else
        d.toRat ≤ (val.val : ℚ) * (2 : ℚ) ^ (exp.val : ℤ)) ⦄ := by
  unfold pack_i128
  by_cases hv0 : val = 0#i128
  · simp only [hv0, ↓reduceIte, WP.spec_ok, optPost_some]
    have hz : (0#i128 : Std.I128).val = 0 := by decide
    refine ⟨dyadic_zero_valid, ?_⟩
    rw [dyadic_zero_toRat, hz]; cases round_up <;> simp
  · simp only [hv0, ↓reduceIte]
    have hval_ne : val.val ≠ 0 := by
      intro h; apply hv0
      have hz : (0#i128 : Std.I128).val = 0 := by decide
      exact IScalar.eq_of_val_eq (h.trans hz.symm)
    by_cases hlt : exp < MIN_EXP
    · simp only [hlt, ↓reduceIte]
      have hmin_val : MIN_EXP.val = -60 := by unfold MIN_EXP; decide
      have hexp_lt : exp.val < -60 := by
        have : exp.val < MIN_EXP.val := by simpa using hlt
        omega
      refine try_branch_lift_spec (i32_checked_sub_opt MIN_EXP exp) ?_
      intro drop hdrop
      have hdrop_eq : drop.val = -60 - exp.val := by omega
      by_cases hgt127 : drop > 127#i32
      · simp only [hgt127, ↓reduceIte]
        have hdrop_gt : 127 < drop.val := by simpa [gt_iff_lt] using hgt127
        have hvb := i128_val_bounds val
        have hpow_le : (2 : ℚ) ^ (exp.val + 127) ≤ (2 : ℚ) ^ (-60 : ℤ) :=
          zpow_two_mono (by omega)
        have hmul_pow : (2 : ℚ) ^ (127 : ℤ) * (2 : ℚ) ^ (exp.val : ℤ) =
            (2 : ℚ) ^ (exp.val + 127) := by
          rw [← zpow_add₀ (by norm_num : (2 : ℚ) ≠ 0), add_comm]
        by_cases hvpos : val > 0#i128
        · have hvpos' : 0 < val.val := by simpa [gt_iff_lt] using hvpos
          simp only [hvpos, ↓reduceIte]
          cases round_up with
          | true =>
            simp only [↓reduceIte, bind_ok]
            refine WP.spec_mono (shrink_to_i64_spec 1#i128 MIN_EXP true)
              (optPost_mono fun d hd => ?_)
            rcases hd with ⟨hvalid, hle⟩
            refine ⟨hvalid, ?_⟩
            simp only [↓reduceIte, hmin_val] at hle ⊢
            have h1 : (1#i128 : Std.I128).val = 1 := by decide
            rw [h1] at hle; push_cast at hle; rw [one_mul] at hle
            have hv_le : (val.val : ℚ) ≤ (2 : ℚ) ^ (127 : ℤ) := by
              have : val.val ≤ 2 ^ 127 := by omega
              exact_mod_cast this
            have hstep := mul_le_mul_of_nonneg_right hv_le (le_of_lt (zpow_two_pos exp.val))
            rw [hmul_pow] at hstep
            linarith
          | false =>
            simp only [Bool.false_eq_true, ↓reduceIte, bind_ok]
            refine WP.spec_mono (shrink_to_i64_spec 0#i128 MIN_EXP false)
              (optPost_mono fun d hd => ?_)
            rcases hd with ⟨hvalid, hle⟩
            refine ⟨hvalid, ?_⟩
            simp only [Bool.false_eq_true, ↓reduceIte] at hle ⊢
            have h0 : (0#i128 : Std.I128).val = 0 := by decide
            rw [h0] at hle; simp only [Int.cast_zero, zero_mul] at hle
            have hvq : (0 : ℚ) ≤ (val.val : ℚ) := by exact_mod_cast (le_of_lt hvpos')
            have hprod := mul_nonneg hvq (le_of_lt (zpow_two_pos exp.val))
            linarith
        · have hvneg : val.val < 0 := by
            have : ¬ (0 < val.val) := by simpa [gt_iff_lt] using hvpos
            omega
          simp only [hvpos, ↓reduceIte]
          cases round_up with
          | true =>
            simp only [↓reduceIte, bind_ok]
            refine WP.spec_mono (shrink_to_i64_spec 0#i128 MIN_EXP true)
              (optPost_mono fun d hd => ?_)
            rcases hd with ⟨hvalid, hle⟩
            refine ⟨hvalid, ?_⟩
            simp only [↓reduceIte] at hle ⊢
            have h0 : (0#i128 : Std.I128).val = 0 := by decide
            rw [h0] at hle; simp only [Int.cast_zero, zero_mul] at hle
            have hvq : (val.val : ℚ) ≤ 0 := by exact_mod_cast (le_of_lt hvneg)
            have hprod : (val.val : ℚ) * (2 : ℚ) ^ (exp.val : ℤ) ≤ 0 :=
              mul_nonpos_of_nonpos_of_nonneg hvq (le_of_lt (zpow_two_pos exp.val))
            linarith
          | false =>
            simp only [Bool.false_eq_true, ↓reduceIte, bind_ok]
            refine WP.spec_mono (shrink_to_i64_spec (-1)#i128 MIN_EXP false)
              (optPost_mono fun d hd => ?_)
            rcases hd with ⟨hvalid, hle⟩
            refine ⟨hvalid, ?_⟩
            simp only [Bool.false_eq_true, ↓reduceIte, hmin_val] at hle ⊢
            have hm1 : ((-1)#i128 : Std.I128).val = -1 := by decide
            rw [hm1] at hle; push_cast at hle
            have hv_ge : -((2 : ℚ) ^ (127 : ℤ)) ≤ (val.val : ℚ) := by
              have : -(2 ^ 127 : ℤ) ≤ val.val := hvb.1
              exact_mod_cast this
            have hstep := mul_le_mul_of_nonneg_right hv_ge (le_of_lt (zpow_two_pos exp.val))
            rw [neg_mul, hmul_pow] at hstep
            linarith
      · simp only [hgt127, ↓reduceIte, lift, bind_ok]
        have hdrop_nonneg : 0 ≤ drop.val := by omega
        have hi_int : ((IScalar.hcast .U32 drop).val : ℤ) = -60 - exp.val := by
          rw [i32_hcast_u32_int_val drop hdrop_nonneg, hdrop_eq]
        refine try_branch_spec (div_pow2_outward_spec val (IScalar.hcast .U32 drop) round_up) ?_
        intro v hv
        refine WP.spec_mono (shrink_to_i64_spec v MIN_EXP round_up)
          (optPost_mono fun d hd => ?_)
        rcases hd with ⟨hvalid, hle⟩
        refine ⟨hvalid, ?_⟩
        have hpow : (2 : ℚ) ^ ((IScalar.hcast .U32 drop).val : ℤ) * (2 : ℚ) ^ (exp.val : ℤ) =
            (2 : ℚ) ^ (MIN_EXP.val : ℤ) := by
          rw [← zpow_add₀ (by norm_num : (2 : ℚ) ≠ 0), hi_int, hmin_val]
          congr 1; omega
        have hpos := le_of_lt (zpow_two_pos exp.val)
        cases round_up with
        | true =>
          simp only [↓reduceIte] at hv hle ⊢
          have h1 := mul_le_mul_of_nonneg_right hv hpos
          rw [mul_assoc, hpow] at h1
          exact le_trans h1 hle
        | false =>
          simp only [Bool.false_eq_true, ↓reduceIte] at hv hle ⊢
          have h1 := mul_le_mul_of_nonneg_right hv hpos
          rw [mul_assoc, hpow] at h1
          exact le_trans hle h1
    · simp only [hlt, ↓reduceIte]
      by_cases hgt : exp > MAX_EXP
      · simp only [hgt, ↓reduceIte]
        have hmax_val : MAX_EXP.val = 60 := by unfold MAX_EXP; decide
        have hexp_gt : 60 < exp.val := by
          have : MAX_EXP.val < exp.val := by simpa [gt_iff_lt] using hgt
          omega
        refine try_branch_lift_spec (i32_checked_sub_opt exp MAX_EXP) ?_
        intro lft hlft
        dsimp only []
        have hlft_eq : lft.val = exp.val - 60 := by omega
        by_cases hgt63 : lft > 63#i32
        · simp [hgt63]
        · rw [ite_eq_right hgt63, lift, bind_ok]
          have hlft_nonneg : 0 ≤ lft.val := by omega
          have hi_int : ((IScalar.hcast .U32 lft).val : ℤ) = exp.val - 60 := by
            rw [i32_hcast_u32_int_val lft hlft_nonneg, hlft_eq]
          refine try_branch_spec (pow2_i128_spec (IScalar.hcast .U32 lft)) ?_
          intro factor hfactor
          refine try_branch_lift_spec (i128_checked_mul_opt val factor) ?_
          intro scaled hscaled
          refine WP.spec_mono (shrink_to_i64_spec scaled MAX_EXP round_up)
            (optPost_mono fun d hd => ?_)
          rcases hd with ⟨hvalid, hle⟩
          refine ⟨hvalid, ?_⟩
          have heq : (scaled.val : ℚ) * (2 : ℚ) ^ (MAX_EXP.val : ℤ) =
              (val.val : ℚ) * (2 : ℚ) ^ (exp.val : ℤ) := by
            rw [hscaled, hfactor.2]
            push_cast
            rw [← zpow_natCast, mul_assoc, ← zpow_add₀ (by norm_num : (2 : ℚ) ≠ 0), hi_int, hmax_val]
            have : exp.val - 60 + 60 = exp.val := by omega
            rw [this]
          cases round_up <;> simpa [heq] using hle
      · simp only [hgt, ↓reduceIte]
        exact shrink_to_i64_spec val exp round_up

theorem scale_div_numerator_loop_spec
    (num0 limit neg_limit : Std.I128) (shift0 : Std.I32) (ok0 : Bool)
    (hshift0 : ok0 = true → 0 ≤ shift0.val ∧ shift0.val ≤ 125) :
    scale_div_numerator_loop num0 limit neg_limit shift0 ok0 ⦃ res =>
      res.2.2 = true →
      ok0 = true ∧
      0 ≤ res.2.1.val ∧ res.2.1.val ≤ 125 ∧
      (res.1.val : ℚ) * (2 : ℚ) ^ (shift0.val : ℤ) =
        (num0.val : ℚ) * (2 : ℚ) ^ (res.2.1.val : ℤ) ⦄ := by
  unfold scale_div_numerator_loop
  let measure : Std.I128 × Std.I32 × Bool → ℕ :=
    fun s => if s.2.2 then (125 - s.2.1.val).toNat + 1 else 0
  let inv : Std.I128 × Std.I32 × Bool → Prop :=
    fun s => s.2.2 = true →
      ok0 = true ∧
      0 ≤ s.2.1.val ∧ s.2.1.val ≤ 125 ∧
      (s.1.val : ℚ) * (2 : ℚ) ^ (shift0.val : ℤ) =
        (num0.val : ℚ) * (2 : ℚ) ^ (s.2.1.val : ℤ)
  let post : Std.I128 × Std.I32 × Bool → Prop := inv
  refine Aeneas.Std.loop.spec_decr_nat measure inv post _ (num0, shift0, ok0) ?_ ?_
  · rintro ⟨num, shift, ok1⟩ hinv
    dsimp only []
    unfold scale_div_numerator_loop.body
    cases ok1 with
    | false =>
      simp only [Bool.false_eq_true, ↓reduceIte, WP.spec_ok, post, inv]; intro h; cases h
    | true =>
      simp only [↓reduceIte]
      by_cases hlo : num ≥ neg_limit
      · simp only [hlo, ↓reduceIte]
        by_cases hhi : num ≤ limit
        · simp only [hhi, ↓reduceIte]
          by_cases hsh : shift < 125#i32
          · simp only [hsh, ↓reduceIte, lift, bind_ok]
            have hsh_lt : shift.val < 125 := by simpa using hsh
            have hinv' := hinv rfl
            dsimp only at hinv'
            have hmul := I128.checked_mul_bv_spec num 2#i128
            change match I128.checked_mul num 2#i128 with | some _ => _ | none => _ at hmul
            have hadd := I32.checked_add_bv_spec shift 1#i32
            change match I32.checked_add shift 1#i32 with | some _ => _ | none => _ at hadd
            cases hm : I128.checked_mul num 2#i128 with
            | none =>
              simp only [bind_ok, uncurry]
              cases ha : I32.checked_add shift 1#i32 with
              | none =>
                simp only [WP.spec_ok, inv, measure]
                exact ⟨fun h => Bool.noConfusion h, by simp⟩
              | some s2 =>
                simp only [WP.spec_ok, inv, measure]
                exact ⟨fun h => Bool.noConfusion h, by simp⟩
            | some n2 =>
              rw [hm] at hmul
              rcases hmul with ⟨_, _, hn2_val, _⟩
              have hn2_val' : n2.val = num.val * 2 := by simpa using hn2_val
              simp only [bind_ok, uncurry]
              cases ha : I32.checked_add shift 1#i32 with
              | none =>
                simp only [WP.spec_ok, inv, measure]
                exact ⟨fun h => Bool.noConfusion h, by simp⟩
              | some s2 =>
                rw [ha] at hadd
                rcases hadd with ⟨_, _, hs2_val, _⟩
                have hs2_val' : s2.val = shift.val + 1 := by simpa using hs2_val
                simp only [WP.spec_ok, inv, measure]
                refine ⟨?_, by simp; omega⟩
                intro _
                refine ⟨hinv'.1, by omega, by omega, ?_⟩
                have hpow : (2 : ℚ) ^ (s2.val : ℤ) = (2 : ℚ) ^ (shift.val : ℤ) * 2 := by
                  rw [hs2_val', zpow_add_one₀ (by norm_num : (2 : ℚ) ≠ 0)]
                have hn2_q : (n2.val : ℚ) = (num.val : ℚ) * 2 := by exact_mod_cast hn2_val'
                rw [hn2_q, hpow]
                linarith [hinv'.2.2.2]
          · simp only [hsh, ↓reduceIte, WP.spec_ok]; exact hinv
        · simp only [hhi, ↓reduceIte, WP.spec_ok]; exact hinv
      · simp only [hlo, ↓reduceIte, WP.spec_ok]; exact hinv
  · intro hok0
    have hs := hshift0 hok0
    exact ⟨hok0, hs.1, hs.2, rfl⟩

theorem scale_div_numerator_spec (num : Std.I128) :
    scale_div_numerator num ⦃ optPost fun p =>
      0 ≤ p.2.val ∧ p.2.val ≤ 125 ∧
      (p.1.val : ℚ) = (num.val : ℚ) * (2 : ℚ) ^ (p.2.val : ℤ) ⦄ := by
  unfold scale_div_numerator pow2_i128
  have h124 : ¬ (124#u32 > 126#u32) := by decide
  simp only [h124, ↓reduceIte, lift, bind_ok,
    core.option.Option.Insts.CoreOpsTry_traitTry.branch]
  cases hsub : I128.checked_sub 0#i128 (core.num.I128.wrapping_shl 1#i128 124#u32) with
  | none =>
    simp [core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual]
  | some neg_limit =>
    simp only [bind_ok]
    refine WP.spec_bind
      (scale_div_numerator_loop_spec num _ neg_limit 0#i32 true (fun _ => by decide)) ?_
    rintro ⟨scaled, shift, ok1⟩ hloop
    simp only [uncurry]
    cases ok1 with
    | false => simp
    | true =>
      simp only [↓reduceIte, WP.spec_ok, optPost_some]
      have h := hloop rfl
      have hz : ((0#i32 : Std.I32).val : ℤ) = 0 := by decide
      have heq := h.2.2.2
      rw [hz, zpow_zero, mul_one] at heq
      exact ⟨h.2.1, h.2.2.1, heq⟩

/-! ## 4. Dyadic Arithmetic Specifications (`ℚ`) -/

private theorem dyadic_cmp_same_sign_tail_spec (a b : aeneas_cert.Dyadic)
    (ha_v : a.Valid) (hb_v : b.Valid)
    (hsame : (0 < a.m.val ∧ 0 < b.m.val) ∨ (a.m.val < 0 ∧ b.m.val < 0)) :
    (if a.e >= b.e
     then do
       let o ← lift (I32.checked_sub a.e b.e)
       let cf ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o
       match cf with
       | core.ops.control_flow.ControlFlow.Continue val =>
         if val >= 64#i32
         then if a.m > 0#i64 then ok (some 1#i8) else ok (some (-1)#i8)
         else do
           let i ← lift (IScalar.hcast .U32 val)
           let o1 ← pow2_i128 i
           let cf1 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o1
           match cf1 with
           | core.ops.control_flow.ControlFlow.Continue val1 =>
             let i1 ← lift (IScalar.cast .I128 a.m)
             let o2 ← lift (I128.checked_mul i1 val1)
             let cf2 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o2
             match cf2 with
             | core.ops.control_flow.ControlFlow.Continue val2 =>
               let i2 ← lift (IScalar.cast .I128 b.m)
               let i3 ← cmp_i128 val2 i2
               ok (some i3)
             | core.ops.control_flow.ControlFlow.Break residual =>
               core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
                 Std.I8 residual
           | core.ops.control_flow.ControlFlow.Break residual =>
             core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
               Std.I8 residual
       | core.ops.control_flow.ControlFlow.Break residual =>
         core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
           Std.I8 residual
     else do
       let o ← lift (I32.checked_sub b.e a.e)
       let cf ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o
       match cf with
       | core.ops.control_flow.ControlFlow.Continue val =>
         if val >= 64#i32
         then if b.m > 0#i64 then ok (some (-1)#i8) else ok (some 1#i8)
         else do
           let i ← lift (IScalar.hcast .U32 val)
           let o1 ← pow2_i128 i
           let cf1 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o1
           match cf1 with
           | core.ops.control_flow.ControlFlow.Continue val1 =>
             let i1 ← lift (IScalar.cast .I128 b.m)
             let o2 ← lift (I128.checked_mul i1 val1)
             let cf2 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o2
             match cf2 with
             | core.ops.control_flow.ControlFlow.Continue val2 =>
               let i2 ← lift (IScalar.cast .I128 a.m)
               let i3 ← cmp_i128 i2 val2
               ok (some i3)
             | core.ops.control_flow.ControlFlow.Break residual =>
               core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
                 Std.I8 residual
           | core.ops.control_flow.ControlFlow.Break residual =>
             core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
               Std.I8 residual
       | core.ops.control_flow.ControlFlow.Break residual =>
         core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
           Std.I8 residual)
    ⦃ optPost fun c =>
      a.Valid ∧ b.Valid ∧
      (c.val < 0 ↔ a.toRat < b.toRat) ∧
      (c.val = 0 ↔ a.toRat = b.toRat) ∧
      (0 < c.val ↔ b.toRat < a.toRat) ⦄ := by
  by_cases hge : a.e >= b.e
  · simp only [hge, ↓reduceIte]
    have hge' : b.e.val ≤ a.e.val := by simpa [ge_iff_le] using hge
    refine try_branch_lift_spec (i32_checked_sub_opt a.e b.e) ?_
    intro diff hdiff
    dsimp only []
    have hbe_pos := zpow_two_pos b.e.val
    have ha_eq : a.toRat = ((a.m.val : ℚ) * (2 : ℚ) ^ (diff.val : ℤ)) * (2 : ℚ) ^ (b.e.val : ℤ) := by
      unfold aeneas_cert.Dyadic.toRat
      rw [mul_assoc, ← zpow_add₀ (by norm_num : (2 : ℚ) ≠ 0), hdiff]
      have : a.e.val - b.e.val + b.e.val = a.e.val := by omega
      rw [this]
    by_cases h64 : diff >= 64#i32
    · simp only [h64, ↓reduceIte]
      have h64' : 64 ≤ diff.val := by simpa [ge_iff_le] using h64
      have hpow64 : (2 : ℚ) ^ (64 : ℤ) ≤ (2 : ℚ) ^ (diff.val : ℤ) := zpow_two_mono h64'
      have hbb := i64_val_bounds b.m
      by_cases hapos : a.m > 0#i64
      · simp only [hapos, ↓reduceIte, WP.spec_ok, optPost_some]
        have hapos' : 0 < a.m.val := by simpa [gt_iff_lt] using hapos
        have h1 : (1#i8 : Std.I8).val = 1 := by decide
        have hlt : b.toRat < a.toRat := by
          rw [ha_eq]; unfold aeneas_cert.Dyadic.toRat
          apply mul_lt_mul_of_pos_right _ hbe_pos
          have ha1 : (1 : ℚ) ≤ (a.m.val : ℚ) := by exact_mod_cast (show 1 ≤ a.m.val by omega)
          have hb_lt : (b.m.val : ℚ) < (2 : ℚ) ^ (64 : ℤ) := by
            have : b.m.val < 2 ^ 64 := by omega
            exact_mod_cast this
          nlinarith
        refine ⟨ha_v, hb_v, ?_, ?_, ?_⟩ <;> (rw [h1]; constructor <;> intro h <;> linarith)
      · simp only [hapos, ↓reduceIte, WP.spec_ok, optPost_some]
        have haneg : a.m.val < 0 := by
          have : ¬ (0 < a.m.val) := by simpa [gt_iff_lt] using hapos
          rcases hsame with ⟨h1, _⟩ | ⟨h1, _⟩ <;> omega
        have hm1 : ((-1)#i8 : Std.I8).val = -1 := by decide
        have hlt : a.toRat < b.toRat := by
          rw [ha_eq]; unfold aeneas_cert.Dyadic.toRat
          apply mul_lt_mul_of_pos_right _ hbe_pos
          have ha1 : (a.m.val : ℚ) ≤ -1 := by exact_mod_cast (show a.m.val ≤ -1 by omega)
          have hb_gt : -((2 : ℚ) ^ (64 : ℤ)) < (b.m.val : ℚ) := by
            have : -(2 ^ 64 : ℤ) < b.m.val := by omega
            exact_mod_cast this
          nlinarith
        refine ⟨ha_v, hb_v, ?_, ?_, ?_⟩ <;> (rw [hm1]; constructor <;> intro h <;> linarith)
    · rw [ite_eq_right h64, lift, bind_ok]
      have hdiff_nonneg : 0 ≤ diff.val := by omega
      have hi_int : ((IScalar.hcast .U32 diff).val : ℤ) = diff.val :=
        i32_hcast_u32_int_val diff hdiff_nonneg
      refine try_branch_spec (pow2_i128_spec (IScalar.hcast .U32 diff)) ?_
      intro p2 hp2
      dsimp only []
      rw [lift, bind_ok]
      refine try_branch_lift_spec (i128_checked_mul_opt (IScalar.cast .I128 a.m) p2) ?_
      intro lhs hlhs
      dsimp only []
      rw [lift, bind_ok]
      refine WP.spec_bind (cmp_i128_spec lhs (IScalar.cast .I128 b.m)) ?_
      intro c hc
      simp only [WP.spec_ok, optPost_some]
      have hlhs_q : (lhs.val : ℚ) = (a.m.val : ℚ) * (2 : ℚ) ^ (diff.val : ℤ) := by
        rw [hlhs, i64_cast_i128_val, hp2.2]
        push_cast; rw [← zpow_natCast, hi_int]
      have hrhs_val : (IScalar.cast .I128 b.m).val = b.m.val := i64_cast_i128_val b.m
      rw [hrhs_val] at hc
      refine ⟨ha_v, hb_v, ?_, ?_, ?_⟩
      · rw [hc.1, ha_eq]; unfold aeneas_cert.Dyadic.toRat
        rw [mul_lt_mul_iff_left₀ hbe_pos, ← hlhs_q]; exact_mod_cast Iff.rfl
      · rw [hc.2.1, ha_eq]; unfold aeneas_cert.Dyadic.toRat
        rw [mul_left_inj' (ne_of_gt hbe_pos), ← hlhs_q]; exact_mod_cast Iff.rfl
      · rw [hc.2.2, ha_eq]; unfold aeneas_cert.Dyadic.toRat
        rw [mul_lt_mul_iff_left₀ hbe_pos, ← hlhs_q]; exact_mod_cast Iff.rfl
  · simp only [hge, ↓reduceIte]
    have hlt' : a.e.val < b.e.val := by
      have : ¬ (b.e.val ≤ a.e.val) := by simpa [ge_iff_le] using hge
      omega
    refine try_branch_lift_spec (i32_checked_sub_opt b.e a.e) ?_
    intro diff hdiff
    dsimp only []
    have hae_pos := zpow_two_pos a.e.val
    have hb_eq : b.toRat = ((b.m.val : ℚ) * (2 : ℚ) ^ (diff.val : ℤ)) * (2 : ℚ) ^ (a.e.val : ℤ) := by
      unfold aeneas_cert.Dyadic.toRat
      rw [mul_assoc, ← zpow_add₀ (by norm_num : (2 : ℚ) ≠ 0), hdiff]
      have : b.e.val - a.e.val + a.e.val = b.e.val := by omega
      rw [this]
    by_cases h64 : diff >= 64#i32
    · simp only [h64, ↓reduceIte]
      have h64' : 64 ≤ diff.val := by simpa [ge_iff_le] using h64
      have hpow64 : (2 : ℚ) ^ (64 : ℤ) ≤ (2 : ℚ) ^ (diff.val : ℤ) := zpow_two_mono h64'
      have hab := i64_val_bounds a.m
      by_cases hbpos : b.m > 0#i64
      · simp only [hbpos, ↓reduceIte, WP.spec_ok, optPost_some]
        have hbpos' : 0 < b.m.val := by simpa [gt_iff_lt] using hbpos
        have hm1 : ((-1)#i8 : Std.I8).val = -1 := by decide
        have hlt : a.toRat < b.toRat := by
          rw [hb_eq]; unfold aeneas_cert.Dyadic.toRat
          apply mul_lt_mul_of_pos_right _ hae_pos
          have hb1 : (1 : ℚ) ≤ (b.m.val : ℚ) := by exact_mod_cast (show 1 ≤ b.m.val by omega)
          have ha_lt : (a.m.val : ℚ) < (2 : ℚ) ^ (64 : ℤ) := by
            have : a.m.val < 2 ^ 64 := by omega
            exact_mod_cast this
          nlinarith
        refine ⟨ha_v, hb_v, ?_, ?_, ?_⟩ <;> (rw [hm1]; constructor <;> intro h <;> linarith)
      · simp only [hbpos, ↓reduceIte, WP.spec_ok, optPost_some]
        have hbneg : b.m.val < 0 := by
          have : ¬ (0 < b.m.val) := by simpa [gt_iff_lt] using hbpos
          rcases hsame with ⟨_, h2⟩ | ⟨_, h2⟩ <;> omega
        have h1 : (1#i8 : Std.I8).val = 1 := by decide
        have hlt : b.toRat < a.toRat := by
          rw [hb_eq]; unfold aeneas_cert.Dyadic.toRat
          apply mul_lt_mul_of_pos_right _ hae_pos
          have hb1 : (b.m.val : ℚ) ≤ -1 := by exact_mod_cast (show b.m.val ≤ -1 by omega)
          have ha_gt : -((2 : ℚ) ^ (64 : ℤ)) < (a.m.val : ℚ) := by
            have : -(2 ^ 64 : ℤ) < a.m.val := by omega
            exact_mod_cast this
          nlinarith
        refine ⟨ha_v, hb_v, ?_, ?_, ?_⟩ <;> (rw [h1]; constructor <;> intro h <;> linarith)
    · rw [ite_eq_right h64, lift, bind_ok]
      have hdiff_nonneg : 0 ≤ diff.val := by omega
      have hi_int : ((IScalar.hcast .U32 diff).val : ℤ) = diff.val :=
        i32_hcast_u32_int_val diff hdiff_nonneg
      refine try_branch_spec (pow2_i128_spec (IScalar.hcast .U32 diff)) ?_
      intro p2 hp2
      dsimp only []
      rw [lift, bind_ok]
      refine try_branch_lift_spec (i128_checked_mul_opt (IScalar.cast .I128 b.m) p2) ?_
      intro rhs hrhs
      dsimp only []
      rw [lift, bind_ok]
      refine WP.spec_bind (cmp_i128_spec (IScalar.cast .I128 a.m) rhs) ?_
      intro c hc
      simp only [WP.spec_ok, optPost_some]
      have hrhs_q : (rhs.val : ℚ) = (b.m.val : ℚ) * (2 : ℚ) ^ (diff.val : ℤ) := by
        rw [hrhs, i64_cast_i128_val, hp2.2]
        push_cast; rw [← zpow_natCast, hi_int]
      have hlhs_val : (IScalar.cast .I128 a.m).val = a.m.val := i64_cast_i128_val a.m
      rw [hlhs_val] at hc
      refine ⟨ha_v, hb_v, ?_, ?_, ?_⟩
      · rw [hc.1, hb_eq]; unfold aeneas_cert.Dyadic.toRat
        rw [mul_lt_mul_iff_left₀ hae_pos, ← hrhs_q]; exact_mod_cast Iff.rfl
      · rw [hc.2.1, hb_eq]; unfold aeneas_cert.Dyadic.toRat
        rw [mul_left_inj' (ne_of_gt hae_pos), ← hrhs_q]; exact_mod_cast Iff.rfl
      · rw [hc.2.2, hb_eq]; unfold aeneas_cert.Dyadic.toRat
        rw [mul_lt_mul_iff_left₀ hae_pos, ← hrhs_q]; exact_mod_cast Iff.rfl

private theorem dyadic_cmp_sign_gt {a b : aeneas_cert.Dyadic} (ha_v : a.Valid) (hb_v : b.Valid)
    (hnot00 : ¬ (a.m.val = 0 ∧ b.m.val = 0)) (ha : 0 ≤ a.m.val) (hb : b.m.val ≤ 0) :
    a.Valid ∧ b.Valid ∧
    ((1#i8 : Std.I8).val < 0 ↔ a.toRat < b.toRat) ∧
    ((1#i8 : Std.I8).val = 0 ↔ a.toRat = b.toRat) ∧
    (0 < (1#i8 : Std.I8).val ↔ b.toRat < a.toRat) := by
  have hlt : b.toRat < a.toRat := by
    have hb_np : b.toRat ≤ 0 := by
      rcases lt_or_eq_of_le hb with h | h
      · exact le_of_lt ((dyadic_toRat_neg_iff b).mpr h)
      · rw [(dyadic_toRat_eq_zero_iff b).mpr h]
    by_cases h1 : a.m.val = 0
    · have hb_neg : b.m.val < 0 := by omega
      have hb' := (dyadic_toRat_neg_iff b).mpr hb_neg
      rw [(dyadic_toRat_eq_zero_iff a).mpr h1]; exact hb'
    · have ha_pos : 0 < a.m.val := by omega
      have ha' := (dyadic_toRat_pos_iff a).mpr ha_pos
      linarith
  have h1 : (1#i8 : Std.I8).val = 1 := by decide
  refine ⟨ha_v, hb_v, ?_, ?_, ?_⟩ <;> (rw [h1]; constructor <;> intro h <;> linarith)

private theorem dyadic_cmp_sign_lt {a b : aeneas_cert.Dyadic} (ha_v : a.Valid) (hb_v : b.Valid)
    (hnot00 : ¬ (a.m.val = 0 ∧ b.m.val = 0)) (ha : a.m.val ≤ 0) (hb : 0 ≤ b.m.val) :
    a.Valid ∧ b.Valid ∧
    (((-1)#i8 : Std.I8).val < 0 ↔ a.toRat < b.toRat) ∧
    (((-1)#i8 : Std.I8).val = 0 ↔ a.toRat = b.toRat) ∧
    (0 < ((-1)#i8 : Std.I8).val ↔ b.toRat < a.toRat) := by
  have hgt := dyadic_cmp_sign_gt hb_v ha_v (fun h => hnot00 ⟨h.2, h.1⟩) hb ha
  have hlt : a.toRat < b.toRat := hgt.2.2.2.2.mp (by decide)
  have hm1 : ((-1)#i8 : Std.I8).val = -1 := by decide
  refine ⟨ha_v, hb_v, ?_, ?_, ?_⟩ <;> (rw [hm1]; constructor <;> intro h <;> linarith)

theorem dyadic_cmp_spec (a b : aeneas_cert.Dyadic) :
    dyadic_cmp a b ⦃ optPost fun c =>
      a.Valid ∧ b.Valid ∧
      (c.val < 0 ↔ a.toRat < b.toRat) ∧
      (c.val = 0 ↔ a.toRat = b.toRat) ∧
      (0 < c.val ↔ b.toRat < a.toRat) ⦄ := by
  unfold dyadic_cmp
  refine WP.spec_bind (valid_exp_spec a.e) ?_
  intro b1 hb1
  cases b1 with
  | false => simp
  | true =>
    simp only [↓reduceIte]
    have ha_v : a.Valid := hb1.mp rfl
    refine WP.spec_bind (valid_exp_spec b.e) ?_
    intro b2 hb2
    cases b2 with
    | false => simp
    | true =>
      simp only [↓reduceIte]
      have hb_v : b.Valid := hb2.mp rfl
      by_cases ham0 : a.m = 0#i64
      · rw [ite_eq_left ham0]
        have ha0 : a.m.val = 0 := by simp [ham0]
        by_cases hbm0 : b.m = 0#i64
        · rw [ite_eq_left hbm0]
          simp only [WP.spec_ok, optPost_some]
          have hb0 : b.m.val = 0 := by simp [hbm0]
          have haq : a.toRat = 0 := (dyadic_toRat_eq_zero_iff a).mpr ha0
          have hbq : b.toRat = 0 := (dyadic_toRat_eq_zero_iff b).mpr hb0
          have h0 : (0#i8 : Std.I8).val = 0 := by decide
          refine ⟨ha_v, hb_v, ?_, ?_, ?_⟩ <;> (rw [h0, haq, hbq]; simp)
        · rw [ite_eq_right hbm0]
          have hbm_ne : b.m.val ≠ 0 := by
            intro h; apply hbm0
            have hz : (0#i64 : Std.I64).val = 0 := by decide
            exact IScalar.eq_of_val_eq (h.trans hz.symm)
          have hge0 : a.m >= 0#i64 := by simp [ham0]
          rw [ite_eq_left hge0]
          by_cases hble : b.m <= 0#i64
          · rw [ite_eq_left hble]; simp only [WP.spec_ok, optPost_some]
            exact dyadic_cmp_sign_gt ha_v hb_v (by omega) (by omega) (by simpa using hble)
          · rw [ite_eq_right hble]
            have hle0 : a.m <= 0#i64 := by simp [ham0]
            have hbge : b.m >= 0#i64 := by
              have : ¬ (b.m.val ≤ 0) := by simpa using hble
              change 0 ≤ b.m.val; omega
            rw [ite_eq_left hle0, ite_eq_left hbge]; simp only [WP.spec_ok, optPost_some]
            exact dyadic_cmp_sign_lt ha_v hb_v (by omega) (by omega)
              (by simpa [ge_iff_le] using hbge)
      · rw [ite_eq_right ham0]
        have ham_ne : a.m.val ≠ 0 := by
          intro h; apply ham0
          have hz : (0#i64 : Std.I64).val = 0 := by decide
          exact IScalar.eq_of_val_eq (h.trans hz.symm)
        by_cases hage : a.m >= 0#i64
        · simp only [hage, ↓reduceIte]
          have ha_ge : 0 ≤ a.m.val := by simpa [ge_iff_le] using hage
          by_cases hble : b.m <= 0#i64
          · simp only [hble, ↓reduceIte, WP.spec_ok, optPost_some]
            exact dyadic_cmp_sign_gt ha_v hb_v (by omega) ha_ge (by simpa using hble)
          · simp only [hble, ↓reduceIte]
            have hb_pos : 0 < b.m.val := by
              have : ¬ (b.m.val ≤ 0) := by simpa using hble
              omega
            have hnot_ale : ¬ (a.m <= 0#i64) := by
              change ¬ (a.m.val ≤ 0); omega
            simp only [hnot_ale, ↓reduceIte]
            exact dyadic_cmp_same_sign_tail_spec a b ha_v hb_v (Or.inl ⟨by omega, hb_pos⟩)
        · simp only [hage, ↓reduceIte]
          have ha_neg : a.m.val < 0 := by
            have : ¬ (0 ≤ a.m.val) := by simpa [ge_iff_le] using hage
            omega
          have hale : a.m <= 0#i64 := by change a.m.val ≤ 0; omega
          simp only [hale, ↓reduceIte]
          by_cases hbge : b.m >= 0#i64
          · simp only [hbge, ↓reduceIte, WP.spec_ok, optPost_some]
            exact dyadic_cmp_sign_lt ha_v hb_v (by omega) (by omega)
              (by simpa [ge_iff_le] using hbge)
          · simp only [hbge, ↓reduceIte]
            have hb_neg : b.m.val < 0 := by
              have : ¬ (0 ≤ b.m.val) := by simpa [ge_iff_le] using hbge
              omega
            exact dyadic_cmp_same_sign_tail_spec a b ha_v hb_v (Or.inr ⟨ha_neg, hb_neg⟩)

private theorem dyadic_add_hi_lo_spec
    (hi_m : Std.I128) (hi_e : Std.I32) (lo_m : Std.I128) (lo_e : Std.I32) (round_up : Bool)
    (hle : lo_e.val ≤ hi_e.val) :
    (do
      let o1 ← lift (I32.checked_sub hi_e lo_e)
      let cf1 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o1
      match cf1 with
      | core.ops.control_flow.ControlFlow.Continue val1 =>
        if val1 <= 62#i32
        then do
          let i1 ← lift (IScalar.hcast .U32 val1)
          let o2 ← pow2_i128 i1
          let cf2 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o2
          match cf2 with
          | core.ops.control_flow.ControlFlow.Continue val2 =>
            let o3 ← lift (I128.checked_mul hi_m val2)
            let cf3 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o3
            match cf3 with
            | core.ops.control_flow.ControlFlow.Continue val3 =>
              let o4 ← lift (I128.checked_add val3 lo_m)
              let cf4 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o4
              match cf4 with
              | core.ops.control_flow.ControlFlow.Continue val4 =>
                pack_i128 val4 lo_e round_up
              | core.ops.control_flow.ControlFlow.Break residual =>
                core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
                  aeneas_cert.Dyadic residual
            | core.ops.control_flow.ControlFlow.Break residual =>
              core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
                aeneas_cert.Dyadic residual
          | core.ops.control_flow.ControlFlow.Break residual =>
            core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
              aeneas_cert.Dyadic residual
        else do
          let o2 ← lift (I32.checked_sub hi_e 62#i32)
          let cf2 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o2
          match cf2 with
          | core.ops.control_flow.ControlFlow.Continue val2 =>
            let o3 ← lift (I32.checked_sub val1 62#i32)
            let cf3 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o3
            match cf3 with
            | core.ops.control_flow.ControlFlow.Continue val3 =>
              let o4 ← pow2_i128 62#u32
              let cf4 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o4
              match cf4 with
              | core.ops.control_flow.ControlFlow.Continue val4 =>
                let o5 ← lift (I128.checked_mul hi_m val4)
                let cf5 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o5
                match cf5 with
                | core.ops.control_flow.ControlFlow.Continue val5 =>
                  let i1 ← lift (IScalar.hcast .U32 val3)
                  let o6 ← div_pow2_outward lo_m i1 round_up
                  let cf6 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o6
                  match cf6 with
                  | core.ops.control_flow.ControlFlow.Continue val6 =>
                    let o7 ← lift (I128.checked_add val5 val6)
                    let cf7 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o7
                    match cf7 with
                    | core.ops.control_flow.ControlFlow.Continue val7 =>
                      pack_i128 val7 val2 round_up
                    | core.ops.control_flow.ControlFlow.Break residual =>
                      core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
                        aeneas_cert.Dyadic residual
                  | core.ops.control_flow.ControlFlow.Break residual =>
                    core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
                      aeneas_cert.Dyadic residual
                | core.ops.control_flow.ControlFlow.Break residual =>
                  core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
                    aeneas_cert.Dyadic residual
              | core.ops.control_flow.ControlFlow.Break residual =>
                core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
                  aeneas_cert.Dyadic residual
            | core.ops.control_flow.ControlFlow.Break residual =>
              core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
                aeneas_cert.Dyadic residual
          | core.ops.control_flow.ControlFlow.Break residual =>
            core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
              aeneas_cert.Dyadic residual
      | core.ops.control_flow.ControlFlow.Break residual =>
        core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
          aeneas_cert.Dyadic residual)
    ⦃ optPost fun d =>
      d.Valid ∧
      let target := (hi_m.val : ℚ) * (2 : ℚ) ^ (hi_e.val : ℤ) +
        (lo_m.val : ℚ) * (2 : ℚ) ^ (lo_e.val : ℤ)
      if round_up then target ≤ d.toRat else d.toRat ≤ target ⦄ := by
  refine try_branch_lift_spec (i32_checked_sub_opt hi_e lo_e) ?_
  intro diff hdiff
  dsimp only []
  by_cases h62 : diff <= 62#i32
  · rw [ite_eq_left h62, lift, bind_ok]
    have hdiff_nn : 0 ≤ diff.val := by omega
    have hi_int : ((IScalar.hcast .U32 diff).val : ℤ) = diff.val :=
      i32_hcast_u32_int_val diff hdiff_nn
    refine try_branch_spec (pow2_i128_spec (IScalar.hcast .U32 diff)) ?_
    intro p2 hp2
    dsimp only []
    refine try_branch_lift_spec (i128_checked_mul_opt hi_m p2) ?_
    intro scaled hscaled
    dsimp only []
    refine try_branch_lift_spec (i128_checked_add_opt scaled lo_m) ?_
    intro sum hsum_val
    dsimp only []
    refine WP.spec_mono (pack_i128_spec sum lo_e round_up) (optPost_mono fun d hd => ?_)
    rcases hd with ⟨hvalid, hpack⟩
    refine ⟨hvalid, ?_⟩
    have heq : (sum.val : ℚ) * (2 : ℚ) ^ (lo_e.val : ℤ) =
        (hi_m.val : ℚ) * (2 : ℚ) ^ (hi_e.val : ℤ) + (lo_m.val : ℚ) * (2 : ℚ) ^ (lo_e.val : ℤ) := by
      rw [hsum_val, hscaled, hp2.2]
      push_cast
      rw [← zpow_natCast, hi_int, add_mul, mul_assoc, ← zpow_add₀ (by norm_num : (2 : ℚ) ≠ 0), hdiff]
      have : hi_e.val - lo_e.val + lo_e.val = hi_e.val := by omega
      rw [this]
    cases round_up <;> simpa [heq] using hpack
  · rw [ite_eq_right h62]
    have hdiff_gt : 62 < diff.val := by
      have : ¬ (diff.val ≤ 62) := by simpa using h62
      omega
    refine try_branch_lift_spec (i32_checked_sub_opt hi_e 62#i32) ?_
    intro new_e hnew_e
    dsimp only []
    have h62v : (62#i32 : Std.I32).val = 62 := by decide
    rw [h62v] at hnew_e
    refine try_branch_lift_spec (i32_checked_sub_opt diff 62#i32) ?_
    intro shift_lo hshift_lo
    dsimp only []
    rw [h62v] at hshift_lo
    refine try_branch_spec (pow2_i128_spec 62#u32) ?_
    intro p62 hp62
    dsimp only []
    refine try_branch_lift_spec (i128_checked_mul_opt hi_m p62) ?_
    intro hi_scaled hhi_scaled
    dsimp only []
    rw [lift, bind_ok]
    have hsh_nn : 0 ≤ shift_lo.val := by omega
    have hi_int : ((IScalar.hcast .U32 shift_lo).val : ℤ) = diff.val - 62 := by
      rw [i32_hcast_u32_int_val shift_lo hsh_nn, hshift_lo]
    refine try_branch_spec (div_pow2_outward_spec lo_m (IScalar.hcast .U32 shift_lo) round_up) ?_
    intro lo_scaled hlo_scaled
    dsimp only []
    refine try_branch_lift_spec (i128_checked_add_opt hi_scaled lo_scaled) ?_
    intro sum hsum_val
    dsimp only []
    refine WP.spec_mono (pack_i128_spec sum new_e round_up) (optPost_mono fun d hd => ?_)
    rcases hd with ⟨hvalid, hpack⟩
    refine ⟨hvalid, ?_⟩
    have hp62_q : (p62.val : ℚ) = (2 : ℚ) ^ (62 : ℤ) := by
      rw [hp62.2]
      have h62u : (62#u32 : Std.U32).val = 62 := by decide
      rw [h62u]; norm_cast
    have hhi_term : (hi_scaled.val : ℚ) * (2 : ℚ) ^ (new_e.val : ℤ) =
        (hi_m.val : ℚ) * (2 : ℚ) ^ (hi_e.val : ℤ) := by
      rw [hhi_scaled]; push_cast
      rw [hp62_q, mul_assoc, ← zpow_add₀ (by norm_num : (2 : ℚ) ≠ 0), hnew_e]
      have : (62 : ℤ) + (hi_e.val - 62) = hi_e.val := by omega
      rw [this]
    have hlo_pow : (2 : ℚ) ^ ((IScalar.hcast .U32 shift_lo).val : ℤ) * (2 : ℚ) ^ (lo_e.val : ℤ) =
        (2 : ℚ) ^ (new_e.val : ℤ) := by
      rw [← zpow_add₀ (by norm_num : (2 : ℚ) ≠ 0), hi_int, hdiff, hnew_e]
      congr 1; omega
    have hpos := le_of_lt (zpow_two_pos lo_e.val)
    have hsum_q : (sum.val : ℚ) * (2 : ℚ) ^ (new_e.val : ℤ) =
        (hi_m.val : ℚ) * (2 : ℚ) ^ (hi_e.val : ℤ) +
        (lo_scaled.val : ℚ) * (2 : ℚ) ^ (new_e.val : ℤ) := by
      rw [hsum_val]; push_cast; rw [add_mul, hhi_term]
    cases round_up with
    | true =>
      simp only [↓reduceIte] at hlo_scaled hpack ⊢
      have hlo_ineq := mul_le_mul_of_nonneg_right hlo_scaled hpos
      rw [mul_assoc, hlo_pow] at hlo_ineq
      linarith
    | false =>
      simp only [Bool.false_eq_true, ↓reduceIte] at hlo_scaled hpack ⊢
      have hlo_ineq := mul_le_mul_of_nonneg_right hlo_scaled hpos
      rw [mul_assoc, hlo_pow] at hlo_ineq
      linarith

private theorem dyadic_add_ordered_spec
    (am : Std.I128) (ae : Std.I32) (bm : Std.I128) (be : Std.I32) (round_up : Bool) :
    (do
      let (hi_m, hi_e, lo_m, lo_e) ←
        if ae >= be
        then ok (am, ae, bm, be)
        else ok (bm, be, am, ae)
      let o1 ← lift (I32.checked_sub hi_e lo_e)
      let cf1 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o1
      match cf1 with
      | core.ops.control_flow.ControlFlow.Continue val1 =>
        if val1 <= 62#i32
        then do
          let i1 ← lift (IScalar.hcast .U32 val1)
          let o2 ← pow2_i128 i1
          let cf2 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o2
          match cf2 with
          | core.ops.control_flow.ControlFlow.Continue val2 =>
            let o3 ← lift (I128.checked_mul hi_m val2)
            let cf3 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o3
            match cf3 with
            | core.ops.control_flow.ControlFlow.Continue val3 =>
              let o4 ← lift (I128.checked_add val3 lo_m)
              let cf4 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o4
              match cf4 with
              | core.ops.control_flow.ControlFlow.Continue val4 =>
                pack_i128 val4 lo_e round_up
              | core.ops.control_flow.ControlFlow.Break residual =>
                core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
                  aeneas_cert.Dyadic residual
            | core.ops.control_flow.ControlFlow.Break residual =>
              core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
                aeneas_cert.Dyadic residual
          | core.ops.control_flow.ControlFlow.Break residual =>
            core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
              aeneas_cert.Dyadic residual
        else do
          let o2 ← lift (I32.checked_sub hi_e 62#i32)
          let cf2 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o2
          match cf2 with
          | core.ops.control_flow.ControlFlow.Continue val2 =>
            let o3 ← lift (I32.checked_sub val1 62#i32)
            let cf3 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o3
            match cf3 with
            | core.ops.control_flow.ControlFlow.Continue val3 =>
              let o4 ← pow2_i128 62#u32
              let cf4 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o4
              match cf4 with
              | core.ops.control_flow.ControlFlow.Continue val4 =>
                let o5 ← lift (I128.checked_mul hi_m val4)
                let cf5 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o5
                match cf5 with
                | core.ops.control_flow.ControlFlow.Continue val5 =>
                  let i1 ← lift (IScalar.hcast .U32 val3)
                  let o6 ← div_pow2_outward lo_m i1 round_up
                  let cf6 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o6
                  match cf6 with
                  | core.ops.control_flow.ControlFlow.Continue val6 =>
                    let o7 ← lift (I128.checked_add val5 val6)
                    let cf7 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o7
                    match cf7 with
                    | core.ops.control_flow.ControlFlow.Continue val7 =>
                      pack_i128 val7 val2 round_up
                    | core.ops.control_flow.ControlFlow.Break residual =>
                      core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
                        aeneas_cert.Dyadic residual
                  | core.ops.control_flow.ControlFlow.Break residual =>
                    core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
                      aeneas_cert.Dyadic residual
                | core.ops.control_flow.ControlFlow.Break residual =>
                  core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
                    aeneas_cert.Dyadic residual
              | core.ops.control_flow.ControlFlow.Break residual =>
                core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
                  aeneas_cert.Dyadic residual
            | core.ops.control_flow.ControlFlow.Break residual =>
              core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
                aeneas_cert.Dyadic residual
          | core.ops.control_flow.ControlFlow.Break residual =>
            core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
              aeneas_cert.Dyadic residual
      | core.ops.control_flow.ControlFlow.Break residual =>
        core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
          aeneas_cert.Dyadic residual)
    ⦃ optPost fun d =>
      d.Valid ∧
      let target := (am.val : ℚ) * (2 : ℚ) ^ (ae.val : ℤ) +
        (bm.val : ℚ) * (2 : ℚ) ^ (be.val : ℤ)
      if round_up then target ≤ d.toRat else d.toRat ≤ target ⦄ := by
  by_cases hge : ae >= be
  · simp only [hge, ↓reduceIte, bind_ok, uncurry]
    exact dyadic_add_hi_lo_spec am ae bm be round_up (by simpa [ge_iff_le] using hge)
  · simp only [hge, ↓reduceIte, bind_ok, uncurry]
    have hlt : ae.val < be.val := by
      have : ¬ (be.val ≤ ae.val) := by simpa [ge_iff_le] using hge
      omega
    refine WP.spec_mono (dyadic_add_hi_lo_spec bm be am ae round_up (le_of_lt hlt))
      (optPost_mono fun d hd => ?_)
    simpa [add_comm] using hd

theorem dyadic_add_signed_spec (a b : aeneas_cert.Dyadic) (neg_b round_up : Bool) :
    dyadic_add_signed a b neg_b round_up ⦃ optPost fun d =>
      d.Valid ∧
      let target := if neg_b then a.toRat - b.toRat else a.toRat + b.toRat
      if round_up then target ≤ d.toRat else d.toRat ≤ target ⦄ := by
  unfold dyadic_add_signed
  refine WP.spec_bind (valid_exp_spec a.e) ?_
  intro b1 _; cases b1 with
  | false => simp
  | true =>
    simp only [↓reduceIte]
    refine WP.spec_bind (valid_exp_spec b.e) ?_
    intro b2 _; cases b2 with
    | false => simp
    | true =>
      rw [ite_eq_left rfl, lift, bind_ok]
      have ham_val : (IScalar.cast .I128 a.m).val = a.m.val := i64_cast_i128_val a.m
      have hz128 : (0#i128 : Std.I128).val = 0 := by decide
      cases neg_b with
      | true =>
        rw [ite_eq_left rfl, lift, bind_ok]
        refine try_branch_lift_spec (i128_checked_sub_opt 0#i128 (IScalar.cast .I128 b.m)) ?_
        intro bm hbm
        dsimp only []
        have hbm_val : bm.val = -b.m.val := by
          rw [hz128, i64_cast_i128_val] at hbm; omega
        have htgt : ((IScalar.cast .I128 a.m).val : ℚ) * (2 : ℚ) ^ (a.e.val : ℤ) +
            (bm.val : ℚ) * (2 : ℚ) ^ (b.e.val : ℤ) = a.toRat - b.toRat := by
          unfold aeneas_cert.Dyadic.toRat; rw [ham_val, hbm_val]; push_cast; ring
        by_cases ha0 : IScalar.cast .I128 a.m = 0#i128
        · rw [ite_eq_left ha0]
          have ha_zero : a.toRat = 0 := by
            have : a.m.val = 0 := by rw [← ham_val, ha0, hz128]
            exact (dyadic_toRat_eq_zero_iff a).mpr this
          by_cases hb0 : bm = 0#i128
          · rw [ite_eq_left hb0]; simp only [WP.spec_ok, optPost_some, ↓reduceIte]
            have hb_zero : b.toRat = 0 := by
              have : b.m.val = 0 := by
                have : bm.val = 0 := by rw [hb0, hz128]
                omega
              exact (dyadic_toRat_eq_zero_iff b).mpr this
            refine ⟨dyadic_zero_valid, ?_⟩
            rw [dyadic_zero_toRat, ha_zero, hb_zero, sub_zero]
            cases round_up <;> simp
          · rw [ite_eq_right hb0, ite_eq_left ha0]
            refine WP.spec_mono (pack_i128_spec bm b.e round_up) (optPost_mono fun d hd => ?_)
            have heq : (bm.val : ℚ) * (2 : ℚ) ^ (b.e.val : ℤ) = a.toRat - b.toRat := by
              rw [ha_zero, zero_sub, hbm_val]; unfold aeneas_cert.Dyadic.toRat; push_cast; ring
            rw [heq] at hd
            exact hd
        · rw [ite_eq_right ha0, ite_eq_right ha0]
          by_cases hb0 : bm = 0#i128
          · rw [ite_eq_left hb0]
            have hb_zero : b.toRat = 0 := by
              have : b.m.val = 0 := by
                have : bm.val = 0 := by rw [hb0, hz128]
                omega
              exact (dyadic_toRat_eq_zero_iff b).mpr this
            refine WP.spec_mono (pack_i128_spec (IScalar.cast .I128 a.m) a.e round_up)
              (optPost_mono fun d hd => ?_)
            have heq : ((IScalar.cast .I128 a.m).val : ℚ) * (2 : ℚ) ^ (a.e.val : ℤ) =
                a.toRat - b.toRat := by
              rw [hb_zero, sub_zero, ham_val]; rfl
            rw [heq] at hd
            exact hd
          · rw [ite_eq_right hb0]
            refine WP.spec_mono
              (dyadic_add_ordered_spec (IScalar.cast .I128 a.m) a.e bm b.e round_up)
              (optPost_mono fun d hd => ?_)
            dsimp only at hd ⊢
            rw [htgt] at hd
            exact hd
      | false =>
        rw [ite_eq_right Bool.false_ne_true, lift, bind_ok]
        have hbm_val : (IScalar.cast .I128 b.m).val = b.m.val := i64_cast_i128_val b.m
        have htgt : ((IScalar.cast .I128 a.m).val : ℚ) * (2 : ℚ) ^ (a.e.val : ℤ) +
            ((IScalar.cast .I128 b.m).val : ℚ) * (2 : ℚ) ^ (b.e.val : ℤ) = a.toRat + b.toRat := by
          unfold aeneas_cert.Dyadic.toRat; rw [ham_val, hbm_val]
        by_cases ha0 : IScalar.cast .I128 a.m = 0#i128
        · rw [ite_eq_left ha0]
          have ha_zero : a.toRat = 0 := by
            have : a.m.val = 0 := by rw [← ham_val, ha0, hz128]
            exact (dyadic_toRat_eq_zero_iff a).mpr this
          by_cases hb0 : IScalar.cast .I128 b.m = 0#i128
          · rw [ite_eq_left hb0]; simp only [WP.spec_ok, optPost_some, Bool.false_eq_true, ↓reduceIte]
            have hb_zero : b.toRat = 0 := by
              have : b.m.val = 0 := by rw [← hbm_val, hb0, hz128]
              exact (dyadic_toRat_eq_zero_iff b).mpr this
            refine ⟨dyadic_zero_valid, ?_⟩
            rw [dyadic_zero_toRat, ha_zero, hb_zero, add_zero]
            cases round_up <;> simp
          · rw [ite_eq_right hb0, ite_eq_left ha0]
            refine WP.spec_mono (pack_i128_spec (IScalar.cast .I128 b.m) b.e round_up)
              (optPost_mono fun d hd => ?_)
            have heq : ((IScalar.cast .I128 b.m).val : ℚ) * (2 : ℚ) ^ (b.e.val : ℤ) =
                a.toRat + b.toRat := by
              rw [ha_zero, zero_add, hbm_val]; rfl
            rw [heq] at hd
            exact hd
        · rw [ite_eq_right ha0, ite_eq_right ha0]
          by_cases hb0 : IScalar.cast .I128 b.m = 0#i128
          · rw [ite_eq_left hb0]
            have hb_zero : b.toRat = 0 := by
              have : b.m.val = 0 := by rw [← hbm_val, hb0, hz128]
              exact (dyadic_toRat_eq_zero_iff b).mpr this
            refine WP.spec_mono (pack_i128_spec (IScalar.cast .I128 a.m) a.e round_up)
              (optPost_mono fun d hd => ?_)
            have heq : ((IScalar.cast .I128 a.m).val : ℚ) * (2 : ℚ) ^ (a.e.val : ℤ) =
                a.toRat + b.toRat := by
              rw [hb_zero, add_zero, ham_val]; rfl
            rw [heq] at hd
            exact hd
          · rw [ite_eq_right hb0]
            refine WP.spec_mono
              (dyadic_add_ordered_spec (IScalar.cast .I128 a.m) a.e
                (IScalar.cast .I128 b.m) b.e round_up)
              (optPost_mono fun d hd => ?_)
            dsimp only at hd ⊢
            rw [htgt] at hd
            exact hd

theorem dyadic_add_lo_spec (a b : aeneas_cert.Dyadic) :
    dyadic_add_lo a b ⦃ optPost fun d => d.Valid ∧ d.toRat ≤ a.toRat + b.toRat ⦄ := by
  simpa [dyadic_add_lo] using dyadic_add_signed_spec a b false false

theorem dyadic_add_hi_spec (a b : aeneas_cert.Dyadic) :
    dyadic_add_hi a b ⦃ optPost fun d => d.Valid ∧ a.toRat + b.toRat ≤ d.toRat ⦄ := by
  simpa [dyadic_add_hi] using dyadic_add_signed_spec a b false true

theorem dyadic_sub_lo_spec (a b : aeneas_cert.Dyadic) :
    dyadic_sub_lo a b ⦃ optPost fun d => d.Valid ∧ d.toRat ≤ a.toRat - b.toRat ⦄ := by
  simpa [dyadic_sub_lo] using dyadic_add_signed_spec a b true false

theorem dyadic_sub_hi_spec (a b : aeneas_cert.Dyadic) :
    dyadic_sub_hi a b ⦃ optPost fun d => d.Valid ∧ a.toRat - b.toRat ≤ d.toRat ⦄ := by
  simpa [dyadic_sub_hi] using dyadic_add_signed_spec a b true true

theorem dyadic_neg_spec (a : aeneas_cert.Dyadic) :
    dyadic_neg a ⦃ optPost fun d => d.Valid ∧ d.toRat = -a.toRat ⦄ := by
  unfold dyadic_neg
  refine WP.spec_bind (valid_exp_spec a.e) ?_
  intro b hb
  cases b with
  | false => simp
  | true =>
    simp only [↓reduceIte]
    have ha_v : a.Valid := hb.mp rfl
    refine try_branch_lift_spec (i64_checked_sub_opt 0#i64 a.m) ?_
    intro negm hnegm
    simp only [WP.spec_ok, optPost_some]
    refine ⟨ha_v, ?_⟩
    have hz : (0#i64 : Std.I64).val = 0 := by decide
    rw [hz] at hnegm
    unfold aeneas_cert.Dyadic.toRat
    simp only [hnegm]; push_cast; ring

theorem dyadic_mul_outward_spec (a b : aeneas_cert.Dyadic) (round_up : Bool) :
    dyadic_mul_outward a b round_up ⦃ optPost fun d =>
      d.Valid ∧
      if round_up then a.toRat * b.toRat ≤ d.toRat else d.toRat ≤ a.toRat * b.toRat ⦄ := by
  unfold dyadic_mul_outward
  refine WP.spec_bind (valid_exp_spec a.e) ?_
  intro b1 _; cases b1 with
  | false => simp
  | true =>
    simp only [↓reduceIte]
    refine WP.spec_bind (valid_exp_spec b.e) ?_
    intro b2 _; cases b2 with
    | false => simp
    | true =>
      rw [ite_eq_left rfl, lift, bind_ok, lift, bind_ok]
      refine try_branch_lift_spec
        (i128_checked_mul_opt (IScalar.cast .I128 a.m) (IScalar.cast .I128 b.m)) ?_
      intro prod hprod
      dsimp only []
      refine try_branch_lift_spec (i32_checked_add_opt a.e b.e) ?_
      intro exp hexp
      dsimp only []
      refine WP.spec_mono (pack_i128_spec prod exp round_up) (optPost_mono fun d hd => ?_)
      have heq : (prod.val : ℚ) * (2 : ℚ) ^ (exp.val : ℤ) = a.toRat * b.toRat := by
        unfold aeneas_cert.Dyadic.toRat
        rw [hprod, hexp, i64_cast_i128_val, i64_cast_i128_val]
        push_cast
        rw [zpow_add₀ (by norm_num : (2 : ℚ) ≠ 0)]
        ring
      rw [heq] at hd
      exact hd

theorem dyadic_mul_lo_spec (a b : aeneas_cert.Dyadic) :
    dyadic_mul_lo a b ⦃ optPost fun d => d.Valid ∧ d.toRat ≤ a.toRat * b.toRat ⦄ := by
  simpa [dyadic_mul_lo] using dyadic_mul_outward_spec a b false

theorem dyadic_mul_hi_spec (a b : aeneas_cert.Dyadic) :
    dyadic_mul_hi a b ⦃ optPost fun d => d.Valid ∧ a.toRat * b.toRat ≤ d.toRat ⦄ := by
  simpa [dyadic_mul_hi] using dyadic_mul_outward_spec a b true

private theorem dyadic_div_body_spec
    (a b : aeneas_cert.Dyadic) (norm_num pos_denom : Std.I128) (round_up : Bool)
    (hdenom_pos : 0 < pos_denom.val) (hb_ne : b.m.val ≠ 0)
    (hratio : (norm_num.val : ℚ) / (pos_denom.val : ℚ) = (a.m.val : ℚ) / (b.m.val : ℚ)) :
    (do
      let o2 ← scale_div_numerator norm_num
      let cf2 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o2
      match cf2 with
      | core.ops.control_flow.ControlFlow.Continue val2 =>
        let (scaled_num, shift) := val2
        let o3 ← div_pos_outward scaled_num pos_denom round_up
        let cf3 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o3
        match cf3 with
        | core.ops.control_flow.ControlFlow.Continue val3 =>
          let o4 ← lift (I32.checked_sub a.e b.e)
          let cf4 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o4
          match cf4 with
          | core.ops.control_flow.ControlFlow.Continue val4 =>
            let o5 ← lift (I32.checked_sub val4 shift)
            let cf5 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o5
            match cf5 with
            | core.ops.control_flow.ControlFlow.Continue val5 =>
              pack_i128 val3 val5 round_up
            | core.ops.control_flow.ControlFlow.Break residual =>
              core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
                aeneas_cert.Dyadic residual
          | core.ops.control_flow.ControlFlow.Break residual =>
            core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
              aeneas_cert.Dyadic residual
        | core.ops.control_flow.ControlFlow.Break residual =>
          core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
            aeneas_cert.Dyadic residual
      | core.ops.control_flow.ControlFlow.Break residual =>
        core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
          aeneas_cert.Dyadic residual)
    ⦃ optPost fun d =>
      b.toRat ≠ 0 ∧ d.Valid ∧
      if round_up then a.toRat / b.toRat ≤ d.toRat else d.toRat ≤ a.toRat / b.toRat ⦄ := by
  have hb_toRat_ne : b.toRat ≠ 0 := by
    intro h; exact hb_ne ((dyadic_toRat_eq_zero_iff b).mp h)
  refine try_branch_spec (scale_div_numerator_spec norm_num) ?_
  rintro ⟨scaled_num, shift⟩ ⟨_, _, hscaled⟩
  dsimp only []
  refine try_branch_spec (div_pos_outward_spec scaled_num pos_denom round_up) ?_
  intro q ⟨_, hq⟩
  refine try_branch_lift_spec (i32_checked_sub_opt a.e b.e) ?_
  intro ediff hediff
  refine try_branch_lift_spec (i32_checked_sub_opt ediff shift) ?_
  intro exp hexp
  refine WP.spec_mono (pack_i128_spec q exp round_up) (optPost_mono fun d hd => ?_)
  rcases hd with ⟨hvalid, hpack⟩
  refine ⟨hb_toRat_ne, hvalid, ?_⟩
  have hdp_pos : (0 : ℚ) < (pos_denom.val : ℚ) := by exact_mod_cast hdenom_pos
  have hexp_pos : (0 : ℚ) < (2 : ℚ) ^ (exp.val : ℤ) := zpow_two_pos exp.val
  have htarget : ((scaled_num.val : ℚ) / (pos_denom.val : ℚ)) * (2 : ℚ) ^ (exp.val : ℤ) =
      a.toRat / b.toRat := by
    rw [hscaled, mul_div_right_comm, mul_assoc, ← zpow_add₀ (by norm_num : (2 : ℚ) ≠ 0),
      hratio, hexp, hediff]
    have hexp_eq : shift.val + (a.e.val - b.e.val - shift.val) = a.e.val - b.e.val := by omega
    rw [hexp_eq, zpow_sub₀ (by norm_num : (2 : ℚ) ≠ 0)]
    unfold aeneas_cert.Dyadic.toRat
    ring
  cases round_up with
  | true =>
    simp only [↓reduceIte] at hq hpack ⊢
    have hq_q : (scaled_num.val : ℚ) ≤ (q.val : ℚ) * (pos_denom.val : ℚ) := by exact_mod_cast hq
    have hdiv : (scaled_num.val : ℚ) / (pos_denom.val : ℚ) ≤ (q.val : ℚ) :=
      (div_le_iff₀ hdp_pos).mpr hq_q
    have hmul := mul_le_mul_of_nonneg_right hdiv (le_of_lt hexp_pos)
    rw [htarget] at hmul
    exact le_trans hmul hpack
  | false =>
    simp only [Bool.false_eq_true, ↓reduceIte] at hq hpack ⊢
    have hq_q : (q.val : ℚ) * (pos_denom.val : ℚ) ≤ (scaled_num.val : ℚ) := by exact_mod_cast hq
    have hdiv : (q.val : ℚ) ≤ (scaled_num.val : ℚ) / (pos_denom.val : ℚ) :=
      (le_div_iff₀ hdp_pos).mpr hq_q
    have hmul := mul_le_mul_of_nonneg_right hdiv (le_of_lt hexp_pos)
    rw [htarget] at hmul
    exact le_trans hpack hmul

theorem dyadic_div_outward_spec (a b : aeneas_cert.Dyadic) (round_up : Bool) :
    dyadic_div_outward a b round_up ⦃ optPost fun d =>
      b.toRat ≠ 0 ∧ d.Valid ∧
      if round_up then a.toRat / b.toRat ≤ d.toRat else d.toRat ≤ a.toRat / b.toRat ⦄ := by
  unfold dyadic_div_outward
  refine WP.spec_bind (valid_exp_spec a.e) ?_
  intro b1 _; cases b1 with
  | false => simp
  | true =>
    simp only [↓reduceIte]
    refine WP.spec_bind (valid_exp_spec b.e) ?_
    intro b2 _; cases b2 with
    | false => simp
    | true =>
      simp only [↓reduceIte]
      by_cases hbm0 : b.m = 0#i64
      · simp [hbm0]
      · simp only [hbm0, ↓reduceIte]
        have hb_ne : b.m.val ≠ 0 := by
          intro h; apply hbm0
          have hz : (0#i64 : Std.I64).val = 0 := by decide
          exact IScalar.eq_of_val_eq (h.trans hz.symm)
        have hb_toRat_ne : b.toRat ≠ 0 := by
          intro h; exact hb_ne ((dyadic_toRat_eq_zero_iff b).mp h)
        by_cases ham0 : a.m = 0#i64
        · simp only [ham0, ↓reduceIte, WP.spec_ok, optPost_some]
          have ha_toRat : a.toRat = 0 := (dyadic_toRat_eq_zero_iff a).mpr (by simp [ham0])
          refine ⟨hb_toRat_ne, dyadic_zero_valid, ?_⟩
          rw [dyadic_zero_toRat, ha_toRat, zero_div]
          cases round_up <;> simp
        · rw [ite_eq_right ham0, lift, bind_ok, lift, bind_ok]
          by_cases hneg : IScalar.cast .I128 b.m < 0#i128
          · rw [ite_eq_left hneg]
            have hbm_neg : b.m.val < 0 := by
              have h1 : (IScalar.cast .I128 b.m).val < 0 := by simpa using hneg
              rw [i64_cast_i128_val] at h1; exact h1
            refine try_branch_lift_spec (i128_checked_sub_opt 0#i128 (IScalar.cast .I128 a.m)) ?_
            intro nnum hnnum
            dsimp only []
            refine try_branch_lift_spec (i128_checked_sub_opt 0#i128 (IScalar.cast .I128 b.m)) ?_
            intro pden hpden
            dsimp only []
            have hz : (0#i128 : Std.I128).val = 0 := by decide
            rw [hz, i64_cast_i128_val] at hnnum hpden
            refine dyadic_div_body_spec a b nnum pden round_up (by omega) hb_ne ?_
            have hn : (nnum.val : ℚ) = -(a.m.val : ℚ) := by
              exact_mod_cast (by omega : nnum.val = -a.m.val)
            have hd : (pden.val : ℚ) = -(b.m.val : ℚ) := by
              exact_mod_cast (by omega : pden.val = -b.m.val)
            rw [hn, hd, neg_div_neg_eq]
          · rw [ite_eq_right hneg]
            have hbm_pos : 0 < (IScalar.cast .I128 b.m).val := by
              have h1 : ¬ ((IScalar.cast .I128 b.m).val < 0) := by simpa using hneg
              rw [i64_cast_i128_val] at h1 ⊢; omega
            refine dyadic_div_body_spec a b (IScalar.cast .I128 a.m) (IScalar.cast .I128 b.m)
              round_up hbm_pos hb_ne ?_
            rw [i64_cast_i128_val, i64_cast_i128_val]

theorem dyadic_div_lo_spec (a b : aeneas_cert.Dyadic) :
    dyadic_div_lo a b ⦃ optPost fun d => b.toRat ≠ 0 ∧ d.Valid ∧ d.toRat ≤ a.toRat / b.toRat ⦄ := by
  simpa [dyadic_div_lo] using dyadic_div_outward_spec a b false

theorem dyadic_div_hi_spec (a b : aeneas_cert.Dyadic) :
    dyadic_div_hi a b ⦃ optPost fun d => b.toRat ≠ 0 ∧ d.Valid ∧ a.toRat / b.toRat ≤ d.toRat ⦄ := by
  simpa [dyadic_div_hi] using dyadic_div_outward_spec a b true

theorem dyadic_min_spec (a b : aeneas_cert.Dyadic) :
    dyadic_min a b ⦃ optPost fun d => d.Valid ∧ d.toRat = min a.toRat b.toRat ⦄ := by
  unfold dyadic_min
  refine try_branch_spec (dyadic_cmp_spec a b) ?_
  rintro c ⟨ha_v, hb_v, hlt, _, hgt⟩
  by_cases hle : c <= 0#i8
  · simp only [hle, ↓reduceIte, WP.spec_ok, optPost_some]
    have hle' : c.val ≤ 0 := by simpa using hle
    have hab : a.toRat ≤ b.toRat := by
      by_contra h
      push Not at h
      have := hgt.mpr h
      omega
    exact ⟨ha_v, (min_eq_left hab).symm⟩
  · simp only [hle, ↓reduceIte, WP.spec_ok, optPost_some]
    have hgt' : 0 < c.val := by
      have : ¬ (c.val ≤ 0) := by simpa using hle
      omega
    have hba : b.toRat ≤ a.toRat := le_of_lt (hgt.mp hgt')
    exact ⟨hb_v, (min_eq_right hba).symm⟩

theorem dyadic_max_spec (a b : aeneas_cert.Dyadic) :
    dyadic_max a b ⦃ optPost fun d => d.Valid ∧ d.toRat = max a.toRat b.toRat ⦄ := by
  unfold dyadic_max
  refine try_branch_spec (dyadic_cmp_spec a b) ?_
  rintro c ⟨ha_v, hb_v, hlt, _, _⟩
  by_cases hge : c >= 0#i8
  · simp only [hge, ↓reduceIte, WP.spec_ok, optPost_some]
    have hge' : 0 ≤ c.val := by simpa [ge_iff_le] using hge
    have hba : b.toRat ≤ a.toRat := by
      by_contra h
      push Not at h
      have := hlt.mpr h
      omega
    exact ⟨ha_v, (max_eq_left hba).symm⟩
  · simp only [hge, ↓reduceIte, WP.spec_ok, optPost_some]
    have hlt' : c.val < 0 := by
      have : ¬ (0 ≤ c.val) := by simpa [ge_iff_le] using hge
      omega
    have hab : a.toRat ≤ b.toRat := le_of_lt (hlt.mp hlt')
    exact ⟨hb_v, (max_eq_right hab).symm⟩

theorem min4_spec (a b c d : aeneas_cert.Dyadic) :
    min4 a b c d ⦃ optPost fun r =>
      r.Valid ∧
      r.toRat ≤ a.toRat ∧ r.toRat ≤ b.toRat ∧ r.toRat ≤ c.toRat ∧ r.toRat ≤ d.toRat ⦄ := by
  unfold min4
  refine try_branch_spec (dyadic_min_spec a b) ?_
  rintro m1 ⟨_, hm1⟩
  refine try_branch_spec (dyadic_min_spec c d) ?_
  rintro m2 ⟨_, hm2⟩
  refine WP.spec_mono (dyadic_min_spec m1 m2) (optPost_mono fun r hr => ?_)
  rcases hr with ⟨hv, hr⟩
  rw [hr, hm1, hm2]
  exact ⟨hv,
    le_trans (min_le_left _ _) (min_le_left _ _),
    le_trans (min_le_left _ _) (min_le_right _ _),
    le_trans (min_le_right _ _) (min_le_left _ _),
    le_trans (min_le_right _ _) (min_le_right _ _)⟩

theorem max4_spec (a b c d : aeneas_cert.Dyadic) :
    max4 a b c d ⦃ optPost fun r =>
      r.Valid ∧
      a.toRat ≤ r.toRat ∧ b.toRat ≤ r.toRat ∧ c.toRat ≤ r.toRat ∧ d.toRat ≤ r.toRat ⦄ := by
  unfold max4
  refine try_branch_spec (dyadic_max_spec a b) ?_
  rintro m1 ⟨_, hm1⟩
  refine try_branch_spec (dyadic_max_spec c d) ?_
  rintro m2 ⟨_, hm2⟩
  refine WP.spec_mono (dyadic_max_spec m1 m2) (optPost_mono fun r hr => ?_)
  rcases hr with ⟨hv, hr⟩
  rw [hr, hm1, hm2]
  exact ⟨hv,
    le_trans (le_max_left _ _) (le_max_left _ _),
    le_trans (le_max_right _ _) (le_max_left _ _),
    le_trans (le_max_left _ _) (le_max_right _ _),
    le_trans (le_max_right _ _) (le_max_right _ _)⟩

/-! ## 5. Interval Arithmetic Specifications (`ℚ` and `ℝ`) -/

private theorem dyadic_toReal_le_iff (a b : aeneas_cert.Dyadic) :
    a.toReal ≤ b.toReal ↔ a.toRat ≤ b.toRat := by
  unfold aeneas_cert.Dyadic.toReal
  exact Rat.cast_le

private theorem dyadic_toReal_lt_iff (a b : aeneas_cert.Dyadic) :
    a.toReal < b.toReal ↔ a.toRat < b.toRat := by
  unfold aeneas_cert.Dyadic.toReal
  exact Rat.cast_lt

private theorem dyadic_toReal_zero :
    ({ m := 0#i64, e := 0#i32 } : aeneas_cert.Dyadic).toReal = 0 := by
  unfold aeneas_cert.Dyadic.toReal
  rw [dyadic_zero_toRat]; norm_num

private theorem dyadic_toReal_one :
    ({ m := 1#i64, e := 0#i32 } : aeneas_cert.Dyadic).toReal = 1 := by
  unfold aeneas_cert.Dyadic.toReal
  rw [dyadic_one_toRat]; norm_num

private theorem mul_in_endpoints {c y b₁ b₂ : ℝ} (h1 : b₁ ≤ y) (h2 : y ≤ b₂) :
    min (c * b₁) (c * b₂) ≤ c * y ∧ c * y ≤ max (c * b₁) (c * b₂) := by
  by_cases hc : 0 ≤ c
  · exact ⟨le_trans (min_le_left _ _) (mul_le_mul_of_nonneg_left h1 hc),
           le_trans (mul_le_mul_of_nonneg_left h2 hc) (le_max_right _ _)⟩
  · push Not at hc
    have hc' := le_of_lt hc
    exact ⟨le_trans (min_le_right _ _) (mul_le_mul_of_nonpos_left h2 hc'),
           le_trans (mul_le_mul_of_nonpos_left h1 hc') (le_max_left _ _)⟩

private theorem real_mul_in_corners {a₁ a₂ b₁ b₂ x y l u : ℝ}
    (hx1 : a₁ ≤ x) (hx2 : x ≤ a₂) (hy1 : b₁ ≤ y) (hy2 : y ≤ b₂)
    (hl11 : l ≤ a₁ * b₁) (hl12 : l ≤ a₁ * b₂) (hl21 : l ≤ a₂ * b₁) (hl22 : l ≤ a₂ * b₂)
    (hu11 : a₁ * b₁ ≤ u) (hu12 : a₁ * b₂ ≤ u) (hu21 : a₂ * b₁ ≤ u) (hu22 : a₂ * b₂ ≤ u) :
    l ≤ x * y ∧ x * y ≤ u := by
  have hx := mul_in_endpoints (c := y) hx1 hx2
  rw [mul_comm y a₁, mul_comm y a₂, mul_comm y x] at hx
  have h1 := mul_in_endpoints (c := a₁) hy1 hy2
  have h2 := mul_in_endpoints (c := a₂) hy1 hy2
  constructor
  · exact le_trans (le_min (le_trans (le_min hl11 hl12) h1.1) (le_trans (le_min hl21 hl22) h2.1))
      hx.1
  · exact le_trans hx.2
      (max_le (le_trans h1.2 (max_le hu11 hu12)) (le_trans h2.2 (max_le hu21 hu22)))

private theorem real_div_in_corners {a₁ a₂ b₁ b₂ x y l u : ℝ}
    (hx1 : a₁ ≤ x) (hx2 : x ≤ a₂) (hy1 : b₁ ≤ y) (hy2 : y ≤ b₂)
    (hb_nz : 0 < b₁ ∨ b₂ < 0)
    (hl11 : l ≤ a₁ / b₁) (hl12 : l ≤ a₁ / b₂) (hl21 : l ≤ a₂ / b₁) (hl22 : l ≤ a₂ / b₂)
    (hu11 : a₁ / b₁ ≤ u) (hu12 : a₁ / b₂ ≤ u) (hu21 : a₂ / b₁ ≤ u) (hu22 : a₂ / b₂ ≤ u) :
    l ≤ x / y ∧ x / y ≤ u := by
  have hinv : b₂⁻¹ ≤ y⁻¹ ∧ y⁻¹ ≤ b₁⁻¹ := by
    rcases hb_nz with hbpos | hbneg
    · exact ⟨inv_anti₀ (lt_of_lt_of_le hbpos hy1) hy2, inv_anti₀ hbpos hy1⟩
    · have h1 : 0 < -b₂ := by linarith
      have h2 : -b₂ ≤ -y := by linarith
      have h3 : -y ≤ -b₁ := by linarith
      have ha := inv_anti₀ h1 h2
      have hb := inv_anti₀ (lt_of_lt_of_le h1 h2) h3
      rw [inv_neg, inv_neg] at ha hb
      exact ⟨by linarith, by linarith⟩
  rw [div_eq_mul_inv] at hl11 hl12 hl21 hl22 hu11 hu12 hu21 hu22 ⊢
  exact real_mul_in_corners hx1 hx2 hinv.1 hinv.2 hl12 hl11 hl22 hl21 hu12 hu11 hu22 hu21

theorem point_iv_spec (d : aeneas_cert.Dyadic) :
    point_iv d ⦃ optPost fun iv => iv.Valid ∧ iv.lo = d ∧ iv.hi = d ⦄ := by
  unfold point_iv
  refine WP.spec_bind (valid_exp_spec d.e) ?_
  intro b hb
  cases b with
  | false => simp
  | true =>
    simp only [↓reduceIte, WP.spec_ok, optPost_some]
    exact ⟨⟨hb.mp rfl, hb.mp rfl, le_rfl⟩, trivial, trivial⟩

theorem iv_is_valid_spec (x : Interval) :
    iv_is_valid x ⦃ optPost fun b => b = true ↔ x.Valid ⦄ := by
  unfold iv_is_valid
  refine try_branch_spec (dyadic_cmp_spec x.lo x.hi) ?_
  rintro c ⟨hlo_v, hhi_v, _, _, hgt⟩
  simp only [WP.spec_ok, optPost_some]
  constructor
  · intro hle
    have hle' : c.val ≤ 0 := by simpa [decide_eq_true_eq] using hle
    have hrat : x.lo.toRat ≤ x.hi.toRat := by
      by_contra h
      push Not at h
      have := hgt.mpr h
      omega
    exact ⟨hlo_v, hhi_v, hrat⟩
  · rintro ⟨_, _, hrat⟩
    simp only [decide_eq_true_eq]
    change c.val ≤ 0
    by_contra h
    push Not at h
    have := hgt.mp h
    linarith

theorem iv_contains_spec (outer inner : Interval) :
    iv_contains outer inner ⦃ optPost fun b =>
      b = true →
      outer.Valid ∧ inner.Valid ∧
      outer.lo.toRat ≤ inner.lo.toRat ∧ inner.hi.toRat ≤ outer.hi.toRat ⦄ := by
  unfold iv_contains
  refine try_branch_spec (iv_is_valid_spec outer) ?_
  intro b1 hb1
  dsimp only []
  cases b1 with
  | false => simp
  | true =>
    simp only [↓reduceIte]
    have houter : outer.Valid := hb1.mp rfl
    refine try_branch_spec (iv_is_valid_spec inner) ?_
    intro b2 hb2
    dsimp only []
    cases b2 with
    | false => simp
    | true =>
      simp only [↓reduceIte]
      have hinner : inner.Valid := hb2.mp rfl
      refine try_branch_spec (dyadic_cmp_spec outer.lo inner.lo) ?_
      rintro c1 ⟨_, _, _, _, hgt1⟩
      dsimp only []
      refine try_branch_spec (dyadic_cmp_spec inner.hi outer.hi) ?_
      rintro c2 ⟨_, _, _, _, hgt2⟩
      dsimp only []
      by_cases h1 : c1 <= 0#i8
      · simp only [h1, ↓reduceIte, WP.spec_ok, optPost_some]
        intro h2
        have h1' : c1.val ≤ 0 := by simpa using h1
        have h2' : c2.val ≤ 0 := by simpa [decide_eq_true_eq] using h2
        have hlo : outer.lo.toRat ≤ inner.lo.toRat := by
          by_contra h; push Not at h; have := hgt1.mpr h; omega
        have hhi : inner.hi.toRat ≤ outer.hi.toRat := by
          by_contra h; push Not at h; have := hgt2.mpr h; omega
        exact ⟨houter, hinner, hlo, hhi⟩
      · simp [h1]

theorem iv_contains_strict_spec (outer inner : Interval) :
    iv_contains_strict outer inner ⦃ optPost fun b =>
      b = true →
      outer.Valid ∧ inner.Valid ∧
      outer.lo.toRat < inner.lo.toRat ∧ inner.hi.toRat < outer.hi.toRat ⦄ := by
  unfold iv_contains_strict
  refine try_branch_spec (iv_is_valid_spec outer) ?_
  intro b1 hb1
  dsimp only []
  cases b1 with
  | false => simp
  | true =>
    simp only [↓reduceIte]
    have houter : outer.Valid := hb1.mp rfl
    refine try_branch_spec (iv_is_valid_spec inner) ?_
    intro b2 hb2
    dsimp only []
    cases b2 with
    | false => simp
    | true =>
      simp only [↓reduceIte]
      have hinner : inner.Valid := hb2.mp rfl
      refine try_branch_spec (dyadic_cmp_spec outer.lo inner.lo) ?_
      rintro c1 ⟨_, _, hlt1, _, _⟩
      dsimp only []
      refine try_branch_spec (dyadic_cmp_spec inner.hi outer.hi) ?_
      rintro c2 ⟨_, _, hlt2, _, _⟩
      dsimp only []
      by_cases h1 : c1 < 0#i8
      · simp only [h1, ↓reduceIte, WP.spec_ok, optPost_some]
        intro h2
        have h1' : c1.val < 0 := by simpa using h1
        have h2' : c2.val < 0 := by simpa [decide_eq_true_eq] using h2
        exact ⟨houter, hinner, hlt1.mp h1', hlt2.mp h2'⟩
      · simp [h1]

theorem iv_contains_zero_spec (x : Interval) :
    iv_contains_zero x ⦃ optPost fun b =>
      x.Valid ∧ (b = true ↔ x.lo.toRat ≤ 0 ∧ 0 ≤ x.hi.toRat) ⦄ := by
  unfold iv_contains_zero
  refine try_branch_spec (iv_is_valid_spec x) ?_
  intro b hb
  dsimp only []
  cases b with
  | false => simp
  | true =>
    simp only [↓reduceIte]
    have hx : x.Valid := hb.mp rfl
    refine try_branch_spec (dyadic_cmp_spec x.lo { m := 0#i64, e := 0#i32 }) ?_
    rintro c1 ⟨_, _, _, _, hgt1⟩
    dsimp only []
    refine try_branch_spec (dyadic_cmp_spec { m := 0#i64, e := 0#i32 } x.hi) ?_
    rintro c2 ⟨_, _, _, _, hgt2⟩
    dsimp only []
    rw [dyadic_zero_toRat] at hgt1 hgt2
    by_cases h1 : c1 <= 0#i8
    · simp only [h1, ↓reduceIte, WP.spec_ok, optPost_some]
      have h1' : c1.val ≤ 0 := by simpa using h1
      have hlo : x.lo.toRat ≤ 0 := by
        by_contra h; push Not at h; have := hgt1.mpr h; omega
      refine ⟨hx, ?_⟩
      constructor
      · intro h2
        have h2' : c2.val ≤ 0 := by simpa [decide_eq_true_eq] using h2
        have hhi : 0 ≤ x.hi.toRat := by
          by_contra h; push Not at h; have := hgt2.mpr h; omega
        exact ⟨hlo, hhi⟩
      · rintro ⟨_, hhi⟩
        simp only [decide_eq_true_eq]
        change c2.val ≤ 0
        by_contra h; push Not at h; have := hgt2.mp h; linarith
    · simp only [h1, ↓reduceIte, WP.spec_ok, optPost_some]
      have h1' : 0 < c1.val := by
        have : ¬ (c1.val ≤ 0) := by simpa using h1
        omega
      have hlo_pos : 0 < x.lo.toRat := hgt1.mp h1'
      refine ⟨hx, ?_⟩
      constructor
      · intro h; cases h
      · rintro ⟨hlo_le, _⟩; linarith

theorem iv_add_spec (a b : Interval) :
    iv_add a b ⦃ optPost fun r =>
      a.Valid ∧ b.Valid ∧ r.Valid ∧
      r.lo.toRat ≤ a.lo.toRat + b.lo.toRat ∧
      a.hi.toRat + b.hi.toRat ≤ r.hi.toRat ∧
      ∀ x y : ℝ, a.memReal x → b.memReal y → r.memReal (x + y) ⦄ := by
  unfold iv_add
  refine try_branch_spec (iv_is_valid_spec a) ?_
  intro b1 hb1; dsimp only []
  cases b1 with
  | false => simp
  | true =>
    simp only [↓reduceIte]
    have ha : a.Valid := hb1.mp rfl
    refine try_branch_spec (iv_is_valid_spec b) ?_
    intro b2 hb2; dsimp only []
    cases b2 with
    | false => simp
    | true =>
      simp only [↓reduceIte]
      have hb : b.Valid := hb2.mp rfl
      refine try_branch_spec (dyadic_add_lo_spec a.lo b.lo) ?_
      rintro lo ⟨hlo_v, hlo⟩; dsimp only []
      refine try_branch_spec (dyadic_add_hi_spec a.hi b.hi) ?_
      rintro hi ⟨hhi_v, hhi⟩; dsimp only []
      simp only [WP.spec_ok, optPost_some]
      have hvalid : ({ lo, hi } : Interval).Valid :=
        ⟨hlo_v, hhi_v, by linarith [ha.2.2, hb.2.2]⟩
      refine ⟨ha, hb, hvalid, hlo, hhi, ?_⟩
      intro x y hx hy
      have hlo_r : lo.toReal ≤ a.lo.toReal + b.lo.toReal := by
        unfold aeneas_cert.Dyadic.toReal
        exact_mod_cast hlo
      have hhi_r : a.hi.toReal + b.hi.toReal ≤ hi.toReal := by
        unfold aeneas_cert.Dyadic.toReal
        exact_mod_cast hhi
      exact ⟨by linarith [hx.1, hy.1], by linarith [hx.2, hy.2]⟩

theorem iv_sub_spec (a b : Interval) :
    iv_sub a b ⦃ optPost fun r =>
      a.Valid ∧ b.Valid ∧ r.Valid ∧
      r.lo.toRat ≤ a.lo.toRat - b.hi.toRat ∧
      a.hi.toRat - b.lo.toRat ≤ r.hi.toRat ∧
      ∀ x y : ℝ, a.memReal x → b.memReal y → r.memReal (x - y) ⦄ := by
  unfold iv_sub
  refine try_branch_spec (iv_is_valid_spec a) ?_
  intro b1 hb1; dsimp only []
  cases b1 with
  | false => simp
  | true =>
    simp only [↓reduceIte]
    have ha : a.Valid := hb1.mp rfl
    refine try_branch_spec (iv_is_valid_spec b) ?_
    intro b2 hb2; dsimp only []
    cases b2 with
    | false => simp
    | true =>
      simp only [↓reduceIte]
      have hb : b.Valid := hb2.mp rfl
      refine try_branch_spec (dyadic_sub_lo_spec a.lo b.hi) ?_
      rintro lo ⟨hlo_v, hlo⟩; dsimp only []
      refine try_branch_spec (dyadic_sub_hi_spec a.hi b.lo) ?_
      rintro hi ⟨hhi_v, hhi⟩; dsimp only []
      simp only [WP.spec_ok, optPost_some]
      have hvalid : ({ lo, hi } : Interval).Valid :=
        ⟨hlo_v, hhi_v, by linarith [ha.2.2, hb.2.2]⟩
      refine ⟨ha, hb, hvalid, hlo, hhi, ?_⟩
      intro x y hx hy
      have hlo_r : lo.toReal ≤ a.lo.toReal - b.hi.toReal := by
        unfold aeneas_cert.Dyadic.toReal
        exact_mod_cast hlo
      have hhi_r : a.hi.toReal - b.lo.toReal ≤ hi.toReal := by
        unfold aeneas_cert.Dyadic.toReal
        exact_mod_cast hhi
      exact ⟨by linarith [hx.1, hy.2], by linarith [hx.2, hy.1]⟩

theorem iv_neg_spec (a : Interval) :
    iv_neg a ⦃ optPost fun r =>
      a.Valid ∧ r.Valid ∧
      r.lo.toRat = -a.hi.toRat ∧ r.hi.toRat = -a.lo.toRat ∧
      ∀ x : ℝ, a.memReal x → r.memReal (-x) ⦄ := by
  unfold iv_neg
  refine try_branch_spec (iv_is_valid_spec a) ?_
  intro b1 hb1; dsimp only []
  cases b1 with
  | false => simp
  | true =>
    simp only [↓reduceIte]
    have ha : a.Valid := hb1.mp rfl
    refine try_branch_spec (dyadic_neg_spec a.hi) ?_
    rintro lo ⟨hlo_v, hlo⟩; dsimp only []
    refine try_branch_spec (dyadic_neg_spec a.lo) ?_
    rintro hi ⟨hhi_v, hhi⟩; dsimp only []
    simp only [WP.spec_ok, optPost_some]
    have hvalid : ({ lo, hi } : Interval).Valid :=
      ⟨hlo_v, hhi_v, by linarith [ha.2.2]⟩
    refine ⟨ha, hvalid, hlo, hhi, ?_⟩
    intro x hx
    have hlo_r : lo.toReal = -a.hi.toReal := by
      unfold aeneas_cert.Dyadic.toReal; rw [hlo]; push_cast; rfl
    have hhi_r : hi.toReal = -a.lo.toReal := by
      unfold aeneas_cert.Dyadic.toReal; rw [hhi]; push_cast; rfl
    exact ⟨by linarith [hx.2], by linarith [hx.1]⟩

theorem iv_mul_spec (a b : Interval) :
    iv_mul a b ⦃ optPost fun r =>
      a.Valid ∧ b.Valid ∧ r.Valid ∧
      ∀ x y : ℝ, a.memReal x → b.memReal y → r.memReal (x * y) ⦄ := by
  unfold iv_mul
  refine try_branch_spec (iv_is_valid_spec a) ?_
  intro b1 hb1; dsimp only []
  cases b1 with
  | false => simp
  | true =>
    simp only [↓reduceIte]
    have ha : a.Valid := hb1.mp rfl
    refine try_branch_spec (iv_is_valid_spec b) ?_
    intro b2 hb2; dsimp only []
    cases b2 with
    | false => simp
    | true =>
      simp only [↓reduceIte]
      have hb : b.Valid := hb2.mp rfl
      refine try_branch_spec (dyadic_mul_lo_spec a.lo b.lo) ?_
      rintro l1 ⟨_, hl1⟩; dsimp only []
      refine try_branch_spec (dyadic_mul_lo_spec a.lo b.hi) ?_
      rintro l2 ⟨_, hl2⟩; dsimp only []
      refine try_branch_spec (dyadic_mul_lo_spec a.hi b.lo) ?_
      rintro l3 ⟨_, hl3⟩; dsimp only []
      refine try_branch_spec (dyadic_mul_lo_spec a.hi b.hi) ?_
      rintro l4 ⟨_, hl4⟩; dsimp only []
      refine try_branch_spec (dyadic_mul_hi_spec a.lo b.lo) ?_
      rintro u1 ⟨_, hu1⟩; dsimp only []
      refine try_branch_spec (dyadic_mul_hi_spec a.lo b.hi) ?_
      rintro u2 ⟨_, hu2⟩; dsimp only []
      refine try_branch_spec (dyadic_mul_hi_spec a.hi b.lo) ?_
      rintro u3 ⟨_, hu3⟩; dsimp only []
      refine try_branch_spec (dyadic_mul_hi_spec a.hi b.hi) ?_
      rintro u4 ⟨_, hu4⟩; dsimp only []
      refine try_branch_spec (min4_spec l1 l2 l3 l4) ?_
      rintro lo ⟨hlo_v, hlo1, hlo2, hlo3, hlo4⟩; dsimp only []
      refine try_branch_spec (max4_spec u1 u2 u3 u4) ?_
      rintro hi ⟨hhi_v, hhi1, hhi2, hhi3, hhi4⟩; dsimp only []
      simp only [WP.spec_ok, optPost_some]
      have hvalid : ({ lo, hi } : Interval).Valid :=
        ⟨hlo_v, hhi_v, le_trans (le_trans hlo1 hl1) (le_trans hu1 hhi1)⟩
      refine ⟨ha, hb, hvalid, ?_⟩
      intro x y hx hy
      have hc_l1 : lo.toReal ≤ a.lo.toReal * b.lo.toReal := by
        unfold aeneas_cert.Dyadic.toReal; exact_mod_cast le_trans hlo1 hl1
      have hc_l2 : lo.toReal ≤ a.lo.toReal * b.hi.toReal := by
        unfold aeneas_cert.Dyadic.toReal; exact_mod_cast le_trans hlo2 hl2
      have hc_l3 : lo.toReal ≤ a.hi.toReal * b.lo.toReal := by
        unfold aeneas_cert.Dyadic.toReal; exact_mod_cast le_trans hlo3 hl3
      have hc_l4 : lo.toReal ≤ a.hi.toReal * b.hi.toReal := by
        unfold aeneas_cert.Dyadic.toReal; exact_mod_cast le_trans hlo4 hl4
      have hc_u1 : a.lo.toReal * b.lo.toReal ≤ hi.toReal := by
        unfold aeneas_cert.Dyadic.toReal; exact_mod_cast le_trans hu1 hhi1
      have hc_u2 : a.lo.toReal * b.hi.toReal ≤ hi.toReal := by
        unfold aeneas_cert.Dyadic.toReal; exact_mod_cast le_trans hu2 hhi2
      have hc_u3 : a.hi.toReal * b.lo.toReal ≤ hi.toReal := by
        unfold aeneas_cert.Dyadic.toReal; exact_mod_cast le_trans hu3 hhi3
      have hc_u4 : a.hi.toReal * b.hi.toReal ≤ hi.toReal := by
        unfold aeneas_cert.Dyadic.toReal; exact_mod_cast le_trans hu4 hhi4
      exact real_mul_in_corners hx.1 hx.2 hy.1 hy.2 hc_l1 hc_l2 hc_l3 hc_l4 hc_u1 hc_u2 hc_u3 hc_u4

theorem iv_div_spec (a b : Interval) :
    iv_div a b ⦃ optPost fun r =>
      a.Valid ∧ b.Valid ∧ (0 < b.lo.toRat ∨ b.hi.toRat < 0) ∧ r.Valid ∧
      ∀ x y : ℝ, a.memReal x → b.memReal y → r.memReal (x / y) ⦄ := by
  unfold iv_div
  refine try_branch_spec (iv_is_valid_spec a) ?_
  intro b1 hb1; dsimp only []
  cases b1 with
  | false => simp
  | true =>
    simp only [↓reduceIte]
    have ha : a.Valid := hb1.mp rfl
    refine try_branch_spec (iv_contains_zero_spec b) ?_
    rintro has0 ⟨hb, hhas0⟩; dsimp only []
    cases has0 with
    | true => simp
    | false =>
      simp only [Bool.false_eq_true, ↓reduceIte]
      have hb_nz : 0 < b.lo.toRat ∨ b.hi.toRat < 0 := by
        by_contra h
        push Not at h
        have : false = true := hhas0.mpr h
        cases this
      refine try_branch_spec (dyadic_div_lo_spec a.lo b.lo) ?_
      rintro l1 ⟨_, _, hl1⟩; dsimp only []
      refine try_branch_spec (dyadic_div_lo_spec a.lo b.hi) ?_
      rintro l2 ⟨_, _, hl2⟩; dsimp only []
      refine try_branch_spec (dyadic_div_lo_spec a.hi b.lo) ?_
      rintro l3 ⟨_, _, hl3⟩; dsimp only []
      refine try_branch_spec (dyadic_div_lo_spec a.hi b.hi) ?_
      rintro l4 ⟨_, _, hl4⟩; dsimp only []
      refine try_branch_spec (dyadic_div_hi_spec a.lo b.lo) ?_
      rintro u1 ⟨_, _, hu1⟩; dsimp only []
      refine try_branch_spec (dyadic_div_hi_spec a.lo b.hi) ?_
      rintro u2 ⟨_, _, hu2⟩; dsimp only []
      refine try_branch_spec (dyadic_div_hi_spec a.hi b.lo) ?_
      rintro u3 ⟨_, _, hu3⟩; dsimp only []
      refine try_branch_spec (dyadic_div_hi_spec a.hi b.hi) ?_
      rintro u4 ⟨_, _, hu4⟩; dsimp only []
      refine try_branch_spec (min4_spec l1 l2 l3 l4) ?_
      rintro lo ⟨hlo_v, hlo1, hlo2, hlo3, hlo4⟩; dsimp only []
      refine try_branch_spec (max4_spec u1 u2 u3 u4) ?_
      rintro hi ⟨hhi_v, hhi1, hhi2, hhi3, hhi4⟩; dsimp only []
      simp only [WP.spec_ok, optPost_some]
      have hvalid : ({ lo, hi } : Interval).Valid :=
        ⟨hlo_v, hhi_v, le_trans (le_trans hlo1 hl1) (le_trans hu1 hhi1)⟩
      refine ⟨ha, hb, hb_nz, hvalid, ?_⟩
      intro x y hx hy
      have hb_nz_r : 0 < b.lo.toReal ∨ b.hi.toReal < 0 := by
        rcases hb_nz with h | h
        · left; unfold aeneas_cert.Dyadic.toReal; exact_mod_cast h
        · right; unfold aeneas_cert.Dyadic.toReal; exact_mod_cast h
      have hc_l1 : lo.toReal ≤ a.lo.toReal / b.lo.toReal := by
        unfold aeneas_cert.Dyadic.toReal; exact_mod_cast le_trans hlo1 hl1
      have hc_l2 : lo.toReal ≤ a.lo.toReal / b.hi.toReal := by
        unfold aeneas_cert.Dyadic.toReal; exact_mod_cast le_trans hlo2 hl2
      have hc_l3 : lo.toReal ≤ a.hi.toReal / b.lo.toReal := by
        unfold aeneas_cert.Dyadic.toReal; exact_mod_cast le_trans hlo3 hl3
      have hc_l4 : lo.toReal ≤ a.hi.toReal / b.hi.toReal := by
        unfold aeneas_cert.Dyadic.toReal; exact_mod_cast le_trans hlo4 hl4
      have hc_u1 : a.lo.toReal / b.lo.toReal ≤ hi.toReal := by
        unfold aeneas_cert.Dyadic.toReal; exact_mod_cast le_trans hu1 hhi1
      have hc_u2 : a.lo.toReal / b.hi.toReal ≤ hi.toReal := by
        unfold aeneas_cert.Dyadic.toReal; exact_mod_cast le_trans hu2 hhi2
      have hc_u3 : a.hi.toReal / b.lo.toReal ≤ hi.toReal := by
        unfold aeneas_cert.Dyadic.toReal; exact_mod_cast le_trans hu3 hhi3
      have hc_u4 : a.hi.toReal / b.hi.toReal ≤ hi.toReal := by
        unfold aeneas_cert.Dyadic.toReal; exact_mod_cast le_trans hu4 hhi4
      exact real_div_in_corners hx.1 hx.2 hy.1 hy.2 hb_nz_r
        hc_l1 hc_l2 hc_l3 hc_l4 hc_u1 hc_u2 hc_u3 hc_u4

/-! ## 6. Polynomial and Derivative Horner Evaluation Specifications (`ℝ`) -/

private noncomputable def coeffReal (coeffs : Array aeneas_cert.Dyadic 8#usize) (k : ℕ) : ℝ :=
  if h : k < 8 then (coeffs.val[k]'(by rw [coeffs.property]; exact h)).toReal else 0

private theorem polyOfCoeffs_eval (coeffs : Array aeneas_cert.Dyadic 8#usize) (deg : ℕ) (t : ℝ) :
    (polyOfCoeffs coeffs deg).eval t =
      ∑ k ∈ Finset.range (deg + 1), coeffReal coeffs k * t ^ k := by
  unfold polyOfCoeffs coeffReal
  rw [← Polynomial.coe_evalRingHom, map_sum]
  simp [Polynomial.coe_evalRingHom]

private theorem polyOfCoeffs_deriv_eval (coeffs : Array aeneas_cert.Dyadic 8#usize) (deg : ℕ) (t : ℝ) :
    (polyOfCoeffs coeffs deg).derivative.eval t =
      ∑ k ∈ Finset.range deg, ((k + 1 : ℕ) : ℝ) * coeffReal coeffs (k + 1) * t ^ k := by
  unfold polyOfCoeffs coeffReal
  rw [map_sum, ← Polynomial.coe_evalRingHom, map_sum, Finset.sum_range_succ']
  simp only [Polynomial.coe_evalRingHom, pow_zero, mul_one, Polynomial.derivative_C,
    Polynomial.eval_zero, add_zero]
  refine Finset.sum_congr rfl fun k _ => ?_
  rw [Polynomial.derivative_C_mul_X_pow, Polynomial.eval_mul,
    Polynomial.eval_C, Polynomial.eval_pow, Polynomial.eval_X]
  simp only [Nat.add_sub_cancel]
  ring

private noncomputable def hornerTail
    (coeffs : Array aeneas_cert.Dyadic 8#usize) (deg m : ℕ) (t : ℝ) : ℝ :=
  if deg < m then coeffReal coeffs deg
  else ∑ j ∈ Finset.range (deg - m + 1), coeffReal coeffs (m + j) * t ^ j

private theorem hornerTail_top (coeffs : Array aeneas_cert.Dyadic 8#usize)
    (deg : ℕ) (hdeg : deg ≤ 7) (t : ℝ) :
    hornerTail coeffs deg 7 t = coeffReal coeffs deg := by
  unfold hornerTail
  by_cases h : deg < 7
  · simp [h]
  · have h7 : deg = 7 := by omega
    subst h7
    simp

private theorem hornerTail_step (coeffs : Array aeneas_cert.Dyadic 8#usize)
    (deg k : ℕ) (t : ℝ) :
    hornerTail coeffs deg k t =
      if k < deg then hornerTail coeffs deg (k + 1) t * t + coeffReal coeffs k
      else hornerTail coeffs deg (k + 1) t := by
  by_cases hlt : k < deg
  · rw [ite_eq_left hlt]
    unfold hornerTail
    have h1 : ¬ (deg < k) := by omega
    have h2 : ¬ (deg < k + 1) := by omega
    rw [ite_eq_right h1, ite_eq_right h2]
    have hlen : deg - k = (deg - (k + 1)) + 1 := by omega
    rw [hlen, Finset.sum_range_succ', Finset.sum_mul]
    simp only [add_zero, pow_zero, mul_one]
    congr 1
    refine Finset.sum_congr rfl fun j _ => ?_
    have hidx : k + (j + 1) = k + 1 + j := by omega
    rw [hidx, pow_succ]
    ring
  · rw [ite_eq_right hlt]
    unfold hornerTail
    by_cases heq : deg = k
    · subst heq
      have h1 : ¬ (deg < deg) := lt_irrefl _
      have h2 : deg < deg + 1 := Nat.lt_succ_self _
      rw [ite_eq_right h1, ite_eq_left h2]
      simp
    · have h1 : deg < k := by omega
      have h2 : deg < k + 1 := by omega
      rw [ite_eq_left h1, ite_eq_left h2]

private theorem hornerTail_zero (coeffs : Array aeneas_cert.Dyadic 8#usize) (deg : ℕ) (t : ℝ) :
    hornerTail coeffs deg 0 t = (polyOfCoeffs coeffs deg).eval t := by
  rw [polyOfCoeffs_eval]
  unfold hornerTail
  simp

private noncomputable def derivHornerTail
    (coeffs : Array aeneas_cert.Dyadic 8#usize) (deg m : ℕ) (t : ℝ) : ℝ :=
  if deg < m then (deg : ℝ) * coeffReal coeffs deg
  else ∑ j ∈ Finset.range (deg - m + 1), ((m + j : ℕ) : ℝ) * coeffReal coeffs (m + j) * t ^ j

private theorem derivHornerTail_top (coeffs : Array aeneas_cert.Dyadic 8#usize)
    (deg : ℕ) (hdeg : deg ≤ 7) (t : ℝ) :
    derivHornerTail coeffs deg 7 t = (deg : ℝ) * coeffReal coeffs deg := by
  unfold derivHornerTail
  by_cases h : deg < 7
  · simp [h]
  · have h7 : deg = 7 := by omega
    subst h7
    simp

private theorem derivHornerTail_step (coeffs : Array aeneas_cert.Dyadic 8#usize)
    (deg k : ℕ) (t : ℝ) :
    derivHornerTail coeffs deg k t =
      if k < deg then derivHornerTail coeffs deg (k + 1) t * t + (k : ℝ) * coeffReal coeffs k
      else derivHornerTail coeffs deg (k + 1) t := by
  by_cases hlt : k < deg
  · rw [ite_eq_left hlt]
    unfold derivHornerTail
    have h1 : ¬ (deg < k) := by omega
    have h2 : ¬ (deg < k + 1) := by omega
    rw [ite_eq_right h1, ite_eq_right h2]
    have hlen : deg - k = (deg - (k + 1)) + 1 := by omega
    rw [hlen, Finset.sum_range_succ', Finset.sum_mul]
    simp only [add_zero, pow_zero, mul_one]
    congr 1
    refine Finset.sum_congr rfl fun j _ => ?_
    have hidx : k + (j + 1) = k + 1 + j := by omega
    rw [hidx, pow_succ]
    ring
  · rw [ite_eq_right hlt]
    unfold derivHornerTail
    by_cases heq : deg = k
    · subst heq
      have h1 : ¬ (deg < deg) := lt_irrefl _
      have h2 : deg < deg + 1 := Nat.lt_succ_self _
      rw [ite_eq_right h1, ite_eq_left h2]
      simp
    · have h1 : deg < k := by omega
      have h2 : deg < k + 1 := by omega
      rw [ite_eq_left h1, ite_eq_left h2]

private theorem derivHornerTail_one (coeffs : Array aeneas_cert.Dyadic 8#usize)
    (deg : ℕ) (hdeg : 1 ≤ deg) (t : ℝ) :
    derivHornerTail coeffs deg 1 t = (polyOfCoeffs coeffs deg).derivative.eval t := by
  rw [polyOfCoeffs_deriv_eval]
  unfold derivHornerTail
  have hnot : ¬ (deg < 1) := by omega
  rw [ite_eq_right hnot]
  have hlen : deg - 1 + 1 = deg := by omega
  rw [hlen]
  refine Finset.sum_congr rfl fun j _ => ?_
  have hidx : 1 + j = j + 1 := by omega
  rw [hidx]

theorem get_coeff_spec (coeffs : Array aeneas_cert.Dyadic 8#usize) (idx : Std.Usize) :
    get_coeff coeffs idx ⦃ optPost fun d =>
      idx.val < 8 ∧ d.toReal = coeffReal coeffs idx.val ⦄ := by
  unfold get_coeff
  have hlen : coeffs.length = 8 := by simp [Array.length]
  match h : idx.val with
  | 0 =>
    refine WP.spec_bind (Array.index_usize_spec coeffs 0#usize (by rw [hlen]; decide)) ?_
    intro d hd; simp only [WP.spec_ok, optPost_some]
    refine ⟨by omega, ?_⟩
    unfold coeffReal; simp [hd]
  | 1 =>
    refine WP.spec_bind (Array.index_usize_spec coeffs 1#usize (by rw [hlen]; decide)) ?_
    intro d hd; simp only [WP.spec_ok, optPost_some]
    refine ⟨by omega, ?_⟩
    unfold coeffReal; simp [hd]
  | 2 =>
    refine WP.spec_bind (Array.index_usize_spec coeffs 2#usize (by rw [hlen]; decide)) ?_
    intro d hd; simp only [WP.spec_ok, optPost_some]
    refine ⟨by omega, ?_⟩
    unfold coeffReal; simp [hd]
  | 3 =>
    refine WP.spec_bind (Array.index_usize_spec coeffs 3#usize (by rw [hlen]; decide)) ?_
    intro d hd; simp only [WP.spec_ok, optPost_some]
    refine ⟨by omega, ?_⟩
    unfold coeffReal; simp [hd]
  | 4 =>
    refine WP.spec_bind (Array.index_usize_spec coeffs 4#usize (by rw [hlen]; decide)) ?_
    intro d hd; simp only [WP.spec_ok, optPost_some]
    refine ⟨by omega, ?_⟩
    unfold coeffReal; simp [hd]
  | 5 =>
    refine WP.spec_bind (Array.index_usize_spec coeffs 5#usize (by rw [hlen]; decide)) ?_
    intro d hd; simp only [WP.spec_ok, optPost_some]
    refine ⟨by omega, ?_⟩
    unfold coeffReal; simp [hd]
  | 6 =>
    refine WP.spec_bind (Array.index_usize_spec coeffs 6#usize (by rw [hlen]; decide)) ?_
    intro d hd; simp only [WP.spec_ok, optPost_some]
    refine ⟨by omega, ?_⟩
    unfold coeffReal; simp [hd]
  | 7 =>
    refine WP.spec_bind (Array.index_usize_spec coeffs 7#usize (by rw [hlen]; decide)) ?_
    intro d hd; simp only [WP.spec_ok, optPost_some]
    refine ⟨by omega, ?_⟩
    unfold coeffReal; simp [hd]
  | n + 8 =>
    simp

theorem scaled_deriv_coeff_spec (c : aeneas_cert.Dyadic) (k : Std.Usize) :
    scaled_deriv_coeff c k ⦃ optPost fun iv =>
      iv.Valid ∧ 1 ≤ k.val ∧ k.val ≤ 7 ∧ iv.memReal ((k.val : ℝ) * c.toReal) ⦄ := by
  unfold scaled_deriv_coeff
  refine WP.spec_bind (valid_exp_spec c.e) ?_
  intro b _; cases b with
  | false => simp
  | true =>
    simp only [↓reduceIte]
    by_cases hk0 : k = 0#usize
    · simp [hk0]
    · simp only [hk0, ↓reduceIte]
      have hk_pos : 1 ≤ k.val := by
        have : k.val ≠ 0 := by
          intro h; apply hk0
          have hz : (0#usize : Std.Usize).val = 0 := by decide
          exact UScalar.eq_of_val_eq (h.trans hz.symm)
        omega
      by_cases hkgt : k > MAX_POLY_DEGREE
      · simp [hkgt]
      · rw [ite_eq_right hkgt, lift, bind_ok]
        have hk_le : k.val ≤ 7 := by
          have hm : MAX_POLY_DEGREE.val = 7 := by unfold MAX_POLY_DEGREE; decide
          have : ¬ (MAX_POLY_DEGREE.val < k.val) := by simpa [gt_iff_lt] using hkgt
          omega
        refine try_branch_spec (point_iv_spec { m := UScalar.hcast .I64 k, e := 0#i32 }) ?_
        rintro kiv ⟨_, hklo, hkhi⟩; dsimp only []
        refine try_branch_spec (point_iv_spec c) ?_
        rintro civ ⟨_, hclo, hchi⟩; dsimp only []
        refine WP.spec_mono (iv_mul_spec civ kiv) (optPost_mono fun iv hiv => ?_)
        rcases hiv with ⟨_, _, hvalid, hmul⟩
        refine ⟨hvalid, hk_pos, hk_le, ?_⟩
        have hc_mem : civ.memReal c.toReal := by
          unfold Interval.memReal; rw [hclo, hchi]; exact ⟨le_rfl, le_rfl⟩
        have hk_real : ({ m := UScalar.hcast .I64 k, e := 0#i32 } : aeneas_cert.Dyadic).toReal =
            (k.val : ℝ) := by
          unfold aeneas_cert.Dyadic.toReal aeneas_cert.Dyadic.toRat
          have he : (0#i32 : Std.I32).val = 0 := by decide
          rw [usize_hcast_i64_val k hk_le, he, zpow_zero, mul_one]
          norm_cast
        have hk_mem : kiv.memReal (k.val : ℝ) := by
          unfold Interval.memReal; rw [hklo, hkhi, hk_real]; exact ⟨le_rfl, le_rfl⟩
        have hres := hmul c.toReal (k.val : ℝ) hc_mem hk_mem
        rwa [mul_comm] at hres

theorem horner_step_spec (acc : Option Interval) (c : Option aeneas_cert.Dyadic) (x : Interval)
    (P : Interval → Prop) (Q : aeneas_cert.Dyadic → Prop)
    (hacc : optPost P acc) (hc : optPost Q c) :
    horner_step acc c x ⦃ optPost fun r =>
      ∃ a d, P a ∧ Q d ∧ r.Valid ∧
        ∀ va vx : ℝ, a.memReal va → x.memReal vx → r.memReal (va * vx + d.toReal) ⦄ := by
  unfold horner_step
  refine try_branch_opt_spec hacc ?_
  intro a ha; dsimp only []
  refine try_branch_opt_spec hc ?_
  intro d hd; dsimp only []
  refine try_branch_spec (point_iv_spec d) ?_
  rintro div ⟨_, hlo, hhi⟩; dsimp only []
  refine try_branch_spec (iv_mul_spec a x) ?_
  rintro prod ⟨_, _, _, hmul⟩; dsimp only []
  refine WP.spec_mono (iv_add_spec prod div) (optPost_mono fun r hr => ?_)
  rcases hr with ⟨_, _, hvalid, _, _, hadd⟩
  refine ⟨a, d, ha, hd, hvalid, ?_⟩
  intro va vx hva hvx
  have hd_mem : div.memReal d.toReal := by
    unfold Interval.memReal; rw [hlo, hhi]; exact ⟨le_rfl, le_rfl⟩
  exact hadd (va * vx) d.toReal (hmul va vx hva hvx) hd_mem

theorem deriv_horner_step_spec (acc : Option Interval) (c : Option aeneas_cert.Dyadic)
    (k : Std.Usize) (x : Interval)
    (P : Interval → Prop) (Q : aeneas_cert.Dyadic → Prop)
    (hacc : optPost P acc) (hc : optPost Q c) :
    deriv_horner_step acc c k x ⦃ optPost fun r =>
      ∃ a d, P a ∧ Q d ∧ r.Valid ∧
        ∀ va vx : ℝ, a.memReal va → x.memReal vx →
          r.memReal (va * vx + (k.val : ℝ) * d.toReal) ⦄ := by
  unfold deriv_horner_step
  refine try_branch_opt_spec hacc ?_
  intro a ha; dsimp only []
  refine try_branch_opt_spec hc ?_
  intro d hd; dsimp only []
  refine try_branch_spec (scaled_deriv_coeff_spec d k) ?_
  rintro sc ⟨_, _, _, hsc⟩; dsimp only []
  refine try_branch_spec (iv_mul_spec a x) ?_
  rintro prod ⟨_, _, _, hmul⟩; dsimp only []
  refine WP.spec_mono (iv_add_spec prod sc) (optPost_mono fun r hr => ?_)
  rcases hr with ⟨_, _, hvalid, _, _, hadd⟩
  refine ⟨a, d, ha, hd, hvalid, ?_⟩
  intro va vx hva hvx
  exact hadd (va * vx) ((k.val : ℝ) * d.toReal) (hmul va vx hva hvx) hsc

private theorem step_horner_spec
    (acc : Option Interval) (coeffs : Array aeneas_cert.Dyadic 8#usize)
    (degree k : Std.Usize) (x : Interval)
    (hacc : optPost (fun iv => iv.Valid ∧
      ∀ t : ℝ, x.memReal t → iv.memReal (hornerTail coeffs degree.val (k.val + 1) t)) acc) :
    step_horner acc coeffs degree k x ⦃ optPost fun iv =>
      iv.Valid ∧
      ∀ t : ℝ, x.memReal t → iv.memReal (hornerTail coeffs degree.val k.val t) ⦄ := by
  unfold step_horner
  by_cases hgt : degree > k
  · simp only [hgt, ↓reduceIte]
    have hlt : k.val < degree.val := by simpa [gt_iff_lt] using hgt
    refine WP.spec_bind (get_coeff_spec coeffs k) ?_
    intro oc hoc
    refine WP.spec_mono (horner_step_spec acc oc x _ _ hacc hoc) (optPost_mono fun r hr => ?_)
    rcases hr with ⟨a, d, ⟨_, ha⟩, ⟨_, hd⟩, hvalid, hstep⟩
    refine ⟨hvalid, ?_⟩
    intro t ht
    rw [hornerTail_step, ite_eq_left hlt, ← hd]
    exact hstep _ t (ha t ht) ht
  · simp only [hgt, ↓reduceIte, WP.spec_ok]
    have hnot : ¬ (k.val < degree.val) := by simpa [gt_iff_lt] using hgt
    refine optPost_mono (fun iv hiv => ?_) acc hacc
    refine ⟨hiv.1, ?_⟩
    intro t ht
    rw [hornerTail_step, ite_eq_right hnot]
    exact hiv.2 t ht

private theorem step_deriv_horner_spec
    (acc : Option Interval) (coeffs : Array aeneas_cert.Dyadic 8#usize)
    (degree k : Std.Usize) (x : Interval)
    (hacc : optPost (fun iv => iv.Valid ∧
      ∀ t : ℝ, x.memReal t → iv.memReal (derivHornerTail coeffs degree.val (k.val + 1) t)) acc) :
    step_deriv_horner acc coeffs degree k x ⦃ optPost fun iv =>
      iv.Valid ∧
      ∀ t : ℝ, x.memReal t → iv.memReal (derivHornerTail coeffs degree.val k.val t) ⦄ := by
  unfold step_deriv_horner
  by_cases hgt : degree > k
  · simp only [hgt, ↓reduceIte]
    have hlt : k.val < degree.val := by simpa [gt_iff_lt] using hgt
    refine WP.spec_bind (get_coeff_spec coeffs k) ?_
    intro oc hoc
    refine WP.spec_mono (deriv_horner_step_spec acc oc k x _ _ hacc hoc)
      (optPost_mono fun r hr => ?_)
    rcases hr with ⟨a, d, ⟨_, ha⟩, ⟨_, hd⟩, hvalid, hstep⟩
    refine ⟨hvalid, ?_⟩
    intro t ht
    rw [derivHornerTail_step, ite_eq_left hlt, ← hd]
    exact hstep _ t (ha t ht) ht
  · simp only [hgt, ↓reduceIte, WP.spec_ok]
    have hnot : ¬ (k.val < degree.val) := by simpa [gt_iff_lt] using hgt
    refine optPost_mono (fun iv hiv => ?_) acc hacc
    refine ⟨hiv.1, ?_⟩
    intro t ht
    rw [derivHornerTail_step, ite_eq_right hnot]
    exact hiv.2 t ht

theorem poly_eval_iv_spec
    (coeffs : Array aeneas_cert.Dyadic 8#usize) (degree : Std.Usize) (x : Interval) :
    poly_eval_iv coeffs degree x ⦃ optPost fun iv =>
      degree.val ≤ 7 ∧ x.Valid ∧ iv.Valid ∧
      ∀ t : ℝ, x.memReal t → iv.memReal ((polyOfCoeffs coeffs degree.val).eval t) ⦄ := by
  unfold poly_eval_iv
  by_cases hgt : degree > MAX_POLY_DEGREE
  · simp [hgt]
  · rw [ite_eq_right hgt]
    have hdeg : degree.val ≤ 7 := by
      have hm : MAX_POLY_DEGREE.val = 7 := by unfold MAX_POLY_DEGREE; decide
      have : ¬ (MAX_POLY_DEGREE.val < degree.val) := by simpa [gt_iff_lt] using hgt
      omega
    refine try_branch_spec (iv_is_valid_spec x) ?_
    intro b hb; dsimp only []
    cases b with
    | false => simp
    | true =>
      simp only [↓reduceIte]
      have hx : x.Valid := hb.mp rfl
      refine try_branch_spec (get_coeff_spec coeffs degree) ?_
      rintro c ⟨_, hc⟩; dsimp only []
      refine try_branch_spec (point_iv_spec c) ?_
      rintro acc0 ⟨hacc0_v, hlo0, hhi0⟩; dsimp only []
      have h0 : optPost (fun iv => iv.Valid ∧
          ∀ t : ℝ, x.memReal t → iv.memReal (hornerTail coeffs degree.val ((6#usize : Std.Usize).val + 1) t))
          (some acc0) := by
        refine ⟨hacc0_v, fun t _ => ?_⟩
        have h6 : (6#usize : Std.Usize).val + 1 = 7 := by decide
        rw [h6, hornerTail_top coeffs degree.val hdeg t, ← hc]
        unfold Interval.memReal; rw [hlo0, hhi0]; exact ⟨le_rfl, le_rfl⟩
      refine WP.spec_bind (step_horner_spec (some acc0) coeffs degree 6#usize x h0) ?_
      intro a6 ha6
      refine WP.spec_bind (step_horner_spec a6 coeffs degree 5#usize x (by simpa using ha6)) ?_
      intro a5 ha5
      refine WP.spec_bind (step_horner_spec a5 coeffs degree 4#usize x (by simpa using ha5)) ?_
      intro a4 ha4
      refine WP.spec_bind (step_horner_spec a4 coeffs degree 3#usize x (by simpa using ha4)) ?_
      intro a3 ha3
      refine WP.spec_bind (step_horner_spec a3 coeffs degree 2#usize x (by simpa using ha3)) ?_
      intro a2 ha2
      refine WP.spec_bind (step_horner_spec a2 coeffs degree 1#usize x (by simpa using ha2)) ?_
      intro a1 ha1
      refine WP.spec_mono (step_horner_spec a1 coeffs degree 0#usize x (by simpa using ha1))
        (optPost_mono fun iv hiv => ?_)
      refine ⟨hdeg, hx, hiv.1, fun t ht => ?_⟩
      have hz : (0#usize : Std.Usize).val = 0 := by decide
      have hres := hiv.2 t ht
      rw [hz, hornerTail_zero] at hres
      exact hres

theorem poly_deriv_eval_iv_spec
    (coeffs : Array aeneas_cert.Dyadic 8#usize) (degree : Std.Usize) (x : Interval) :
    poly_deriv_eval_iv coeffs degree x ⦃ optPost fun iv =>
      degree.val ≤ 7 ∧ x.Valid ∧ iv.Valid ∧
      ∀ t : ℝ, x.memReal t → iv.memReal ((polyOfCoeffs coeffs degree.val).derivative.eval t) ⦄ := by
  unfold poly_deriv_eval_iv
  by_cases hgt : degree > MAX_POLY_DEGREE
  · simp [hgt]
  · rw [ite_eq_right hgt]
    have hdeg : degree.val ≤ 7 := by
      have hm : MAX_POLY_DEGREE.val = 7 := by unfold MAX_POLY_DEGREE; decide
      have : ¬ (MAX_POLY_DEGREE.val < degree.val) := by simpa [gt_iff_lt] using hgt
      omega
    refine try_branch_spec (iv_is_valid_spec x) ?_
    intro b hb; dsimp only []
    cases b with
    | false => simp
    | true =>
      simp only [↓reduceIte]
      have hx : x.Valid := hb.mp rfl
      refine try_branch_spec (get_coeff_spec coeffs 0#usize) ?_
      intro c0 _; dsimp only []
      refine try_branch_spec (point_iv_spec c0) ?_
      intro _ _; dsimp only []
      by_cases hdeg0 : degree = 0#usize
      · rw [ite_eq_left hdeg0]
        refine WP.spec_mono (point_iv_spec { m := 0#i64, e := 0#i32 })
          (optPost_mono fun iv hiv => ?_)
        rcases hiv with ⟨hvalid, hlo, hhi⟩
        refine ⟨hdeg, hx, hvalid, fun t _ => ?_⟩
        have hdv : degree.val = 0 := by simp [hdeg0]
        rw [hdv, polyOfCoeffs_deriv_eval]
        simp only [Finset.range_zero, Finset.sum_empty]
        unfold Interval.memReal
        rw [hlo, hhi, dyadic_toReal_zero]
        exact ⟨le_rfl, le_rfl⟩
      · rw [ite_eq_right hdeg0]
        have hdeg1 : 1 ≤ degree.val := by
          have : degree.val ≠ 0 := by
            intro h; apply hdeg0
            have hz : (0#usize : Std.Usize).val = 0 := by decide
            exact UScalar.eq_of_val_eq (h.trans hz.symm)
          omega
        refine try_branch_spec (get_coeff_spec coeffs degree) ?_
        rintro cd ⟨_, hcd⟩; dsimp only []
        refine try_branch_spec (scaled_deriv_coeff_spec cd degree) ?_
        rintro acc0 ⟨hacc0_v, _, _, hacc0_mem⟩; dsimp only []
        have h0 : optPost (fun iv => iv.Valid ∧
            ∀ t : ℝ, x.memReal t →
              iv.memReal (derivHornerTail coeffs degree.val ((6#usize : Std.Usize).val + 1) t))
            (some acc0) := by
          refine ⟨hacc0_v, fun t _ => ?_⟩
          have h6 : (6#usize : Std.Usize).val + 1 = 7 := by decide
          rw [h6, derivHornerTail_top coeffs degree.val hdeg t, ← hcd]
          exact hacc0_mem
        refine WP.spec_bind (step_deriv_horner_spec (some acc0) coeffs degree 6#usize x h0) ?_
        intro a6 ha6
        refine WP.spec_bind
          (step_deriv_horner_spec a6 coeffs degree 5#usize x (by simpa using ha6)) ?_
        intro a5 ha5
        refine WP.spec_bind
          (step_deriv_horner_spec a5 coeffs degree 4#usize x (by simpa using ha5)) ?_
        intro a4 ha4
        refine WP.spec_bind
          (step_deriv_horner_spec a4 coeffs degree 3#usize x (by simpa using ha4)) ?_
        intro a3 ha3
        refine WP.spec_bind
          (step_deriv_horner_spec a3 coeffs degree 2#usize x (by simpa using ha3)) ?_
        intro a2 ha2
        refine WP.spec_mono
          (step_deriv_horner_spec a2 coeffs degree 1#usize x (by simpa using ha2))
          (optPost_mono fun iv hiv => ?_)
        refine ⟨hdeg, hx, hiv.1, fun t ht => ?_⟩
        have h1 : (1#usize : Std.Usize).val = 1 := by decide
        have hres := hiv.2 t ht
        rw [h1, derivHornerTail_one coeffs degree.val hdeg1 t] at hres
        exact hres

/-! ## 7. Milestone 1: End-to-End `ℝ`-Soundness of `check_ivt_root` -/

private theorem poly_continuousOn (p : Polynomial ℝ) (s : Set ℝ) :
    ContinuousOn (fun x => p.eval x) s :=
  (continuous_iff_continuousAt.mpr fun x => (p.hasDerivAt x).continuousAt).continuousOn

theorem check_ivt_root_spec
    (coeffs : Array aeneas_cert.Dyadic 8#usize) (deg : Std.Usize) (a b : aeneas_cert.Dyadic) :
    check_ivt_root coeffs deg a b ⦃ optPost fun ok_root =>
      ok_root = true →
      a.toReal < b.toReal ∧
      ∃ r : ℝ, a.toReal < r ∧ r < b.toReal ∧ (polyOfCoeffs coeffs deg.val).eval r = 0 ⦄ := by
  unfold check_ivt_root
  by_cases hgt : deg > MAX_POLY_DEGREE
  · simp [hgt]
  · rw [ite_eq_right hgt]
    refine try_branch_spec (point_iv_spec a) ?_
    rintro a_iv ⟨_, halo, hahi⟩; dsimp only []
    refine try_branch_spec (point_iv_spec b) ?_
    rintro b_iv ⟨_, hblo, hbhi⟩; dsimp only []
    refine try_branch_spec (dyadic_cmp_spec a b) ?_
    rintro cmp_ab ⟨_, _, hlt_ab, _, _⟩; dsimp only []
    by_cases hge : cmp_ab >= 0#i8
    · simp [hge]
    · rw [ite_eq_right hge]
      have hab_lt_rat : a.toRat < b.toRat := by
        have h1 : cmp_ab.val < 0 := by
          have : ¬ (0 ≤ cmp_ab.val) := by simpa [ge_iff_le] using hge
          omega
        exact hlt_ab.mp h1
      have hab_lt : a.toReal < b.toReal := (dyadic_toReal_lt_iff a b).mpr hab_lt_rat
      refine try_branch_spec (poly_eval_iv_spec coeffs deg a_iv) ?_
      rintro fa ⟨_, _, _, hfa⟩; dsimp only []
      refine try_branch_spec (poly_eval_iv_spec coeffs deg b_iv) ?_
      rintro fb ⟨_, _, _, hfb⟩; dsimp only []
      have ha_mem : a_iv.memReal a.toReal := by
        unfold Interval.memReal; rw [halo, hahi]; exact ⟨le_rfl, le_rfl⟩
      have hb_mem : b_iv.memReal b.toReal := by
        unfold Interval.memReal; rw [hblo, hbhi]; exact ⟨le_rfl, le_rfl⟩
      have hpa := hfa a.toReal ha_mem
      have hpb := hfb b.toReal hb_mem
      refine try_branch_spec (dyadic_cmp_spec fa.lo { m := 0#i64, e := 0#i32 }) ?_
      rintro fa_lo_s ⟨_, _, _, _, hgt_fa_lo⟩; dsimp only []
      refine try_branch_spec (dyadic_cmp_spec fa.hi { m := 0#i64, e := 0#i32 }) ?_
      rintro fa_hi_s ⟨_, _, hlt_fa_hi, _, _⟩; dsimp only []
      refine try_branch_spec (dyadic_cmp_spec fb.lo { m := 0#i64, e := 0#i32 }) ?_
      rintro fb_lo_s ⟨_, _, _, _, hgt_fb_lo⟩; dsimp only []
      refine try_branch_spec (dyadic_cmp_spec fb.hi { m := 0#i64, e := 0#i32 }) ?_
      rintro fb_hi_s ⟨_, _, hlt_fb_hi, _, _⟩; dsimp only []
      rw [dyadic_zero_toRat] at hgt_fa_lo hlt_fa_hi hgt_fb_lo hlt_fb_hi
      have hpos_neg :
          fa_lo_s > 0#i8 → fb_hi_s < 0#i8 →
          a.toReal < b.toReal ∧
          ∃ r : ℝ, a.toReal < r ∧ r < b.toReal ∧ (polyOfCoeffs coeffs deg.val).eval r = 0 := by
        intro h1 h2
        have h1' : 0 < fa_lo_s.val := by simpa [gt_iff_lt] using h1
        have h2' : fb_hi_s.val < 0 := by simpa using h2
        have hfa_pos : 0 < fa.lo.toReal := by
          unfold aeneas_cert.Dyadic.toReal; exact_mod_cast hgt_fa_lo.mp h1'
        have hfb_neg : fb.hi.toReal < 0 := by
          unfold aeneas_cert.Dyadic.toReal; exact_mod_cast hlt_fb_hi.mp h2'
        have hpa_pos : 0 < (polyOfCoeffs coeffs deg.val).eval a.toReal := lt_of_lt_of_le hfa_pos hpa.1
        have hpb_neg : (polyOfCoeffs coeffs deg.val).eval b.toReal < 0 := lt_of_le_of_lt hpb.2 hfb_neg
        have hmem0 : (0 : ℝ) ∈ Set.Icc ((polyOfCoeffs coeffs deg.val).eval b.toReal)
            ((polyOfCoeffs coeffs deg.val).eval a.toReal) :=
          ⟨le_of_lt hpb_neg, le_of_lt hpa_pos⟩
        rcases intermediate_value_Icc' (le_of_lt hab_lt)
            (poly_continuousOn (polyOfCoeffs coeffs deg.val) _) hmem0 with ⟨r, ⟨har, hrb⟩, hpr⟩
        refine ⟨hab_lt, r, ?_, ?_, hpr⟩
        · exact lt_of_le_of_ne har (fun h => by subst h; linarith)
        · exact lt_of_le_of_ne hrb (fun h => by subst h; linarith)
      by_cases hneg_a : fa_hi_s < 0#i8
      · rw [ite_eq_left hneg_a]
        by_cases hpos_b : fb_lo_s > 0#i8
        · rw [ite_eq_left hpos_b]; simp only [WP.spec_ok, optPost_some]
          intro _
          have h1' : fa_hi_s.val < 0 := by simpa using hneg_a
          have h2' : 0 < fb_lo_s.val := by simpa [gt_iff_lt] using hpos_b
          have hfa_neg : fa.hi.toReal < 0 := by
            unfold aeneas_cert.Dyadic.toReal; exact_mod_cast hlt_fa_hi.mp h1'
          have hfb_pos : 0 < fb.lo.toReal := by
            unfold aeneas_cert.Dyadic.toReal; exact_mod_cast hgt_fb_lo.mp h2'
          have hpa_neg : (polyOfCoeffs coeffs deg.val).eval a.toReal < 0 := lt_of_le_of_lt hpa.2 hfa_neg
          have hpb_pos : 0 < (polyOfCoeffs coeffs deg.val).eval b.toReal := lt_of_lt_of_le hfb_pos hpb.1
          have hmem0 : (0 : ℝ) ∈ Set.Icc ((polyOfCoeffs coeffs deg.val).eval a.toReal)
              ((polyOfCoeffs coeffs deg.val).eval b.toReal) :=
            ⟨le_of_lt hpa_neg, le_of_lt hpb_pos⟩
          rcases intermediate_value_Icc (le_of_lt hab_lt)
              (poly_continuousOn (polyOfCoeffs coeffs deg.val) _) hmem0 with ⟨r, ⟨har, hrb⟩, hpr⟩
          refine ⟨hab_lt, r, ?_, ?_, hpr⟩
          · exact lt_of_le_of_ne har (fun h => by subst h; linarith)
          · exact lt_of_le_of_ne hrb (fun h => by subst h; linarith)
        · rw [ite_eq_right hpos_b]
          by_cases hpos_a : fa_lo_s > 0#i8
          · rw [ite_eq_left hpos_a]; simp only [WP.spec_ok, optPost_some]
            intro hneg_b
            exact hpos_neg hpos_a (by simpa [decide_eq_true_eq] using hneg_b)
          · simp [hpos_a]
      · rw [ite_eq_right hneg_a]
        by_cases hpos_a : fa_lo_s > 0#i8
        · rw [ite_eq_left hpos_a]; simp only [WP.spec_ok, optPost_some]
          intro hneg_b
          exact hpos_neg hpos_a (by simpa [decide_eq_true_eq] using hneg_b)
        · simp [hpos_a]

/-- Milestone 1: End-to-end `ℝ`-soundness of `check_ivt_root`. -/
theorem check_ivt_root_sound
    (coeffs : Array aeneas_cert.Dyadic 8#usize) (deg : Std.Usize) (a b : aeneas_cert.Dyadic)
    (h : check_ivt_root coeffs deg a b = ok (some true)) :
    a.toReal < b.toReal ∧
    ∃ r : ℝ, a.toReal < r ∧ r < b.toReal ∧ (polyOfCoeffs coeffs deg.val).eval r = 0 :=
  spec_of_eq_ok (check_ivt_root_spec coeffs deg a b) h rfl

/-! ## 8. Milestone 2: End-to-End `ℝ`-Soundness of `check_krawczyk_root` -/

theorem check_krawczyk_root_spec
    (coeffs : Array aeneas_cert.Dyadic 8#usize) (deg : Std.Usize)
    (x_box : Interval) (y_pt precond_m : aeneas_cert.Dyadic) :
    check_krawczyk_root coeffs deg x_box y_pt precond_m ⦃ optPost fun ok_root =>
      ok_root = true →
      x_box.lo.toReal ≤ x_box.hi.toReal ∧
      ∃! r : ℝ,
        x_box.lo.toReal ≤ r ∧ r ≤ x_box.hi.toReal ∧
        (polyOfCoeffs coeffs deg.val).eval r = 0 ∧
        (polyOfCoeffs coeffs deg.val).derivative.eval r ≠ 0 ⦄ := by
  unfold check_krawczyk_root
  by_cases hgt : deg > MAX_POLY_DEGREE
  · simp [hgt]
  · rw [ite_eq_right hgt]
    refine try_branch_spec (iv_is_valid_spec x_box) ?_
    intro b_valid hb_valid; dsimp only []
    cases b_valid with
    | false => simp
    | true =>
      rw [ite_eq_left rfl]
      have hx_valid : x_box.Valid := hb_valid.mp rfl
      have hab : x_box.lo.toReal ≤ x_box.hi.toReal :=
        (dyadic_toReal_le_iff x_box.lo x_box.hi).mpr hx_valid.2.2
      refine try_branch_spec (point_iv_spec y_pt) ?_
      rintro y_iv ⟨_, hylo, hyhi⟩; dsimp only []
      refine try_branch_spec (point_iv_spec precond_m) ?_
      rintro m_iv ⟨_, hmlo, hmhi⟩; dsimp only []
      by_cases hm0 : precond_m.m = 0#i64
      · simp [hm0]
      · rw [ite_eq_right hm0]
        have hm_ne_rat : precond_m.toRat ≠ 0 := by
          intro h
          have h0 : precond_m.m.val = 0 := (dyadic_toRat_eq_zero_iff precond_m).mp h
          apply hm0
          have hz : (0#i64 : Std.I64).val = 0 := by decide
          exact IScalar.eq_of_val_eq (h0.trans hz.symm)
        have hm_ne : precond_m.toReal ≠ 0 := by
          unfold aeneas_cert.Dyadic.toReal
          exact_mod_cast hm_ne_rat
        refine try_branch_spec (iv_contains_spec x_box y_iv) ?_
        intro hy_in hhy_in; dsimp only []
        cases hy_in with
        | false => simp
        | true =>
          rw [ite_eq_left rfl]
          have hy_box : x_box.memReal y_pt.toReal := by
            rcases hhy_in rfl with ⟨_, _, hlo, hhi⟩
            rw [hylo] at hlo; rw [hyhi] at hhi
            exact ⟨(dyadic_toReal_le_iff _ _).mpr hlo, (dyadic_toReal_le_iff _ _).mpr hhi⟩
          refine try_branch_spec (poly_deriv_eval_iv_spec coeffs deg x_box) ?_
          rintro df_x ⟨_, _, _, hdf_x⟩; dsimp only []
          refine try_branch_spec (iv_contains_zero_spec df_x) ?_
          rintro df_has0 ⟨_, hdf_has0⟩; dsimp only []
          cases df_has0 with
          | true => simp
          | false =>
            rw [ite_eq_right Bool.false_ne_true]
            have hdf_nz : ∀ t : ℝ, x_box.memReal t →
                (polyOfCoeffs coeffs deg.val).derivative.eval t ≠ 0 := by
              intro t ht hzero
              have hmem := hdf_x t ht
              rw [hzero] at hmem
              have hlo0 : df_x.lo.toRat ≤ 0 := by
                have : (df_x.lo.toRat : ℝ) ≤ 0 := hmem.1
                exact_mod_cast this
              have hhi0 : 0 ≤ df_x.hi.toRat := by
                have : (0 : ℝ) ≤ (df_x.hi.toRat : ℝ) := hmem.2
                exact_mod_cast this
              have : false = true := hdf_has0.mpr ⟨hlo0, hhi0⟩
              cases this
            refine try_branch_spec (poly_eval_iv_spec coeffs deg y_iv) ?_
            rintro f_y ⟨_, _, _, hf_y⟩; dsimp only []
            refine try_branch_spec (iv_div_spec f_y m_iv) ?_
            rintro fy_over_m ⟨_, _, _, _, hfy_over_m⟩; dsimp only []
            refine try_branch_spec (iv_sub_spec y_iv fy_over_m) ?_
            rintro newton_pt ⟨_, _, _, _, _, hnewton_pt⟩; dsimp only []
            refine try_branch_spec (iv_div_spec df_x m_iv) ?_
            rintro df_over_m ⟨_, _, _, _, hdf_over_m⟩; dsimp only []
            refine try_branch_spec (point_iv_spec { m := 1#i64, e := 0#i32 }) ?_
            rintro one_iv ⟨_, h1lo, h1hi⟩; dsimp only []
            refine try_branch_spec (iv_sub_spec one_iv df_over_m) ?_
            rintro slope ⟨_, _, _, _, _, hslope⟩; dsimp only []
            refine try_branch_spec (iv_sub_spec x_box y_iv) ?_
            rintro x_minus_y ⟨_, _, _, _, _, hx_minus_y⟩; dsimp only []
            refine try_branch_spec (iv_mul_spec slope x_minus_y) ?_
            rintro corr ⟨_, _, _, hcorr⟩; dsimp only []
            refine try_branch_spec (iv_add_spec newton_pt corr) ?_
            rintro krawczyk ⟨_, _, _, _, _, hkrawczyk⟩; dsimp only []
            refine WP.spec_mono (iv_contains_spec x_box krawczyk)
              (optPost_mono fun ok_k hok_k => ?_)
            intro htrue
            rcases hok_k htrue with ⟨_, _, hk_lo, hk_hi⟩
            have hk_sub : ∀ z : ℝ, krawczyk.memReal z → x_box.memReal z := by
              intro z hz
              have hlo_r : x_box.lo.toReal ≤ krawczyk.lo.toReal :=
                (dyadic_toReal_le_iff _ _).mpr hk_lo
              have hhi_r : krawczyk.hi.toReal ≤ x_box.hi.toReal :=
                (dyadic_toReal_le_iff _ _).mpr hk_hi
              exact ⟨le_trans hlo_r hz.1, le_trans hz.2 hhi_r⟩
            set p : Polynomial ℝ := polyOfCoeffs coeffs deg.val
            set a : ℝ := x_box.lo.toReal
            set b : ℝ := x_box.hi.toReal
            set y : ℝ := y_pt.toReal
            set m : ℝ := precond_m.toReal
            have hy_mem_yiv : y_iv.memReal y := by
              unfold Interval.memReal; rw [hylo, hyhi]; exact ⟨le_rfl, le_rfl⟩
            have hm_mem_miv : m_iv.memReal m := by
              unfold Interval.memReal; rw [hmlo, hmhi]; exact ⟨le_rfl, le_rfl⟩
            have h1_mem_1iv : one_iv.memReal 1 := by
              unfold Interval.memReal; rw [h1lo, h1hi, dyadic_toReal_one]; exact ⟨le_rfl, le_rfl⟩
            -- Step 1: MVT => for every x ∈ [a, b], g(x) := x - p(x)/m ∈ K(X, y) ⊆ [a, b].
            have hg_in : ∀ x : ℝ, a ≤ x → x ≤ b → a ≤ x - p.eval x / m ∧ x - p.eval x / m ≤ b := by
              intro x hax hxb
              have hx_box : x_box.memReal x := ⟨hax, hxb⟩
              have hex_c : ∃ c : ℝ, x_box.memReal c ∧ p.eval x - p.eval y = p.derivative.eval c * (x - y) := by
                rcases lt_trichotomy x y with hlt | heq | hgt
                · rcases exists_hasDerivAt_eq_slope (fun t => p.eval t) (fun t => p.derivative.eval t)
                      hlt (poly_continuousOn p _) (fun t _ => p.hasDerivAt t) with ⟨c, ⟨hxc, hcy⟩, hslope_eq⟩
                  refine ⟨c, ⟨le_trans hax (le_of_lt hxc), le_trans (le_of_lt hcy) hy_box.2⟩, ?_⟩
                  have hne : y - x ≠ 0 := sub_ne_zero.mpr (ne_of_gt hlt)
                  have hmul : p.derivative.eval c * (y - x) = p.eval y - p.eval x := by
                    rw [hslope_eq, div_mul_cancel₀ _ hne]
                  linarith
                · refine ⟨y, hy_box, ?_⟩
                  rw [heq]; ring
                · rcases exists_hasDerivAt_eq_slope (fun t => p.eval t) (fun t => p.derivative.eval t)
                      hgt (poly_continuousOn p _) (fun t _ => p.hasDerivAt t) with ⟨c, ⟨hyc, hcx⟩, hslope_eq⟩
                  refine ⟨c, ⟨le_trans hy_box.1 (le_of_lt hyc), le_trans (le_of_lt hcx) hxb⟩, ?_⟩
                  have hne : x - y ≠ 0 := sub_ne_zero.mpr (ne_of_gt hgt)
                  have hmul : p.derivative.eval c * (x - y) = p.eval x - p.eval y := by
                    rw [hslope_eq, div_mul_cancel₀ _ hne]
                  linarith
              rcases hex_c with ⟨c, hc_box, hmvt⟩
              have hg_eq : x - p.eval x / m =
                  (y - p.eval y / m) + (1 - p.derivative.eval c / m) * (x - y) := by
                have hpx : p.eval x = p.eval y + p.derivative.eval c * (x - y) := by linarith
                rw [hpx]
                have hm_ne' : m ≠ 0 := hm_ne
                field_simp [hm_ne']
                ring
              have hmem_k : krawczyk.memReal (x - p.eval x / m) := by
                rw [hg_eq]
                exact hkrawczyk _ _
                  (hnewton_pt y (p.eval y / m) hy_mem_yiv
                    (hfy_over_m (p.eval y) m (hf_y y hy_mem_yiv) hm_mem_miv))
                  (hcorr (1 - p.derivative.eval c / m) (x - y)
                    (hslope 1 (p.derivative.eval c / m) h1_mem_1iv
                      (hdf_over_m (p.derivative.eval c) m (hdf_x c hc_box) hm_mem_miv))
                    (hx_minus_y x y hx_box hy_mem_yiv))
              exact hk_sub _ hmem_k
            -- Step 2: Evaluate g at endpoints a and b => p(a)/m ≤ 0 ≤ p(b)/m => 1D IVT gives root r ∈ [a, b].
            have hga := (hg_in a le_rfl hab).1
            have hgb := (hg_in b hab le_rfl).2
            have hpa_div : p.eval a / m ≤ 0 := by linarith
            have hpb_div : 0 ≤ p.eval b / m := by linarith
            have hex_r : ∃ r : ℝ, a ≤ r ∧ r ≤ b ∧ p.eval r = 0 := by
              rcases lt_or_gt_of_ne hm_ne with hm_neg | hm_pos
              · have hpa_nn : 0 ≤ p.eval a := by
                  have hmul := mul_nonneg_of_nonpos_of_nonpos hpa_div (le_of_lt hm_neg)
                  rwa [div_mul_cancel₀ _ hm_ne] at hmul
                have hpb_np : p.eval b ≤ 0 := by
                  have hmul := mul_nonpos_of_nonneg_of_nonpos hpb_div (le_of_lt hm_neg)
                  rwa [div_mul_cancel₀ _ hm_ne] at hmul
                rcases intermediate_value_Icc' hab (poly_continuousOn p _)
                    (show (0 : ℝ) ∈ Set.Icc (p.eval b) (p.eval a) from ⟨hpb_np, hpa_nn⟩) with
                  ⟨r, ⟨har, hrb⟩, hpr⟩
                exact ⟨r, har, hrb, hpr⟩
              · have hpa_np : p.eval a ≤ 0 := by
                  have hmul := mul_nonpos_of_nonpos_of_nonneg hpa_div (le_of_lt hm_pos)
                  rwa [div_mul_cancel₀ _ hm_ne] at hmul
                have hpb_nn : 0 ≤ p.eval b := by
                  have hmul := mul_nonneg hpb_div (le_of_lt hm_pos)
                  rwa [div_mul_cancel₀ _ hm_ne] at hmul
                rcases intermediate_value_Icc hab (poly_continuousOn p _)
                    (show (0 : ℝ) ∈ Set.Icc (p.eval a) (p.eval b) from ⟨hpa_np, hpb_nn⟩) with
                  ⟨r, ⟨har, hrb⟩, hpr⟩
                exact ⟨r, har, hrb, hpr⟩
            -- Step 3: Nonvanishing derivative + Rolle's theorem gives uniqueness and p'(r) ≠ 0.
            rcases hex_r with ⟨r, har, hrb, hpr⟩
            refine ⟨hab, r, ⟨har, hrb, hpr, hdf_nz r ⟨har, hrb⟩⟩, ?_⟩
            rintro r' ⟨har', hr'b, hpr', _⟩
            by_contra hne
            rcases lt_or_gt_of_ne hne with hlt | hgt
            · rcases exists_hasDerivAt_eq_zero hlt (poly_continuousOn p _) (hpr'.trans hpr.symm)
                  (fun t _ => p.hasDerivAt t) with ⟨c, ⟨h1, h2⟩, hc0⟩
              exact hdf_nz c ⟨le_trans har' (le_of_lt h1), le_trans (le_of_lt h2) hrb⟩ hc0
            · rcases exists_hasDerivAt_eq_zero hgt (poly_continuousOn p _) (hpr.trans hpr'.symm)
                  (fun t _ => p.hasDerivAt t) with ⟨c, ⟨h1, h2⟩, hc0⟩
              exact hdf_nz c ⟨le_trans har (le_of_lt h1), le_trans (le_of_lt h2) hr'b⟩ hc0

/-- Milestone 2: End-to-end `ℝ`-soundness of `check_krawczyk_root` (existence, uniqueness, and
    nonvanishing derivative, including boundary and point-box roots). -/
theorem check_krawczyk_root_sound
    (coeffs : Array aeneas_cert.Dyadic 8#usize) (deg : Std.Usize)
    (x_box : Interval) (y_pt precond_m : aeneas_cert.Dyadic)
    (h : check_krawczyk_root coeffs deg x_box y_pt precond_m = ok (some true)) :
    x_box.lo.toReal ≤ x_box.hi.toReal ∧
    ∃! r : ℝ,
      x_box.lo.toReal ≤ r ∧ r ≤ x_box.hi.toReal ∧
      (polyOfCoeffs coeffs deg.val).eval r = 0 ∧
      (polyOfCoeffs coeffs deg.val).derivative.eval r ≠ 0 :=
  spec_of_eq_ok (check_krawczyk_root_spec coeffs deg x_box y_pt precond_m) h rfl

/-! ## 9. Computable `ℤ` Evaluation Bridge & Constructive Witnesses -/

private def i128Min : ℤ := -(2 ^ 127)
private def i128Max : ℤ := 2 ^ 127 - 1
private def i64Min : ℤ := -(2 ^ 63)
private def i64Max : ℤ := 2 ^ 63 - 1
private def i32Min : ℤ := -(2 ^ 31)
private def i32Max : ℤ := 2 ^ 31 - 1
private def u32Max : ℕ := 2 ^ 32 - 1

private def cAddI128 (a b : ℤ) : Option ℤ :=
  let r := a + b; if decide (i128Min ≤ r) && decide (r ≤ i128Max) then some r else none
private def cSubI128 (a b : ℤ) : Option ℤ :=
  let r := a - b; if decide (i128Min ≤ r) && decide (r ≤ i128Max) then some r else none
private def cMulI128 (a b : ℤ) : Option ℤ :=
  let r := a * b; if decide (i128Min ≤ r) && decide (r ≤ i128Max) then some r else none
private def cDivI128 (a b : ℤ) : Option ℤ :=
  if decide (b = 0) || (decide (a = i128Min) && decide (b = -1)) then none else some (Int.tdiv a b)
private def cRemI128 (a b : ℤ) : Option ℤ :=
  if decide (b = 0) then none else some (Int.tmod a b)
private def cAddI32 (a b : ℤ) : Option ℤ :=
  let r := a + b; if decide (i32Min ≤ r) && decide (r ≤ i32Max) then some r else none
private def cSubI32 (a b : ℤ) : Option ℤ :=
  let r := a - b; if decide (i32Min ≤ r) && decide (r ≤ i32Max) then some r else none
private def cSubI64 (a b : ℤ) : Option ℤ :=
  let r := a - b; if decide (i64Min ≤ r) && decide (r ≤ i64Max) then some r else none
private def cAddU32 (a b : ℕ) : Option ℕ :=
  let r := a + b; if decide (r ≤ u32Max) then some r else none

private structure PDyadic where
  m : ℤ
  e : ℤ
deriving DecidableEq

private structure PInterval where
  lo : PDyadic
  hi : PDyadic
deriving DecidableEq

private def dyadicToP (d : aeneas_cert.Dyadic) : PDyadic := ⟨d.m.val, d.e.val⟩
private def ivToP (iv : Interval) : PInterval := ⟨dyadicToP iv.lo, dyadicToP iv.hi⟩
private def coeffsToP (c : Array aeneas_cert.Dyadic 8#usize) : List PDyadic :=
  c.val.map dyadicToP

private def validExpP (e : ℤ) : Bool := decide ((-60 : ℤ) ≤ e) && decide (e ≤ 60)

private def cmpI128P (a b : ℤ) : ℤ :=
  if a < b then -1 else if a > b then 1 else 0

private def pow2I128P (shift : ℕ) : Option ℤ :=
  if shift > 126 then none else some ((2 : ℤ) ^ shift)

private def divPosOutwardP (num denom : ℤ) (roundUp : Bool) : Option ℤ :=
  if denom ≤ 0 then none
  else (cDivI128 num denom).bind fun q =>
    (cRemI128 num denom).bind fun r =>
      if roundUp then
        if r > 0 then cAddI128 q 1 else some q
      else
        if r < 0 then cSubI128 q 1 else some q

private def divPow2OutwardTailP (val : ℤ) (shift : ℕ) (roundUp : Bool) : Option ℤ :=
  if shift ≥ 127 then
    if val > 0 then some (if roundUp then 1 else 0)
    else some (if roundUp then 0 else -1)
  else (pow2I128P shift).bind fun d => divPosOutwardP val d roundUp

private def divPow2OutwardP (val : ℤ) (shift : ℕ) (roundUp : Bool) : Option ℤ :=
  if shift = 0 then some val
  else if val = 0 then some 0
  else if shift = 127 then
    if val = i128Min then some (-1) else divPow2OutwardTailP val shift roundUp
  else divPow2OutwardTailP val shift roundUp

private def shrinkLoopP (roundUp : Bool) : ℕ → ℤ → ℤ → ℕ → Bool → ℤ × ℤ × Bool
  | 0, v, e, _, ok1 => (v, e, ok1)
  | n + 1, v, e, steps, ok1 =>
    if ok1 && (decide (v < i64Min) || decide (v > i64Max)) && decide (steps < 66) then
      let (v1, e1, ok2) :=
        if e ≥ 60 then (v, e, false)
        else match divPosOutwardP v 2 roundUp with
        | none => (v, e, false)
        | some nv =>
          match cAddI32 e 1 with
          | none => (nv, e, false)
          | some ne => (nv, ne, true)
      match cAddU32 steps 1 with
      | none => shrinkLoopP roundUp n v1 e1 steps false
      | some ns => shrinkLoopP roundUp n v1 e1 ns ok2
    else (v, e, ok1)

private def shrinkToI64P (val exp : ℤ) (roundUp : Bool) : Option PDyadic :=
  let (v, e, ok1) := shrinkLoopP roundUp 68 val exp 0 true
  if !ok1 || decide (v < i64Min) || decide (v > i64Max) || !validExpP e then none
  else if v = 0 then some ⟨0, 0⟩
  else some ⟨v, e⟩

private def packI128P (val exp : ℤ) (roundUp : Bool) : Option PDyadic :=
  if val = 0 then some ⟨0, 0⟩
  else if exp < -60 then
    (cSubI32 (-60) exp).bind fun drop =>
      if drop > 127 then
        let v := if val > 0 then (if roundUp then 1 else 0) else (if roundUp then 0 else -1)
        shrinkToI64P v (-60) roundUp
      else (divPow2OutwardP val drop.toNat roundUp).bind fun v =>
        shrinkToI64P v (-60) roundUp
  else if exp > 60 then
    (cSubI32 exp 60).bind fun lft =>
      if lft > 63 then none
      else (pow2I128P lft.toNat).bind fun factor =>
        (cMulI128 val factor).bind fun v =>
          shrinkToI64P v 60 roundUp
  else shrinkToI64P val exp roundUp

private def dyadicCmpTailP (a b : PDyadic) : Option ℤ :=
  if a.e ≥ b.e then
    (cSubI32 a.e b.e).bind fun diff =>
      if diff ≥ 64 then some (if a.m > 0 then 1 else -1)
      else (pow2I128P diff.toNat).bind fun p2 =>
        (cMulI128 a.m p2).bind fun lhs =>
          some (cmpI128P lhs b.m)
  else
    (cSubI32 b.e a.e).bind fun diff =>
      if diff ≥ 64 then some (if b.m > 0 then -1 else 1)
      else (pow2I128P diff.toNat).bind fun p2 =>
        (cMulI128 b.m p2).bind fun rhs =>
          some (cmpI128P a.m rhs)

private def dyadicCmpP (a b : PDyadic) : Option ℤ :=
  if !validExpP a.e || !validExpP b.e then none
  else if a.m = 0 && b.m = 0 then some 0
  else if a.m ≥ 0 && b.m ≤ 0 then some 1
  else if a.m ≤ 0 && b.m ≥ 0 then some (-1)
  else dyadicCmpTailP a b

private def dyadicAddHiLoP (hiM hiE loM loE : ℤ) (roundUp : Bool) : Option PDyadic :=
  (cSubI32 hiE loE).bind fun diff =>
    if diff ≤ 62 then
      (pow2I128P diff.toNat).bind fun p2 =>
        (cMulI128 hiM p2).bind fun scaled =>
          (cAddI128 scaled loM).bind fun sum =>
            packI128P sum loE roundUp
    else
      (cSubI32 hiE 62).bind fun newE =>
        (cSubI32 diff 62).bind fun shiftLo =>
          (pow2I128P 62).bind fun p62 =>
            (cMulI128 hiM p62).bind fun hiScaled =>
              (divPow2OutwardP loM shiftLo.toNat roundUp).bind fun loScaled =>
                (cAddI128 hiScaled loScaled).bind fun sum =>
                  packI128P sum newE roundUp

private def dyadicAddOrderedP (am ae bm be : ℤ) (roundUp : Bool) : Option PDyadic :=
  if ae ≥ be then dyadicAddHiLoP am ae bm be roundUp
  else dyadicAddHiLoP bm be am ae roundUp

private def dyadicAddSignedP (a b : PDyadic) (negB roundUp : Bool) : Option PDyadic :=
  if !validExpP a.e || !validExpP b.e then none
  else
    let bmOpt := if negB then cSubI128 0 b.m else some b.m
    bmOpt.bind fun bm =>
      if a.m = 0 && bm = 0 then some ⟨0, 0⟩
      else if a.m = 0 then packI128P bm b.e roundUp
      else if bm = 0 then packI128P a.m a.e roundUp
      else dyadicAddOrderedP a.m a.e bm b.e roundUp

private def dyadicNegP (a : PDyadic) : Option PDyadic :=
  if !validExpP a.e then none
  else (cSubI64 0 a.m).bind fun nm => some ⟨nm, a.e⟩

private def dyadicMulOutwardP (a b : PDyadic) (roundUp : Bool) : Option PDyadic :=
  if !validExpP a.e || !validExpP b.e then none
  else (cMulI128 a.m b.m).bind fun p =>
    (cAddI32 a.e b.e).bind fun e => packI128P p e roundUp

private def scaleLoopP (limit negLimit : ℤ) : ℕ → ℤ → ℤ → Bool → ℤ × ℤ × Bool
  | 0, num, shift, ok1 => (num, shift, ok1)
  | n + 1, num, shift, ok1 =>
    if ok1 && decide (num ≥ negLimit) && decide (num ≤ limit) && decide (shift < 125) then
      let (num1, ok2) :=
        match cMulI128 num 2 with
        | none => (num, false)
        | some n2 => (n2, true)
      match cAddI32 shift 1 with
      | none => scaleLoopP limit negLimit n num1 shift false
      | some s2 => scaleLoopP limit negLimit n num1 s2 ok2
    else (num, shift, ok1)

private def scaleDivNumeratorP (num : ℤ) : Option (ℤ × ℤ) :=
  (pow2I128P 124).bind fun lim =>
    (cSubI128 0 lim).bind fun negLim =>
      let (n1, sh, ok1) := scaleLoopP lim negLim 127 num 0 true
      if ok1 then some (n1, sh) else none

private def dyadicDivBodyP (ae be normNum posDenom : ℤ) (roundUp : Bool) : Option PDyadic :=
  (scaleDivNumeratorP normNum).bind fun p =>
    (divPosOutwardP p.1 posDenom roundUp).bind fun q =>
      (cSubI32 ae be).bind fun ed =>
        (cSubI32 ed p.2).bind fun exp =>
          packI128P q exp roundUp

private def dyadicDivOutwardP (a b : PDyadic) (roundUp : Bool) : Option PDyadic :=
  if !validExpP a.e || !validExpP b.e || decide (b.m = 0) then none
  else if a.m = 0 then some ⟨0, 0⟩
  else if b.m < 0 then
    (cSubI128 0 a.m).bind fun nn =>
      (cSubI128 0 b.m).bind fun pd =>
        dyadicDivBodyP a.e b.e nn pd roundUp
  else dyadicDivBodyP a.e b.e a.m b.m roundUp

private def dyadicMinP (a b : PDyadic) : Option PDyadic :=
  (dyadicCmpP a b).bind fun c => some (if c ≤ 0 then a else b)
private def dyadicMaxP (a b : PDyadic) : Option PDyadic :=
  (dyadicCmpP a b).bind fun c => some (if c ≥ 0 then a else b)
private def min4P (a b c d : PDyadic) : Option PDyadic :=
  (dyadicMinP a b).bind fun x => (dyadicMinP c d).bind fun y => dyadicMinP x y
private def max4P (a b c d : PDyadic) : Option PDyadic :=
  (dyadicMaxP a b).bind fun x => (dyadicMaxP c d).bind fun y => dyadicMaxP x y

private def pointIvP (d : PDyadic) : Option PInterval :=
  if validExpP d.e then some ⟨d, d⟩ else none
private def ivIsValidP (x : PInterval) : Option Bool :=
  (dyadicCmpP x.lo x.hi).bind fun c => some (decide (c ≤ 0))
private def ivContainsP (outer inner : PInterval) : Option Bool :=
  (ivIsValidP outer).bind fun b1 =>
    if !b1 then some false
    else (ivIsValidP inner).bind fun b2 =>
      if !b2 then some false
      else (dyadicCmpP outer.lo inner.lo).bind fun c1 =>
        (dyadicCmpP inner.hi outer.hi).bind fun c2 =>
          some (decide (c1 ≤ 0) && decide (c2 ≤ 0))
private def ivContainsZeroP (x : PInterval) : Option Bool :=
  (ivIsValidP x).bind fun b =>
    if !b then none
    else (dyadicCmpP x.lo ⟨0, 0⟩).bind fun c1 =>
      (dyadicCmpP ⟨0, 0⟩ x.hi).bind fun c2 =>
        some (decide (c1 ≤ 0) && decide (c2 ≤ 0))

private def ivAddP (a b : PInterval) : Option PInterval :=
  (ivIsValidP a).bind fun b1 =>
    if !b1 then none
    else (ivIsValidP b).bind fun b2 =>
      if !b2 then none
      else (dyadicAddSignedP a.lo b.lo false false).bind fun lo =>
        (dyadicAddSignedP a.hi b.hi false true).bind fun hi =>
          some ⟨lo, hi⟩

private def ivSubP (a b : PInterval) : Option PInterval :=
  (ivIsValidP a).bind fun b1 =>
    if !b1 then none
    else (ivIsValidP b).bind fun b2 =>
      if !b2 then none
      else (dyadicAddSignedP a.lo b.hi true false).bind fun lo =>
        (dyadicAddSignedP a.hi b.lo true true).bind fun hi =>
          some ⟨lo, hi⟩

private def ivMulP (a b : PInterval) : Option PInterval :=
  (ivIsValidP a).bind fun b1 =>
    if !b1 then none
    else (ivIsValidP b).bind fun b2 =>
      if !b2 then none
      else (dyadicMulOutwardP a.lo b.lo false).bind fun l1 =>
        (dyadicMulOutwardP a.lo b.hi false).bind fun l2 =>
        (dyadicMulOutwardP a.hi b.lo false).bind fun l3 =>
        (dyadicMulOutwardP a.hi b.hi false).bind fun l4 =>
        (dyadicMulOutwardP a.lo b.lo true).bind fun u1 =>
        (dyadicMulOutwardP a.lo b.hi true).bind fun u2 =>
        (dyadicMulOutwardP a.hi b.lo true).bind fun u3 =>
        (dyadicMulOutwardP a.hi b.hi true).bind fun u4 =>
        (min4P l1 l2 l3 l4).bind fun lo =>
        (max4P u1 u2 u3 u4).bind fun hi =>
        some ⟨lo, hi⟩

private def ivDivP (a b : PInterval) : Option PInterval :=
  (ivIsValidP a).bind fun b1 =>
    if !b1 then none
    else (ivContainsZeroP b).bind fun has0 =>
      if has0 then none
      else (dyadicDivOutwardP a.lo b.lo false).bind fun l1 =>
        (dyadicDivOutwardP a.lo b.hi false).bind fun l2 =>
        (dyadicDivOutwardP a.hi b.lo false).bind fun l3 =>
        (dyadicDivOutwardP a.hi b.hi false).bind fun l4 =>
        (dyadicDivOutwardP a.lo b.lo true).bind fun u1 =>
        (dyadicDivOutwardP a.lo b.hi true).bind fun u2 =>
        (dyadicDivOutwardP a.hi b.lo true).bind fun u3 =>
        (dyadicDivOutwardP a.hi b.hi true).bind fun u4 =>
        (min4P l1 l2 l3 l4).bind fun lo =>
        (max4P u1 u2 u3 u4).bind fun hi =>
        some ⟨lo, hi⟩

private def getCoeffP (coeffs : List PDyadic) (idx : ℕ) : Option PDyadic :=
  if idx < 8 then coeffs[idx]? else none

private def scaledDerivCoeffP (c : PDyadic) (k : ℕ) : Option PInterval :=
  if !validExpP c.e || decide (k = 0) || decide (k > 7) then none
  else (pointIvP ⟨(k : ℤ), 0⟩).bind fun kiv =>
    (pointIvP c).bind fun civ => ivMulP civ kiv

private def hornerStepP (acc : Option PInterval) (c : Option PDyadic) (x : PInterval) :
    Option PInterval :=
  acc.bind fun a => c.bind fun d =>
    (pointIvP d).bind fun div => (ivMulP a x).bind fun prod => ivAddP prod div

private def derivHornerStepP (acc : Option PInterval) (c : Option PDyadic) (k : ℕ)
    (x : PInterval) : Option PInterval :=
  acc.bind fun a => c.bind fun d =>
    (scaledDerivCoeffP d k).bind fun sc => (ivMulP a x).bind fun prod => ivAddP prod sc

private def stepHornerP (acc : Option PInterval) (coeffs : List PDyadic) (deg k : ℕ)
    (x : PInterval) : Option PInterval :=
  if deg > k then hornerStepP acc (getCoeffP coeffs k) x else acc

private def stepDerivHornerP (acc : Option PInterval) (coeffs : List PDyadic) (deg k : ℕ)
    (x : PInterval) : Option PInterval :=
  if deg > k then derivHornerStepP acc (getCoeffP coeffs k) k x else acc

private def polyEvalIvP (coeffs : List PDyadic) (deg : ℕ) (x : PInterval) : Option PInterval :=
  if deg > 7 then none
  else (ivIsValidP x).bind fun b =>
    if !b then none
    else (getCoeffP coeffs deg).bind fun c =>
      (pointIvP c).bind fun acc0 =>
        let a6 := stepHornerP (some acc0) coeffs deg 6 x
        let a5 := stepHornerP a6 coeffs deg 5 x
        let a4 := stepHornerP a5 coeffs deg 4 x
        let a3 := stepHornerP a4 coeffs deg 3 x
        let a2 := stepHornerP a3 coeffs deg 2 x
        let a1 := stepHornerP a2 coeffs deg 1 x
        stepHornerP a1 coeffs deg 0 x

private def polyDerivEvalIvP (coeffs : List PDyadic) (deg : ℕ) (x : PInterval) :
    Option PInterval :=
  if deg > 7 then none
  else (ivIsValidP x).bind fun b =>
    if !b then none
    else (getCoeffP coeffs 0).bind fun c0 =>
      (pointIvP c0).bind fun _ =>
        if deg = 0 then pointIvP ⟨0, 0⟩
        else (getCoeffP coeffs deg).bind fun cd =>
          (scaledDerivCoeffP cd deg).bind fun acc0 =>
            let a6 := stepDerivHornerP (some acc0) coeffs deg 6 x
            let a5 := stepDerivHornerP a6 coeffs deg 5 x
            let a4 := stepDerivHornerP a5 coeffs deg 4 x
            let a3 := stepDerivHornerP a4 coeffs deg 3 x
            let a2 := stepDerivHornerP a3 coeffs deg 2 x
            stepDerivHornerP a2 coeffs deg 1 x

private def checkIvtRootP (coeffs : List PDyadic) (deg : ℕ) (a b : PDyadic) : Option Bool :=
  if deg > 7 then none
  else (pointIvP a).bind fun aIv =>
    (pointIvP b).bind fun bIv =>
    (dyadicCmpP a b).bind fun cmpAb =>
      if cmpAb ≥ 0 then some false
      else (polyEvalIvP coeffs deg aIv).bind fun fa =>
        (polyEvalIvP coeffs deg bIv).bind fun fb =>
        (dyadicCmpP fa.lo ⟨0, 0⟩).bind fun faLo =>
        (dyadicCmpP fa.hi ⟨0, 0⟩).bind fun faHi =>
        (dyadicCmpP fb.lo ⟨0, 0⟩).bind fun fbLo =>
        (dyadicCmpP fb.hi ⟨0, 0⟩).bind fun fbHi =>
          some ((decide (faHi < 0) && decide (fbLo > 0)) ||
                (decide (faLo > 0) && decide (fbHi < 0)))

private def checkKrawczykRootP (coeffs : List PDyadic) (deg : ℕ)
    (xBox : PInterval) (yPt precondM : PDyadic) : Option Bool :=
  if deg > 7 then none
  else (ivIsValidP xBox).bind fun bValid =>
    if !bValid then some false
    else (pointIvP yPt).bind fun yIv =>
      (pointIvP precondM).bind fun mIv =>
        if precondM.m = 0 then none
        else (ivContainsP xBox yIv).bind fun hyIn =>
          if !hyIn then some false
          else (polyDerivEvalIvP coeffs deg xBox).bind fun dfX =>
            (ivContainsZeroP dfX).bind fun dfHas0 =>
              if dfHas0 then some false
              else (polyEvalIvP coeffs deg yIv).bind fun fY =>
                (ivDivP fY mIv).bind fun fyOverM =>
                (ivSubP yIv fyOverM).bind fun newtonPt =>
                (ivDivP dfX mIv).bind fun dfOverM =>
                (pointIvP ⟨1, 0⟩).bind fun oneIv =>
                (ivSubP oneIv dfOverM).bind fun slope =>
                (ivSubP xBox yIv).bind fun xMinusY =>
                (ivMulP slope xMinusY).bind fun corr =>
                (ivAddP newtonPt corr).bind fun krawczyk =>
                ivContainsP xBox krawczyk

/-! ### 9B. Eval-Bridge Combinators & Proofs -/

private theorem try_branch_eval_spec {α α' β β' : Type _}
    {m : Result (Option α)} {f : α → α'} {p : Option α'}
    {k : core.ops.control_flow.ControlFlow (Option Never) α → Result (Option β)}
    {g : β → β'} {q : α' → Option β'}
    (hm : m ⦃ o => o.map f = p ⦄)
    (hcont : ∀ x, p = some (f x) →
      k (core.ops.control_flow.ControlFlow.Continue x) ⦃ r => r.map g = q (f x) ⦄)
    (hbreak : k (core.ops.control_flow.ControlFlow.Break none) ⦃ r => r.map g = none ⦄ := by
      simp [core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual]) :
    (Std.bind m fun o =>
      Std.bind (core.option.Option.Insts.CoreOpsTry_traitTry.branch o) k)
    ⦃ r => r.map g = p.bind q ⦄ := by
  refine WP.spec_bind hm ?_
  intro o ho
  cases o with
  | none =>
    simp only [Option.map_none] at ho
    rw [← ho]
    simp only [core.option.Option.Insts.CoreOpsTry_traitTry.branch, bind_ok, Option.bind_none]
    exact hbreak
  | some x =>
    simp only [Option.map_some] at ho
    rw [← ho]
    simp only [core.option.Option.Insts.CoreOpsTry_traitTry.branch, bind_ok, Option.bind_some]
    exact hcont x ho.symm

private theorem try_branch_opt_eval_spec {α α' β β' : Type _}
    {o : Option α} {f : α → α'} {p : Option α'}
    {k : core.ops.control_flow.ControlFlow (Option Never) α → Result (Option β)}
    {g : β → β'} {q : α' → Option β'}
    (ho : o.map f = p)
    (hcont : ∀ x, p = some (f x) →
      k (core.ops.control_flow.ControlFlow.Continue x) ⦃ r => r.map g = q (f x) ⦄)
    (hbreak : k (core.ops.control_flow.ControlFlow.Break none) ⦃ r => r.map g = none ⦄ := by
      simp [core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual]) :
    (Std.bind (core.option.Option.Insts.CoreOpsTry_traitTry.branch o) k)
    ⦃ r => r.map g = p.bind q ⦄ := by
  cases o with
  | none =>
    simp only [Option.map_none] at ho
    rw [← ho]
    simp only [core.option.Option.Insts.CoreOpsTry_traitTry.branch, bind_ok, Option.bind_none]
    exact hbreak
  | some x =>
    simp only [Option.map_some] at ho
    rw [← ho]
    simp only [core.option.Option.Insts.CoreOpsTry_traitTry.branch, bind_ok, Option.bind_some]
    exact hcont x ho.symm

private theorem try_branch_lift_eval_spec {α α' β β' : Type _}
    {o : Option α} {f : α → α'} {p : Option α'}
    {k : core.ops.control_flow.ControlFlow (Option Never) α → Result (Option β)}
    {g : β → β'} {q : α' → Option β'}
    (ho : o.map f = p)
    (hcont : ∀ x, p = some (f x) →
      k (core.ops.control_flow.ControlFlow.Continue x) ⦃ r => r.map g = q (f x) ⦄)
    (hbreak : k (core.ops.control_flow.ControlFlow.Break none) ⦃ r => r.map g = none ⦄ := by
      simp [core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual]) :
    (Std.bind (lift o) fun o' =>
      Std.bind (core.option.Option.Insts.CoreOpsTry_traitTry.branch o') k)
    ⦃ r => r.map g = p.bind q ⦄ := by
  rw [lift, bind_ok]
  exact try_branch_opt_eval_spec ho hcont hbreak

private theorem loop_eval_by_fuel {α β β' : Type _}
    (body : α → Result (ControlFlow α β))
    (measure : α → ℕ)
    (f : β → β')
    (pLoop : ℕ → α → β')
    (hbody : ∀ n x, measure x < n + 1 →
      body x ⦃ r =>
        match r with
        | .done y => f y = pLoop (n + 1) x
        | .cont x' => measure x' < measure x ∧ pLoop (n + 1) x = pLoop n x' ⦄) :
    ∀ n x, measure x < n → loop body x ⦃ y => f y = pLoop n x ⦄ := by
  intro n
  induction n with
  | zero => intro x hx; omega
  | succ n ih =>
    intro x hx
    unfold loop
    refine WP.spec_bind (hbody n x hx) ?_
    intro r hr
    cases r with
    | done y => simpa [WP.spec_ok] using hr
    | cont x' =>
      rw [hr.2]
      exact ih x' (by omega)

private theorem cAddI128_eq (a b : Std.I128) :
    (I128.checked_add a b).map IScalar.val = cAddI128 a.val b.val := by
  have h := I128.checked_add_bv_spec a b
  change match I128.checked_add a b with | some _ => _ | none => _ at h
  unfold cAddI128 i128Min i128Max
  have hmin : I128.min = -(2 ^ 127) := by simp [I128.min, I128.numBits]
  have hmax : I128.max = 2 ^ 127 - 1 := by simp [I128.max, I128.numBits]
  cases hc : I128.checked_add a b with
  | none =>
    rw [hc] at h
    have hcond : ¬ (-(2 ^ 127 : ℤ) ≤ a.val + b.val ∧ a.val + b.val ≤ 2 ^ 127 - 1) := by omega
    simp only [Option.map_none, Bool.and_eq_true, decide_eq_true_eq, ite_eq_right hcond]
  | some z =>
    rw [hc] at h
    have hcond : -(2 ^ 127 : ℤ) ≤ a.val + b.val ∧ a.val + b.val ≤ 2 ^ 127 - 1 := by omega
    simp only [Option.map_some, Bool.and_eq_true, decide_eq_true_eq, ite_eq_left hcond, h.2.2.1]

private theorem cSubI128_eq (a b : Std.I128) :
    (I128.checked_sub a b).map IScalar.val = cSubI128 a.val b.val := by
  have h := I128.checked_sub_bv_spec a b
  change match I128.checked_sub a b with | some _ => _ | none => _ at h
  unfold cSubI128 i128Min i128Max
  have hmin : I128.min = -(2 ^ 127) := by simp [I128.min, I128.numBits]
  have hmax : I128.max = 2 ^ 127 - 1 := by simp [I128.max, I128.numBits]
  cases hc : I128.checked_sub a b with
  | none =>
    rw [hc] at h
    have hcond : ¬ (-(2 ^ 127 : ℤ) ≤ a.val - b.val ∧ a.val - b.val ≤ 2 ^ 127 - 1) := by omega
    simp only [Option.map_none, Bool.and_eq_true, decide_eq_true_eq, ite_eq_right hcond]
  | some z =>
    rw [hc] at h
    have hcond : -(2 ^ 127 : ℤ) ≤ a.val - b.val ∧ a.val - b.val ≤ 2 ^ 127 - 1 := by omega
    simp only [Option.map_some, Bool.and_eq_true, decide_eq_true_eq, ite_eq_left hcond, h.2.2.1]

private theorem cMulI128_eq (a b : Std.I128) :
    (I128.checked_mul a b).map IScalar.val = cMulI128 a.val b.val := by
  have h := I128.checked_mul_bv_spec a b
  change match I128.checked_mul a b with | some _ => _ | none => _ at h
  unfold cMulI128 i128Min i128Max
  have hmin : I128.min = -(2 ^ 127) := by simp [I128.min, I128.numBits]
  have hmax : I128.max = 2 ^ 127 - 1 := by simp [I128.max, I128.numBits]
  cases hc : I128.checked_mul a b with
  | none =>
    rw [hc] at h
    have hcond : ¬ (-(2 ^ 127 : ℤ) ≤ a.val * b.val ∧ a.val * b.val ≤ 2 ^ 127 - 1) := by omega
    simp only [Option.map_none, Bool.and_eq_true, decide_eq_true_eq, ite_eq_right hcond]
  | some z =>
    rw [hc] at h
    have hcond : -(2 ^ 127 : ℤ) ≤ a.val * b.val ∧ a.val * b.val ≤ 2 ^ 127 - 1 := by omega
    simp only [Option.map_some, Bool.and_eq_true, decide_eq_true_eq, ite_eq_left hcond, h.2.2.1]

private theorem cDivI128_eq (a b : Std.I128) :
    (I128.checked_div a b).map IScalar.val = cDivI128 a.val b.val := by
  have h := I128.checked_div_bv_spec a b
  change match I128.checked_div a b with | some _ => _ | none => _ at h
  unfold cDivI128 i128Min
  have hmin : I128.min = -(2 ^ 127) := by simp [I128.min, I128.numBits]
  cases hc : I128.checked_div a b with
  | none =>
    rw [hc] at h
    have hcond : b.val = 0 ∨ (a.val = -(2 ^ 127) ∧ b.val = -1) := by omega
    simp only [Option.map_none, Bool.or_eq_true, Bool.and_eq_true, decide_eq_true_eq, ite_eq_left hcond]
  | some z =>
    rw [hc] at h
    have hcond : ¬ (b.val = 0 ∨ (a.val = -(2 ^ 127) ∧ b.val = -1)) := by
      rintro (h0 | ⟨ha, hb⟩)
      · exact h.1 h0
      · exact h.2.1 ⟨by omega, hb⟩
    simp only [Option.map_some, Bool.or_eq_true, Bool.and_eq_true, decide_eq_true_eq,
      ite_eq_right hcond, h.2.2.1]

private theorem cRemI128_eq (a b : Std.I128) :
    (I128.checked_rem a b).map IScalar.val = cRemI128 a.val b.val := by
  have h := I128.checked_rem_bv_spec a b
  change match I128.checked_rem a b with | some _ => _ | none => _ at h
  unfold cRemI128
  cases hc : I128.checked_rem a b with
  | none => rw [hc] at h; simp [h]
  | some z => rw [hc] at h; simp [h.1, h.2.1]

private theorem cAddI32_eq (a b : Std.I32) :
    (I32.checked_add a b).map IScalar.val = cAddI32 a.val b.val := by
  have h := I32.checked_add_bv_spec a b
  change match I32.checked_add a b with | some _ => _ | none => _ at h
  unfold cAddI32 i32Min i32Max
  have hmin : I32.min = -(2 ^ 31) := by simp [I32.min, I32.numBits]
  have hmax : I32.max = 2 ^ 31 - 1 := by simp [I32.max, I32.numBits]
  cases hc : I32.checked_add a b with
  | none =>
    rw [hc] at h
    have hcond : ¬ (-(2 ^ 31 : ℤ) ≤ a.val + b.val ∧ a.val + b.val ≤ 2 ^ 31 - 1) := by omega
    simp only [Option.map_none, Bool.and_eq_true, decide_eq_true_eq, ite_eq_right hcond]
  | some z =>
    rw [hc] at h
    have hcond : -(2 ^ 31 : ℤ) ≤ a.val + b.val ∧ a.val + b.val ≤ 2 ^ 31 - 1 := by omega
    simp only [Option.map_some, Bool.and_eq_true, decide_eq_true_eq, ite_eq_left hcond, h.2.2.1]

private theorem cSubI32_eq (a b : Std.I32) :
    (I32.checked_sub a b).map IScalar.val = cSubI32 a.val b.val := by
  have h := I32.checked_sub_bv_spec a b
  change match I32.checked_sub a b with | some _ => _ | none => _ at h
  unfold cSubI32 i32Min i32Max
  have hmin : I32.min = -(2 ^ 31) := by simp [I32.min, I32.numBits]
  have hmax : I32.max = 2 ^ 31 - 1 := by simp [I32.max, I32.numBits]
  cases hc : I32.checked_sub a b with
  | none =>
    rw [hc] at h
    have hcond : ¬ (-(2 ^ 31 : ℤ) ≤ a.val - b.val ∧ a.val - b.val ≤ 2 ^ 31 - 1) := by omega
    simp only [Option.map_none, Bool.and_eq_true, decide_eq_true_eq, ite_eq_right hcond]
  | some z =>
    rw [hc] at h
    have hcond : -(2 ^ 31 : ℤ) ≤ a.val - b.val ∧ a.val - b.val ≤ 2 ^ 31 - 1 := by omega
    simp only [Option.map_some, Bool.and_eq_true, decide_eq_true_eq, ite_eq_left hcond, h.2.2.1]

private theorem cSubI64_eq (a b : Std.I64) :
    (I64.checked_sub a b).map IScalar.val = cSubI64 a.val b.val := by
  have h := I64.checked_sub_bv_spec a b
  change match I64.checked_sub a b with | some _ => _ | none => _ at h
  unfold cSubI64 i64Min i64Max
  have hmin : I64.min = -(2 ^ 63) := by simp [I64.min, I64.numBits]
  have hmax : I64.max = 2 ^ 63 - 1 := by simp [I64.max, I64.numBits]
  cases hc : I64.checked_sub a b with
  | none =>
    rw [hc] at h
    have hcond : ¬ (-(2 ^ 63 : ℤ) ≤ a.val - b.val ∧ a.val - b.val ≤ 2 ^ 63 - 1) := by omega
    simp only [Option.map_none, Bool.and_eq_true, decide_eq_true_eq, ite_eq_right hcond]
  | some z =>
    rw [hc] at h
    have hcond : -(2 ^ 63 : ℤ) ≤ a.val - b.val ∧ a.val - b.val ≤ 2 ^ 63 - 1 := by omega
    simp only [Option.map_some, Bool.and_eq_true, decide_eq_true_eq, ite_eq_left hcond, h.2.2.1]

private theorem cAddU32_eq (a b : Std.U32) :
    (U32.checked_add a b).map UScalar.val = cAddU32 a.val b.val := by
  have h := U32.checked_add_bv_spec a b
  change match U32.checked_add a b with | some _ => _ | none => _ at h
  unfold cAddU32 u32Max
  have hmax : U32.max = 2 ^ 32 - 1 := by simp [U32.max, U32.numBits]
  cases hc : U32.checked_add a b with
  | none =>
    rw [hc] at h
    have hcond : ¬ (a.val + b.val ≤ 2 ^ 32 - 1) := by omega
    simp only [Option.map_none, decide_eq_true_eq, ite_eq_right hcond]
  | some z =>
    rw [hc] at h
    have hcond : a.val + b.val ≤ 2 ^ 32 - 1 := by omega
    simp only [Option.map_some, decide_eq_true_eq, ite_eq_left hcond, h.2.1]

private theorem cSubI32_some_eq {a b z : ℤ} (h : cSubI32 a b = some z) : z = a - b := by
  unfold cSubI32 at h; dsimp only at h
  split_ifs at h
  exact (Option.some.inj h).symm

private theorem valid_exp_eval_spec (e : Std.I32) :
    valid_exp e ⦃ b => b = validExpP e.val ⦄ := by
  refine WP.spec_mono (valid_exp_spec e) ?_
  intro b hb
  unfold validExpP
  cases b with
  | true =>
    rcases hb.mp rfl with ⟨h1, h2⟩
    simp [h1, h2]
  | false =>
    by_cases h1 : (-60 : ℤ) ≤ e.val
    · by_cases h2 : e.val ≤ 60
      · have := hb.mpr ⟨h1, h2⟩; cases this
      · simp [h1, h2]
    · simp [h1]

private theorem cmp_i128_eval_spec (a b : Std.I128) :
    cmp_i128 a b ⦃ c => c.val = cmpI128P a.val b.val ⦄ := by
  unfold cmp_i128 cmpI128P
  by_cases h1 : a < b
  · have h1' : a.val < b.val := by simpa using h1
    simp only [h1, h1', ↓reduceIte, WP.spec_ok]; decide
  · have h1' : ¬ (a.val < b.val) := by simpa using h1
    simp only [h1, h1', ↓reduceIte]
    by_cases h2 : a > b
    · have h2' : a.val > b.val := by simpa using h2
      simp only [h2, h2', ↓reduceIte, WP.spec_ok]; decide
    · have h2' : ¬ (a.val > b.val) := by simpa using h2
      simp only [h2, h2', ↓reduceIte, WP.spec_ok]; decide

private theorem pow2_i128_eval_spec (shift : Std.U32) :
    pow2_i128 shift ⦃ o => o.map IScalar.val = pow2I128P shift.val ⦄ := by
  unfold pow2_i128 pow2I128P
  by_cases h : shift > 126#u32
  · have h' : shift.val > 126 := by simpa using h
    simp [h, h']
  · have h' : ¬ (shift.val > 126) := by simpa using h
    simp only [h, h', ↓reduceIte, lift, bind_ok, WP.spec_ok, Option.map_some]
    exact congrArg some (wrapping_shl_one_i128_val shift (by omega))

private theorem div_pos_outward_eval_spec (num denom : Std.I128) (round_up : Bool) :
    div_pos_outward num denom round_up ⦃ o =>
      o.map IScalar.val = divPosOutwardP num.val denom.val round_up ⦄ := by
  unfold div_pos_outward divPosOutwardP
  by_cases hd : denom ≤ 0#i128
  · have hd' : denom.val ≤ 0 := by simpa using hd
    simp [hd, hd']
  · have hd' : ¬ (denom.val ≤ 0) := by simpa using hd
    rw [ite_eq_right hd, ite_eq_right hd']
    refine try_branch_lift_eval_spec (cDivI128_eq num denom) ?_
    intro q _; dsimp only []
    refine try_branch_lift_eval_spec (cRemI128_eq num denom) ?_
    intro r _; dsimp only []
    cases round_up with
    | true =>
      rw [ite_eq_left rfl, ite_eq_left rfl]
      by_cases hr : r > 0#i128
      · have hr' : r.val > 0 := by simpa using hr
        rw [ite_eq_left hr, ite_eq_left hr', WP.spec_ok]
        have h1 : (1#i128 : Std.I128).val = 1 := by decide
        simpa [h1] using cAddI128_eq q 1#i128
      · have hr' : ¬ (r.val > 0) := by simpa using hr
        simp [hr, hr']
    | false =>
      rw [ite_eq_right Bool.false_ne_true, ite_eq_right Bool.false_ne_true]
      by_cases hr : r < 0#i128
      · have hr' : r.val < 0 := by simpa using hr
        rw [ite_eq_left hr, ite_eq_left hr', WP.spec_ok]
        have h1 : (1#i128 : Std.I128).val = 1 := by decide
        simpa [h1] using cSubI128_eq q 1#i128
      · have hr' : ¬ (r.val < 0) := by simpa using hr
        simp [hr, hr']

private theorem div_pow2_outward_tail_eval_spec (val : Std.I128) (shift : Std.U32)
    (round_up : Bool) :
    (if shift >= 127#u32
     then
       if val > 0#i128
       then if round_up then ok (some 1#i128) else ok (some 0#i128)
       else if round_up then ok (some 0#i128) else ok (some (-1)#i128)
     else do
       let o ← pow2_i128 shift
       let cf ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o
       match cf with
       | core.ops.control_flow.ControlFlow.Continue val1 =>
         div_pos_outward val val1 round_up
       | core.ops.control_flow.ControlFlow.Break residual =>
         core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
           Std.I128 residual)
    ⦃ o => o.map IScalar.val = divPow2OutwardTailP val.val shift.val round_up ⦄ := by
  unfold divPow2OutwardTailP
  by_cases hge : shift >= 127#u32
  · have hge' : shift.val ≥ 127 := by simpa [ge_iff_le] using hge
    rw [ite_eq_left hge, ite_eq_left hge']
    by_cases hv : val > 0#i128
    · have hv' : val.val > 0 := by simpa using hv
      rw [ite_eq_left hv, ite_eq_left hv']
      cases round_up <;> (simp only [↓reduceIte, Bool.false_eq_true, WP.spec_ok, Option.map_some]; decide)
    · have hv' : ¬ (val.val > 0) := by simpa using hv
      rw [ite_eq_right hv, ite_eq_right hv']
      cases round_up <;> (simp only [↓reduceIte, Bool.false_eq_true, WP.spec_ok, Option.map_some]; decide)
  · have hge' : ¬ (shift.val ≥ 127) := by simpa [ge_iff_le] using hge
    rw [ite_eq_right hge, ite_eq_right hge']
    refine try_branch_eval_spec (pow2_i128_eval_spec shift) ?_
    intro d _; dsimp only []
    exact div_pos_outward_eval_spec val d round_up

private theorem div_pow2_outward_eval_spec (val : Std.I128) (shift : Std.U32) (round_up : Bool) :
    div_pow2_outward val shift round_up ⦃ o =>
      o.map IScalar.val = divPow2OutwardP val.val shift.val round_up ⦄ := by
  unfold div_pow2_outward divPow2OutwardP
  by_cases hsh0 : shift = 0#u32
  · simp [hsh0]
  · have hsh0' : shift.val ≠ 0 := by
      intro h; apply hsh0
      have hz : (0#u32 : Std.U32).val = 0 := by decide
      exact UScalar.eq_of_val_eq (h.trans hz.symm)
    rw [ite_eq_right hsh0, ite_eq_right hsh0']
    by_cases hv0 : val = 0#i128
    · have hv0' : val.val = 0 := by simp [hv0]
      rw [ite_eq_left hv0, ite_eq_left hv0']; simp only [WP.spec_ok, Option.map_some]; decide
    · have hv0' : val.val ≠ 0 := by
        intro h; apply hv0
        have hz : (0#i128 : Std.I128).val = 0 := by decide
        exact IScalar.eq_of_val_eq (h.trans hz.symm)
      rw [ite_eq_right hv0, ite_eq_right hv0']
      by_cases hsh127 : shift = 127#u32
      · have hsh127' : shift.val = 127 := by simp [hsh127]
        rw [ite_eq_left hsh127, ite_eq_left hsh127']
        by_cases hmin : val = core.num.I128.MIN
        · have hmin' : val.val = i128Min := by unfold i128Min; rw [hmin]; decide
          rw [ite_eq_left hmin, ite_eq_left hmin']; simp only [WP.spec_ok, Option.map_some]; decide
        · have hmin' : val.val ≠ i128Min := by
            intro h; apply hmin
            have hm : (core.num.I128.MIN : Std.I128).val = i128Min := by unfold i128Min; decide
            exact IScalar.eq_of_val_eq (h.trans hm.symm)
          rw [ite_eq_right hmin, ite_eq_right hmin']
          exact div_pow2_outward_tail_eval_spec val shift round_up
      · have hsh127' : shift.val ≠ 127 := by
          intro h; apply hsh127
          have h127 : (127#u32 : Std.U32).val = 127 := by decide
          exact UScalar.eq_of_val_eq (h.trans h127.symm)
        rw [ite_eq_right hsh127, ite_eq_right hsh127']
        exact div_pow2_outward_tail_eval_spec val shift round_up

private theorem shrink_to_i64_loop_eval_spec
    (round_up : Bool) (v0 : Std.I128) (e0 : Std.I32) (steps0 : Std.U32) (ok0 : Bool)
    (n : ℕ) (hn : (if ok0 then (66 - steps0.val) + 1 else 0) < n) :
    shrink_to_i64_loop round_up (IScalar.cast .I128 core.num.I64.MIN)
      (IScalar.cast .I128 core.num.I64.MAX) v0 e0 steps0 ok0
      ⦃ res => (res.1.val, res.2.1.val, res.2.2) =
        shrinkLoopP round_up n v0.val e0.val steps0.val ok0 ⦄ := by
  unfold shrink_to_i64_loop
  let minI : Std.I128 := IScalar.cast .I128 core.num.I64.MIN
  let maxI : Std.I128 := IScalar.cast .I128 core.num.I64.MAX
  have hminV : minI.val = i64Min := by unfold minI i64Min; decide
  have hmaxV : maxI.val = i64Max := by unfold maxI i64Max; decide
  have h2V : (2#i128 : Std.I128).val = 2 := by decide
  have h1I32 : (1#i32 : Std.I32).val = 1 := by decide
  have h1U32 : (1#u32 : Std.U32).val = 1 := by decide
  have h60V : MAX_EXP.val = 60 := by unfold MAX_EXP; decide
  let measure : Std.I128 × Std.I32 × Std.U32 × Bool → ℕ :=
    fun s => if s.2.2.2 then (66 - s.2.2.1.val) + 1 else 0
  let pLoop : ℕ → Std.I128 × Std.I32 × Std.U32 × Bool → ℤ × ℤ × Bool :=
    fun k s => shrinkLoopP round_up k s.1.val s.2.1.val s.2.2.1.val s.2.2.2
  refine loop_eval_by_fuel _ measure
    (fun r : Std.I128 × Std.I32 × Bool => (r.1.val, r.2.1.val, r.2.2)) pLoop ?_ n
    (v0, e0, steps0, ok0) hn
  rintro k ⟨v, e, steps, ok1⟩ _
  dsimp only [pLoop, measure]
  unfold shrink_to_i64_loop.body
  cases ok1 with
  | false =>
    simp [shrinkLoopP]
  | true =>
    simp only [↓reduceIte]
    let innerP : ℤ × ℤ × Bool :=
      if e.val ≥ 60 then (v.val, e.val, false)
      else match divPosOutwardP v.val 2 round_up with
      | none => (v.val, e.val, false)
      | some nv =>
        match cAddI32 e.val 1 with
        | none => (nv, e.val, false)
        | some ne => (nv, ne, true)
    have hstep_tail : ∀ (v1 : Std.I128) (e1 : Std.I32) (ok2 : Bool),
        (v.val < i64Min ∨ v.val > i64Max) → steps.val < 66 →
        (v1.val, e1.val, ok2) = innerP →
        (match U32.checked_add steps 1#u32 with
         | none => (if false then (66 - steps.val) + 1 else 0) < (66 - steps.val) + 1 ∧
             shrinkLoopP round_up (k + 1) v.val e.val steps.val true =
               shrinkLoopP round_up k v1.val e1.val steps.val false
         | some ns => (if ok2 then (66 - ns.val) + 1 else 0) < (66 - steps.val) + 1 ∧
             shrinkLoopP round_up (k + 1) v.val e.val steps.val true =
               shrinkLoopP round_up k v1.val e1.val ns.val ok2) := by
      intro v1 e1 ok2 hrange hst hr1
      have hcond : (true && (decide (v.val < i64Min) || decide (v.val > i64Max)) &&
          decide (steps.val < 66)) = true := by
        rcases hrange with h | h <;> simp [h, hst]
      have hs := cAddU32_eq steps 1#u32
      rw [h1U32] at hs
      have hunfold : shrinkLoopP round_up (k + 1) v.val e.val steps.val true =
          match cAddU32 steps.val 1 with
          | none => shrinkLoopP round_up k innerP.1 innerP.2.1 steps.val false
          | some ns => shrinkLoopP round_up k innerP.1 innerP.2.1 ns innerP.2.2 := by
        simp only [shrinkLoopP, hcond, ↓reduceIte, innerP]
      cases hc : U32.checked_add steps 1#u32 with
      | none =>
        rw [hc] at hs; simp only [Option.map_none] at hs
        simp only [Bool.false_eq_true, ↓reduceIte]
        refine ⟨by omega, ?_⟩
        rw [hunfold, ← hs]; dsimp only []
        have hv1 : innerP.1 = v1.val := by rw [← hr1]
        have he1 : innerP.2.1 = e1.val := by rw [← hr1]
        rw [hv1, he1]
      | some ns =>
        rw [hc] at hs; simp only [Option.map_some] at hs
        have hns_eq : ns.val = steps.val + 1 := by
          unfold cAddU32 u32Max at hs; dsimp only at hs
          split_ifs at hs
          exact Option.some.inj hs
        refine ⟨by cases ok2 with | false => simp | true => simp; omega, ?_⟩
        rw [hunfold, ← hs]; dsimp only []
        have hv1 : innerP.1 = v1.val := by rw [← hr1]
        have he1 : innerP.2.1 = e1.val := by rw [← hr1]
        have hok : innerP.2.2 = ok2 := by rw [← hr1]
        rw [hv1, he1, hok]
    by_cases hlt : v < minI
    · have hlt' : v.val < i64Min := by
        have : v.val < minI.val := by simpa using hlt
        omega
      rw [ite_eq_left hlt]
      by_cases hst : steps < 66#u32
      · have hst' : steps.val < 66 := by simpa using hst
        rw [ite_eq_left hst]
        refine WP.spec_bind (Pₘ := fun r => (r.1.val, r.2.1.val, r.2.2) = innerP) ?_ ?_
        · dsimp only [innerP]
          by_cases he : e >= MAX_EXP
          · have he' : e.val ≥ 60 := by
              have : MAX_EXP.val ≤ e.val := by simpa [ge_iff_le] using he
              omega
            simp [he, he']
          · have he' : ¬ (e.val ≥ 60) := by
              have : ¬ (MAX_EXP.val ≤ e.val) := by simpa [ge_iff_le] using he
              omega
            rw [ite_eq_right he, ite_eq_right he']
            refine WP.spec_bind (div_pos_outward_eval_spec v 2#i128 round_up) ?_
            intro o ho; rw [h2V] at ho
            cases o with
            | none => simp only [Option.map_none] at ho; rw [← ho]; simp
            | some nv =>
              simp only [Option.map_some] at ho; rw [← ho]; simp only [lift, bind_ok]
              have ha := cAddI32_eq e 1#i32; rw [h1I32] at ha
              cases hc : I32.checked_add e 1#i32 with
              | none => rw [hc] at ha; simp only [Option.map_none] at ha; rw [← ha]; simp [uncurry]
              | some ne => rw [hc] at ha; simp only [Option.map_some] at ha; rw [← ha]; simp [uncurry]
        · rintro ⟨v1, e1, ok2⟩ hr1
          simp only [uncurry, lift, bind_ok]
          have ht := hstep_tail v1 e1 ok2 (Or.inl hlt') hst' hr1
          cases hc : U32.checked_add steps 1#u32 with
          | none => rw [hc] at ht; simpa only [WP.spec_ok] using ht
          | some ns => rw [hc] at ht; simpa only [WP.spec_ok] using ht
      · have hst' : ¬ (steps.val < 66) := by simpa using hst
        rw [ite_eq_right hst]; simp [shrinkLoopP, hst']
    · have hlt' : ¬ (v.val < i64Min) := by
        have : ¬ (v.val < minI.val) := by simpa using hlt
        omega
      rw [ite_eq_right hlt]
      by_cases hgt : v > maxI
      · have hgt' : v.val > i64Max := by
          have : maxI.val < v.val := by simpa [gt_iff_lt] using hgt
          omega
        rw [ite_eq_left hgt]
        by_cases hst : steps < 66#u32
        · have hst' : steps.val < 66 := by simpa using hst
          rw [ite_eq_left hst]
          refine WP.spec_bind (Pₘ := fun r => (r.1.val, r.2.1.val, r.2.2) = innerP) ?_ ?_
          · dsimp only [innerP]
            by_cases he : e >= MAX_EXP
            · have he' : e.val ≥ 60 := by
                have : MAX_EXP.val ≤ e.val := by simpa [ge_iff_le] using he
                omega
              simp [he, he']
            · have he' : ¬ (e.val ≥ 60) := by
                have : ¬ (MAX_EXP.val ≤ e.val) := by simpa [ge_iff_le] using he
                omega
              rw [ite_eq_right he, ite_eq_right he']
              refine WP.spec_bind (div_pos_outward_eval_spec v 2#i128 round_up) ?_
              intro o ho; rw [h2V] at ho
              cases o with
              | none => simp only [Option.map_none] at ho; rw [← ho]; simp
              | some nv =>
                simp only [Option.map_some] at ho; rw [← ho]; simp only [lift, bind_ok]
                have ha := cAddI32_eq e 1#i32; rw [h1I32] at ha
                cases hc : I32.checked_add e 1#i32 with
                | none => rw [hc] at ha; simp only [Option.map_none] at ha; rw [← ha]; simp [uncurry]
                | some ne => rw [hc] at ha; simp only [Option.map_some] at ha; rw [← ha]; simp [uncurry]
          · rintro ⟨v1, e1, ok2⟩ hr1
            simp only [uncurry, lift, bind_ok]
            have ht := hstep_tail v1 e1 ok2 (Or.inr hgt') hst' hr1
            cases hc : U32.checked_add steps 1#u32 with
            | none => rw [hc] at ht; simpa only [WP.spec_ok] using ht
            | some ns => rw [hc] at ht; simpa only [WP.spec_ok] using ht
        · have hst' : ¬ (steps.val < 66) := by simpa using hst
          rw [ite_eq_right hst]; simp [shrinkLoopP, hst']
      · have hgt' : ¬ (v.val > i64Max) := by
          have : ¬ (maxI.val < v.val) := by simpa [gt_iff_lt] using hgt
          omega
        rw [ite_eq_right hgt]; simp [shrinkLoopP, hlt', hgt']

private theorem shrink_to_i64_eval_spec (val : Std.I128) (exp : Std.I32) (round_up : Bool) :
    shrink_to_i64 val exp round_up ⦃ o =>
      o.map dyadicToP = shrinkToI64P val.val exp.val round_up ⦄ := by
  unfold shrink_to_i64 shrinkToI64P
  rw [lift, bind_ok, lift, bind_ok]
  have hminV : (IScalar.cast .I128 core.num.I64.MIN).val = i64Min := by unfold i64Min; decide
  have hmaxV : (IScalar.cast .I128 core.num.I64.MAX).val = i64Max := by unfold i64Max; decide
  have h0U32 : (0#u32 : Std.U32).val = 0 := by decide
  refine WP.spec_bind (shrink_to_i64_loop_eval_spec round_up val exp 0#u32 true 68 (by simp [h0U32])) ?_
  rintro ⟨v, e, ok1⟩ hloop
  simp only [uncurry]
  rw [h0U32] at hloop
  rw [← hloop]
  dsimp only []
  cases ok1 with
  | false => simp
  | true =>
    simp only [↓reduceIte, Bool.not_true, Bool.false_or]
    by_cases hlt : v < IScalar.cast .I128 core.num.I64.MIN
    · have hlt' : v.val < i64Min := by
        have : v.val < (IScalar.cast .I128 core.num.I64.MIN).val := by simpa using hlt
        omega
      simp [hlt, hlt']
    · have hlt' : ¬ (v.val < i64Min) := by
        have : ¬ (v.val < (IScalar.cast .I128 core.num.I64.MIN).val) := by simpa using hlt
        omega
      simp only [hlt, hlt', ↓reduceIte, decide_false, Bool.false_or]
      by_cases hgt : v > IScalar.cast .I128 core.num.I64.MAX
      · have hgt' : v.val > i64Max := by
          have : (IScalar.cast .I128 core.num.I64.MAX).val < v.val := by simpa [gt_iff_lt] using hgt
          omega
        simp [hgt, hgt']
      · have hgt' : ¬ (v.val > i64Max) := by
          have : ¬ ((IScalar.cast .I128 core.num.I64.MAX).val < v.val) := by simpa [gt_iff_lt] using hgt
          omega
        simp only [hgt, hgt', ↓reduceIte, decide_false, Bool.false_or]
        refine WP.spec_bind (valid_exp_eval_spec e) ?_
        intro b hb
        rw [hb]
        cases hve : validExpP e.val with
        | false => simp
        | true =>
          simp only [↓reduceIte, Bool.not_true]
          by_cases hv0 : v = 0#i128
          · have hv0' : v.val = 0 := by simp [hv0]
            rw [ite_eq_left hv0, ite_eq_left hv0']
            simp only [WP.spec_ok, Option.map_some]; unfold dyadicToP; decide
          · have hv0' : v.val ≠ 0 := by
              intro h; apply hv0
              have hz : (0#i128 : Std.I128).val = 0 := by decide
              exact IScalar.eq_of_val_eq (h.trans hz.symm)
            rw [ite_eq_right hv0, ite_eq_right hv0', lift, bind_ok]
            simp only [WP.spec_ok, Option.map_some]
            have hmin_le : (-2 ^ (64 - 1) : ℤ) ≤ v.val := by unfold i64Min at hlt'; omega
            have hmax_lt : v.val < (2 ^ (64 - 1) : ℤ) := by unfold i64Max at hgt'; omega
            have hcast : (IScalar.cast .I64 v).val = v.val :=
              IScalar.val_mod_pow_inBounds .I64 v hmin_le hmax_lt
            unfold dyadicToP; simp [hcast]

private theorem pack_i128_eval_spec (val : Std.I128) (exp : Std.I32) (round_up : Bool) :
    pack_i128 val exp round_up ⦃ o =>
      o.map dyadicToP = packI128P val.val exp.val round_up ⦄ := by
  unfold pack_i128 packI128P
  have hminE : MIN_EXP.val = -60 := by unfold MIN_EXP; decide
  have hmaxE : MAX_EXP.val = 60 := by unfold MAX_EXP; decide
  by_cases hv0 : val = 0#i128
  · have hv0' : val.val = 0 := by simp [hv0]
    rw [ite_eq_left hv0, ite_eq_left hv0']
    simp only [WP.spec_ok, Option.map_some]; unfold dyadicToP; decide
  · have hv0' : val.val ≠ 0 := by
      intro h; apply hv0
      have hz : (0#i128 : Std.I128).val = 0 := by decide
      exact IScalar.eq_of_val_eq (h.trans hz.symm)
    rw [ite_eq_right hv0, ite_eq_right hv0']
    by_cases hlt : exp < MIN_EXP
    · have hlt' : exp.val < -60 := by
        have : exp.val < MIN_EXP.val := by simpa using hlt
        omega
      rw [ite_eq_left hlt, ite_eq_left hlt']
      have hsub := cSubI32_eq MIN_EXP exp
      rw [hminE] at hsub
      refine try_branch_lift_eval_spec hsub ?_
      intro drop hdrop; dsimp only []
      have hdrop_eq : drop.val = -60 - exp.val := cSubI32_some_eq hdrop
      by_cases h127 : drop > 127#i32
      · have h127' : drop.val > 127 := by simpa using h127
        rw [ite_eq_left h127, ite_eq_left h127']
        by_cases hvp : val > 0#i128
        · have hvp' : val.val > 0 := by simpa using hvp
          rw [ite_eq_left hvp, ite_eq_left hvp']
          cases round_up with
          | true =>
            simp only [↓reduceIte, bind_ok]
            have h1 : (1#i128 : Std.I128).val = 1 := by decide
            simpa [h1, hminE] using shrink_to_i64_eval_spec 1#i128 MIN_EXP true
          | false =>
            simp only [Bool.false_eq_true, ↓reduceIte, bind_ok]
            have h0 : (0#i128 : Std.I128).val = 0 := by decide
            simpa [h0, hminE] using shrink_to_i64_eval_spec 0#i128 MIN_EXP false
        · have hvp' : ¬ (val.val > 0) := by simpa using hvp
          rw [ite_eq_right hvp, ite_eq_right hvp']
          cases round_up with
          | true =>
            simp only [↓reduceIte, bind_ok]
            have h0 : (0#i128 : Std.I128).val = 0 := by decide
            simpa [h0, hminE] using shrink_to_i64_eval_spec 0#i128 MIN_EXP true
          | false =>
            simp only [Bool.false_eq_true, ↓reduceIte, bind_ok]
            have hm1 : ((-1)#i128 : Std.I128).val = -1 := by decide
            simpa [hm1, hminE] using shrink_to_i64_eval_spec (-1)#i128 MIN_EXP false
      · have h127' : ¬ (drop.val > 127) := by simpa using h127
        rw [ite_eq_right h127, ite_eq_right h127', lift, bind_ok]
        have hcast : (IScalar.hcast .U32 drop).val = drop.val.toNat :=
          i32_hcast_u32_val drop (by omega)
        have hdiv := div_pow2_outward_eval_spec val (IScalar.hcast .U32 drop) round_up
        rw [hcast] at hdiv
        refine try_branch_eval_spec hdiv ?_
        intro v _; dsimp only []
        simpa [hminE] using shrink_to_i64_eval_spec v MIN_EXP round_up
    · have hlt' : ¬ (exp.val < -60) := by
        have : ¬ (exp.val < MIN_EXP.val) := by simpa using hlt
        omega
      rw [ite_eq_right hlt, ite_eq_right hlt']
      by_cases hgt : exp > MAX_EXP
      · have hgt' : exp.val > 60 := by
          have : MAX_EXP.val < exp.val := by simpa [gt_iff_lt] using hgt
          omega
        rw [ite_eq_left hgt, ite_eq_left hgt']
        have hsub := cSubI32_eq exp MAX_EXP
        rw [hmaxE] at hsub
        refine try_branch_lift_eval_spec hsub ?_
        intro lft hlft; dsimp only []
        have hlft_eq : lft.val = exp.val - 60 := cSubI32_some_eq hlft
        by_cases h63 : lft > 63#i32
        · have h63' : lft.val > 63 := by simpa using h63
          simp [h63, h63']
        · have h63' : ¬ (lft.val > 63) := by simpa using h63
          rw [ite_eq_right h63, ite_eq_right h63', lift, bind_ok]
          have hcast : (IScalar.hcast .U32 lft).val = lft.val.toNat :=
            i32_hcast_u32_val lft (by omega)
          have hp2 := pow2_i128_eval_spec (IScalar.hcast .U32 lft)
          rw [hcast] at hp2
          refine try_branch_eval_spec hp2 ?_
          intro factor _; dsimp only []
          refine try_branch_lift_eval_spec (cMulI128_eq val factor) ?_
          intro v _; dsimp only []
          simpa [hmaxE] using shrink_to_i64_eval_spec v MAX_EXP round_up
      · have hgt' : ¬ (exp.val > 60) := by
          have : ¬ (MAX_EXP.val < exp.val) := by simpa [gt_iff_lt] using hgt
          omega
        rw [ite_eq_right hgt, ite_eq_right hgt']
        exact shrink_to_i64_eval_spec val exp round_up

private theorem dyadic_cmp_tail_eval_spec (a b : aeneas_cert.Dyadic) :
    (if a.e >= b.e
     then do
       let o ← lift (I32.checked_sub a.e b.e)
       let cf ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o
       match cf with
       | core.ops.control_flow.ControlFlow.Continue val =>
         if val >= 64#i32
         then if a.m > 0#i64 then ok (some 1#i8) else ok (some (-1)#i8)
         else do
           let i ← lift (IScalar.hcast .U32 val)
           let o1 ← pow2_i128 i
           let cf1 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o1
           match cf1 with
           | core.ops.control_flow.ControlFlow.Continue val1 =>
             let i1 ← lift (IScalar.cast .I128 a.m)
             let o2 ← lift (I128.checked_mul i1 val1)
             let cf2 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o2
             match cf2 with
             | core.ops.control_flow.ControlFlow.Continue val2 =>
               let i2 ← lift (IScalar.cast .I128 b.m)
               let i3 ← cmp_i128 val2 i2
               ok (some i3)
             | core.ops.control_flow.ControlFlow.Break residual =>
               core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
                 Std.I8 residual
           | core.ops.control_flow.ControlFlow.Break residual =>
             core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
               Std.I8 residual
       | core.ops.control_flow.ControlFlow.Break residual =>
         core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
           Std.I8 residual
     else do
       let o ← lift (I32.checked_sub b.e a.e)
       let cf ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o
       match cf with
       | core.ops.control_flow.ControlFlow.Continue val =>
         if val >= 64#i32
         then if b.m > 0#i64 then ok (some (-1)#i8) else ok (some 1#i8)
         else do
           let i ← lift (IScalar.hcast .U32 val)
           let o1 ← pow2_i128 i
           let cf1 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o1
           match cf1 with
           | core.ops.control_flow.ControlFlow.Continue val1 =>
             let i1 ← lift (IScalar.cast .I128 b.m)
             let o2 ← lift (I128.checked_mul i1 val1)
             let cf2 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o2
             match cf2 with
             | core.ops.control_flow.ControlFlow.Continue val2 =>
               let i2 ← lift (IScalar.cast .I128 a.m)
               let i3 ← cmp_i128 i2 val2
               ok (some i3)
             | core.ops.control_flow.ControlFlow.Break residual =>
               core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
                 Std.I8 residual
           | core.ops.control_flow.ControlFlow.Break residual =>
             core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
               Std.I8 residual
       | core.ops.control_flow.ControlFlow.Break residual =>
         core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
           Std.I8 residual)
    ⦃ o => o.map IScalar.val = dyadicCmpTailP (dyadicToP a) (dyadicToP b) ⦄ := by
  unfold dyadicCmpTailP dyadicToP
  dsimp only []
  by_cases hge : a.e >= b.e
  · have hge' : a.e.val ≥ b.e.val := by simpa [ge_iff_le] using hge
    rw [ite_eq_left hge, ite_eq_left hge']
    refine try_branch_lift_eval_spec (cSubI32_eq a.e b.e) ?_
    intro diff hdiff; dsimp only []
    have hdiff_eq : diff.val = a.e.val - b.e.val := cSubI32_some_eq hdiff
    by_cases h64 : diff >= 64#i32
    · have h64' : diff.val ≥ 64 := by simpa [ge_iff_le] using h64
      rw [ite_eq_left h64, ite_eq_left h64']
      by_cases ha : a.m > 0#i64
      · have ha' : a.m.val > 0 := by simpa using ha
        rw [ite_eq_left ha, ite_eq_left ha']; simp only [WP.spec_ok, Option.map_some]; decide
      · have ha' : ¬ (a.m.val > 0) := by simpa using ha
        rw [ite_eq_right ha, ite_eq_right ha']; simp only [WP.spec_ok, Option.map_some]; decide
    · have h64' : ¬ (diff.val ≥ 64) := by simpa [ge_iff_le] using h64
      rw [ite_eq_right h64, ite_eq_right h64', lift, bind_ok]
      have hcast := i32_hcast_u32_val diff (by omega)
      have hp2 := pow2_i128_eval_spec (IScalar.hcast .U32 diff)
      rw [hcast] at hp2
      refine try_branch_eval_spec hp2 ?_
      intro p2 _; dsimp only []
      rw [lift, bind_ok]
      have hmul := cMulI128_eq (IScalar.cast .I128 a.m) p2
      rw [i64_cast_i128_val] at hmul
      refine try_branch_lift_eval_spec hmul ?_
      intro lhs _; dsimp only []
      rw [lift, bind_ok]
      refine WP.spec_bind (cmp_i128_eval_spec lhs (IScalar.cast .I128 b.m)) ?_
      intro c hc
      rw [i64_cast_i128_val] at hc
      simp [hc]
  · have hge' : ¬ (a.e.val ≥ b.e.val) := by simpa [ge_iff_le] using hge
    rw [ite_eq_right hge, ite_eq_right hge']
    refine try_branch_lift_eval_spec (cSubI32_eq b.e a.e) ?_
    intro diff hdiff; dsimp only []
    have hdiff_eq : diff.val = b.e.val - a.e.val := cSubI32_some_eq hdiff
    by_cases h64 : diff >= 64#i32
    · have h64' : diff.val ≥ 64 := by simpa [ge_iff_le] using h64
      rw [ite_eq_left h64, ite_eq_left h64']
      by_cases hb : b.m > 0#i64
      · have hb' : b.m.val > 0 := by simpa using hb
        rw [ite_eq_left hb, ite_eq_left hb']; simp only [WP.spec_ok, Option.map_some]; decide
      · have hb' : ¬ (b.m.val > 0) := by simpa using hb
        rw [ite_eq_right hb, ite_eq_right hb']; simp only [WP.spec_ok, Option.map_some]; decide
    · have h64' : ¬ (diff.val ≥ 64) := by simpa [ge_iff_le] using h64
      rw [ite_eq_right h64, ite_eq_right h64', lift, bind_ok]
      have hcast := i32_hcast_u32_val diff (by omega)
      have hp2 := pow2_i128_eval_spec (IScalar.hcast .U32 diff)
      rw [hcast] at hp2
      refine try_branch_eval_spec hp2 ?_
      intro p2 _; dsimp only []
      rw [lift, bind_ok]
      have hmul := cMulI128_eq (IScalar.cast .I128 b.m) p2
      rw [i64_cast_i128_val] at hmul
      refine try_branch_lift_eval_spec hmul ?_
      intro rhs _; dsimp only []
      rw [lift, bind_ok]
      refine WP.spec_bind (cmp_i128_eval_spec (IScalar.cast .I128 a.m) rhs) ?_
      intro c hc
      rw [i64_cast_i128_val] at hc
      simp [hc]

private theorem dyadic_cmp_eval_spec (a b : aeneas_cert.Dyadic) :
    dyadic_cmp a b ⦃ o => o.map IScalar.val = dyadicCmpP (dyadicToP a) (dyadicToP b) ⦄ := by
  unfold dyadic_cmp dyadicCmpP
  refine WP.spec_bind (valid_exp_eval_spec a.e) ?_
  intro b1 hb1
  cases hve1 : validExpP a.e.val with
  | false =>
    rw [hve1] at hb1; subst hb1
    simp [dyadicToP, hve1]
  | true =>
    rw [hve1] at hb1; subst hb1
    simp only [↓reduceIte, dyadicToP, hve1, Bool.not_true, Bool.false_or]
    refine WP.spec_bind (valid_exp_eval_spec b.e) ?_
    intro b2 hb2
    cases hve2 : validExpP b.e.val with
    | false =>
      rw [hve2] at hb2; subst hb2
      simp
    | true =>
      rw [hve2] at hb2; subst hb2
      simp only [↓reduceIte, Bool.not_true]
      by_cases ham0 : a.m = 0#i64
      · rw [ite_eq_left ham0]
        have ha0 : a.m.val = 0 := by simp [ham0]
        by_cases hbm0 : b.m = 0#i64
        · rw [ite_eq_left hbm0]
          have hb0 : b.m.val = 0 := by simp [hbm0]
          simp only [ha0, hb0, decide_true, Bool.and_self, ↓reduceIte, WP.spec_ok, Option.map_some]
          decide
        · rw [ite_eq_right hbm0]
          have hbm_ne : b.m.val ≠ 0 := by
            intro h; apply hbm0
            have hz : (0#i64 : Std.I64).val = 0 := by decide
            exact IScalar.eq_of_val_eq (h.trans hz.symm)
          have hge0 : a.m >= 0#i64 := by simp [ham0]
          rw [ite_eq_left hge0]
          by_cases hble : b.m <= 0#i64
          · rw [ite_eq_left hble]
            have hble' : b.m.val ≤ 0 := by simpa using hble
            simp only [ha0, hbm_ne, decide_false, Bool.and_false, ↓reduceIte,
              show (0 : ℤ) ≥ 0 by omega, hble', decide_true, Bool.and_self, WP.spec_ok, Option.map_some]
            decide
          · rw [ite_eq_right hble]
            have hble' : ¬ (b.m.val ≤ 0) := by simpa using hble
            have hle0 : a.m <= 0#i64 := by simp [ham0]
            have hbge : b.m >= 0#i64 := by change 0 ≤ b.m.val; omega
            rw [ite_eq_left hle0, ite_eq_left hbge]
            have hbge' : b.m.val ≥ 0 := by omega
            simp only [ha0, hbm_ne, hble', hbge', decide_false, decide_true, Bool.and_false,
              Bool.and_self, ↓reduceIte, show (0 : ℤ) ≤ 0 by omega, WP.spec_ok, Option.map_some]
            decide
      · rw [ite_eq_right ham0]
        have ham_ne : a.m.val ≠ 0 := by
          intro h; apply ham0
          have hz : (0#i64 : Std.I64).val = 0 := by decide
          exact IScalar.eq_of_val_eq (h.trans hz.symm)
        by_cases hage : a.m >= 0#i64
        · rw [ite_eq_left hage]
          have hage' : a.m.val ≥ 0 := by simpa [ge_iff_le] using hage
          by_cases hble : b.m <= 0#i64
          · rw [ite_eq_left hble]
            have hble' : b.m.val ≤ 0 := by simpa using hble
            simp only [ham_ne, hage', hble', decide_false, decide_true, Bool.false_and,
              Bool.and_self, ↓reduceIte, WP.spec_ok, Option.map_some]
            decide
          · rw [ite_eq_right hble]
            have hble' : ¬ (b.m.val ≤ 0) := by simpa using hble
            have hnot_ale : ¬ (a.m <= 0#i64) := by change ¬ (a.m.val ≤ 0); omega
            have hnot_ale' : ¬ (a.m.val ≤ 0) := by omega
            rw [ite_eq_right hnot_ale]
            simp only [ham_ne, hble', hnot_ale', decide_false, Bool.false_and, Bool.and_false]
            exact dyadic_cmp_tail_eval_spec a b
        · rw [ite_eq_right hage]
          have hage' : ¬ (a.m.val ≥ 0) := by simpa [ge_iff_le] using hage
          have hale : a.m <= 0#i64 := by change a.m.val ≤ 0; omega
          have hale' : a.m.val ≤ 0 := by omega
          rw [ite_eq_left hale]
          by_cases hbge : b.m >= 0#i64
          · rw [ite_eq_left hbge]
            have hbge' : b.m.val ≥ 0 := by simpa [ge_iff_le] using hbge
            simp only [ham_ne, hage', hale', hbge', decide_false, decide_true, Bool.false_and,
              Bool.and_self, ↓reduceIte, WP.spec_ok, Option.map_some]
            decide
          · rw [ite_eq_right hbge]
            have hbge' : ¬ (b.m.val ≥ 0) := by simpa [ge_iff_le] using hbge
            simp only [ham_ne, hage', hbge', decide_false, Bool.false_and, Bool.and_false]
            exact dyadic_cmp_tail_eval_spec a b

private theorem dyadic_add_hi_lo_eval_spec
    (hi_m : Std.I128) (hi_e : Std.I32) (lo_m : Std.I128) (lo_e : Std.I32) (round_up : Bool)
    (hle : lo_e.val ≤ hi_e.val) :
    (do
      let o1 ← lift (I32.checked_sub hi_e lo_e)
      let cf1 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o1
      match cf1 with
      | core.ops.control_flow.ControlFlow.Continue val1 =>
        if val1 <= 62#i32
        then do
          let i1 ← lift (IScalar.hcast .U32 val1)
          let o2 ← pow2_i128 i1
          let cf2 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o2
          match cf2 with
          | core.ops.control_flow.ControlFlow.Continue val2 =>
            let o3 ← lift (I128.checked_mul hi_m val2)
            let cf3 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o3
            match cf3 with
            | core.ops.control_flow.ControlFlow.Continue val3 =>
              let o4 ← lift (I128.checked_add val3 lo_m)
              let cf4 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o4
              match cf4 with
              | core.ops.control_flow.ControlFlow.Continue val4 =>
                pack_i128 val4 lo_e round_up
              | core.ops.control_flow.ControlFlow.Break residual =>
                core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
                  aeneas_cert.Dyadic residual
            | core.ops.control_flow.ControlFlow.Break residual =>
              core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
                aeneas_cert.Dyadic residual
          | core.ops.control_flow.ControlFlow.Break residual =>
            core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
              aeneas_cert.Dyadic residual
        else do
          let o2 ← lift (I32.checked_sub hi_e 62#i32)
          let cf2 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o2
          match cf2 with
          | core.ops.control_flow.ControlFlow.Continue val2 =>
            let o3 ← lift (I32.checked_sub val1 62#i32)
            let cf3 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o3
            match cf3 with
            | core.ops.control_flow.ControlFlow.Continue val3 =>
              let o4 ← pow2_i128 62#u32
              let cf4 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o4
              match cf4 with
              | core.ops.control_flow.ControlFlow.Continue val4 =>
                let o5 ← lift (I128.checked_mul hi_m val4)
                let cf5 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o5
                match cf5 with
                | core.ops.control_flow.ControlFlow.Continue val5 =>
                  let i1 ← lift (IScalar.hcast .U32 val3)
                  let o6 ← div_pow2_outward lo_m i1 round_up
                  let cf6 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o6
                  match cf6 with
                  | core.ops.control_flow.ControlFlow.Continue val6 =>
                    let o7 ← lift (I128.checked_add val5 val6)
                    let cf7 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o7
                    match cf7 with
                    | core.ops.control_flow.ControlFlow.Continue val7 =>
                      pack_i128 val7 val2 round_up
                    | core.ops.control_flow.ControlFlow.Break residual =>
                      core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
                        aeneas_cert.Dyadic residual
                  | core.ops.control_flow.ControlFlow.Break residual =>
                    core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
                      aeneas_cert.Dyadic residual
                | core.ops.control_flow.ControlFlow.Break residual =>
                  core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
                    aeneas_cert.Dyadic residual
              | core.ops.control_flow.ControlFlow.Break residual =>
                core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
                  aeneas_cert.Dyadic residual
            | core.ops.control_flow.ControlFlow.Break residual =>
              core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
                aeneas_cert.Dyadic residual
          | core.ops.control_flow.ControlFlow.Break residual =>
            core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
              aeneas_cert.Dyadic residual
      | core.ops.control_flow.ControlFlow.Break residual =>
        core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
          aeneas_cert.Dyadic residual)
    ⦃ o => o.map dyadicToP = dyadicAddHiLoP hi_m.val hi_e.val lo_m.val lo_e.val round_up ⦄ := by
  unfold dyadicAddHiLoP
  refine try_branch_lift_eval_spec (cSubI32_eq hi_e lo_e) ?_
  intro diff hdiff; dsimp only []
  have hdiff_eq : diff.val = hi_e.val - lo_e.val := cSubI32_some_eq hdiff
  by_cases h62 : diff <= 62#i32
  · have h62' : diff.val ≤ 62 := by simpa using h62
    rw [ite_eq_left h62, ite_eq_left h62', lift, bind_ok]
    have hcast := i32_hcast_u32_val diff (by omega)
    have hp2 := pow2_i128_eval_spec (IScalar.hcast .U32 diff)
    rw [hcast] at hp2
    refine try_branch_eval_spec hp2 ?_
    intro p2 _; dsimp only []
    refine try_branch_lift_eval_spec (cMulI128_eq hi_m p2) ?_
    intro scaled _; dsimp only []
    refine try_branch_lift_eval_spec (cAddI128_eq scaled lo_m) ?_
    intro sum _; dsimp only []
    exact pack_i128_eval_spec sum lo_e round_up
  · have h62' : ¬ (diff.val ≤ 62) := by simpa using h62
    rw [ite_eq_right h62, ite_eq_right h62']
    have h62I32 : (62#i32 : Std.I32).val = 62 := by decide
    have h62U32 : (62#u32 : Std.U32).val = 62 := by decide
    have hs1 := cSubI32_eq hi_e 62#i32; rw [h62I32] at hs1
    refine try_branch_lift_eval_spec hs1 ?_
    intro new_e _; dsimp only []
    have hs2 := cSubI32_eq diff 62#i32; rw [h62I32] at hs2
    refine try_branch_lift_eval_spec hs2 ?_
    intro shift_lo hsh; dsimp only []
    have hsh_eq : shift_lo.val = diff.val - 62 := cSubI32_some_eq hsh
    have hp62 := pow2_i128_eval_spec 62#u32; rw [h62U32] at hp62
    refine try_branch_eval_spec hp62 ?_
    intro p62 _; dsimp only []
    refine try_branch_lift_eval_spec (cMulI128_eq hi_m p62) ?_
    intro hi_scaled _; dsimp only []
    rw [lift, bind_ok]
    have hcast := i32_hcast_u32_val shift_lo (by omega)
    have hdiv := div_pow2_outward_eval_spec lo_m (IScalar.hcast .U32 shift_lo) round_up
    rw [hcast] at hdiv
    refine try_branch_eval_spec hdiv ?_
    intro lo_scaled _; dsimp only []
    refine try_branch_lift_eval_spec (cAddI128_eq hi_scaled lo_scaled) ?_
    intro sum _; dsimp only []
    exact pack_i128_eval_spec sum new_e round_up

private theorem dyadic_add_ordered_eval_spec
    (am : Std.I128) (ae : Std.I32) (bm : Std.I128) (be : Std.I32) (round_up : Bool) :
    (do
      let (hi_m, hi_e, lo_m, lo_e) ←
        if ae >= be
        then ok (am, ae, bm, be)
        else ok (bm, be, am, ae)
      let o1 ← lift (I32.checked_sub hi_e lo_e)
      let cf1 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o1
      match cf1 with
      | core.ops.control_flow.ControlFlow.Continue val1 =>
        if val1 <= 62#i32
        then do
          let i1 ← lift (IScalar.hcast .U32 val1)
          let o2 ← pow2_i128 i1
          let cf2 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o2
          match cf2 with
          | core.ops.control_flow.ControlFlow.Continue val2 =>
            let o3 ← lift (I128.checked_mul hi_m val2)
            let cf3 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o3
            match cf3 with
            | core.ops.control_flow.ControlFlow.Continue val3 =>
              let o4 ← lift (I128.checked_add val3 lo_m)
              let cf4 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o4
              match cf4 with
              | core.ops.control_flow.ControlFlow.Continue val4 =>
                pack_i128 val4 lo_e round_up
              | core.ops.control_flow.ControlFlow.Break residual =>
                core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
                  aeneas_cert.Dyadic residual
            | core.ops.control_flow.ControlFlow.Break residual =>
              core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
                aeneas_cert.Dyadic residual
          | core.ops.control_flow.ControlFlow.Break residual =>
            core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
              aeneas_cert.Dyadic residual
        else do
          let o2 ← lift (I32.checked_sub hi_e 62#i32)
          let cf2 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o2
          match cf2 with
          | core.ops.control_flow.ControlFlow.Continue val2 =>
            let o3 ← lift (I32.checked_sub val1 62#i32)
            let cf3 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o3
            match cf3 with
            | core.ops.control_flow.ControlFlow.Continue val3 =>
              let o4 ← pow2_i128 62#u32
              let cf4 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o4
              match cf4 with
              | core.ops.control_flow.ControlFlow.Continue val4 =>
                let o5 ← lift (I128.checked_mul hi_m val4)
                let cf5 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o5
                match cf5 with
                | core.ops.control_flow.ControlFlow.Continue val5 =>
                  let i1 ← lift (IScalar.hcast .U32 val3)
                  let o6 ← div_pow2_outward lo_m i1 round_up
                  let cf6 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o6
                  match cf6 with
                  | core.ops.control_flow.ControlFlow.Continue val6 =>
                    let o7 ← lift (I128.checked_add val5 val6)
                    let cf7 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o7
                    match cf7 with
                    | core.ops.control_flow.ControlFlow.Continue val7 =>
                      pack_i128 val7 val2 round_up
                    | core.ops.control_flow.ControlFlow.Break residual =>
                      core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
                        aeneas_cert.Dyadic residual
                  | core.ops.control_flow.ControlFlow.Break residual =>
                    core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
                      aeneas_cert.Dyadic residual
                | core.ops.control_flow.ControlFlow.Break residual =>
                  core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
                    aeneas_cert.Dyadic residual
              | core.ops.control_flow.ControlFlow.Break residual =>
                core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
                  aeneas_cert.Dyadic residual
            | core.ops.control_flow.ControlFlow.Break residual =>
              core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
                aeneas_cert.Dyadic residual
          | core.ops.control_flow.ControlFlow.Break residual =>
            core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
              aeneas_cert.Dyadic residual
      | core.ops.control_flow.ControlFlow.Break residual =>
        core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
          aeneas_cert.Dyadic residual)
    ⦃ o => o.map dyadicToP = dyadicAddOrderedP am.val ae.val bm.val be.val round_up ⦄ := by
  unfold dyadicAddOrderedP
  by_cases hge : ae >= be
  · have hge' : ae.val ≥ be.val := by simpa [ge_iff_le] using hge
    rw [ite_eq_left hge, ite_eq_left hge', bind_ok]; dsimp only [uncurry]
    exact dyadic_add_hi_lo_eval_spec am ae bm be round_up hge'
  · have hge' : ¬ (ae.val ≥ be.val) := by simpa [ge_iff_le] using hge
    rw [ite_eq_right hge, ite_eq_right hge', bind_ok]; dsimp only [uncurry]
    exact dyadic_add_hi_lo_eval_spec bm be am ae round_up (by omega)

private theorem dyadic_add_signed_eval_spec (a b : aeneas_cert.Dyadic) (neg_b round_up : Bool) :
    dyadic_add_signed a b neg_b round_up ⦃ o =>
      o.map dyadicToP = dyadicAddSignedP (dyadicToP a) (dyadicToP b) neg_b round_up ⦄ := by
  unfold dyadic_add_signed dyadicAddSignedP
  refine WP.spec_bind (valid_exp_eval_spec a.e) ?_
  intro b1 hb1
  cases hve1 : validExpP a.e.val with
  | false => rw [hve1] at hb1; subst hb1; simp [dyadicToP, hve1]
  | true =>
    rw [hve1] at hb1; subst hb1
    simp only [↓reduceIte, dyadicToP, hve1, Bool.not_true, Bool.false_or]
    refine WP.spec_bind (valid_exp_eval_spec b.e) ?_
    intro b2 hb2
    cases hve2 : validExpP b.e.val with
    | false => rw [hve2] at hb2; subst hb2; simp
    | true =>
      rw [hve2] at hb2; subst hb2
      rw [ite_eq_left rfl, lift, bind_ok]
      simp only [Bool.not_true, Bool.false_eq_true, ↓reduceIte]
      have hamV : (IScalar.cast .I128 a.m).val = a.m.val := i64_cast_i128_val a.m
      have hbmV : (IScalar.cast .I128 b.m).val = b.m.val := i64_cast_i128_val b.m
      have hz128 : (0#i128 : Std.I128).val = 0 := by decide
      cases neg_b with
      | true =>
        rw [ite_eq_left rfl, lift, bind_ok]
        simp only [↓reduceIte]
        have hsub := cSubI128_eq 0#i128 (IScalar.cast .I128 b.m)
        rw [hz128, hbmV] at hsub
        refine try_branch_lift_eval_spec hsub ?_
        intro bm _; dsimp only []
        by_cases ha0 : IScalar.cast .I128 a.m = 0#i128
        · rw [ite_eq_left ha0]
          have ha0' : a.m.val = 0 := by rw [← hamV, ha0, hz128]
          by_cases hb0 : bm = 0#i128
          · rw [ite_eq_left hb0]
            have hb0' : bm.val = 0 := by rw [hb0, hz128]
            simp only [ha0', hb0', decide_true, Bool.and_self, ↓reduceIte, WP.spec_ok, Option.map_some]
            unfold dyadicToP; decide
          · rw [ite_eq_right hb0, ite_eq_left ha0]
            have hb0' : bm.val ≠ 0 := by
              intro h; apply hb0; exact IScalar.eq_of_val_eq (h.trans hz128.symm)
            simp only [ha0', hb0', decide_false, Bool.and_false, ↓reduceIte]
            exact pack_i128_eval_spec bm b.e round_up
        · rw [ite_eq_right ha0, ite_eq_right ha0]
          have ha0' : a.m.val ≠ 0 := by
            intro h; apply ha0; exact IScalar.eq_of_val_eq (by rw [hamV, hz128]; exact h)
          by_cases hb0 : bm = 0#i128
          · rw [ite_eq_left hb0]
            have hb0' : bm.val = 0 := by rw [hb0, hz128]
            simp only [ha0', hb0', decide_false, Bool.false_and, ↓reduceIte]
            have h := pack_i128_eval_spec (IScalar.cast .I128 a.m) a.e round_up
            rwa [hamV] at h
          · rw [ite_eq_right hb0]
            have hb0' : bm.val ≠ 0 := by
              intro h; apply hb0; exact IScalar.eq_of_val_eq (h.trans hz128.symm)
            simp only [ha0', hb0', decide_false, Bool.false_and, ↓reduceIte]
            have h := dyadic_add_ordered_eval_spec (IScalar.cast .I128 a.m) a.e bm b.e round_up
            rwa [hamV] at h
      | false =>
        rw [ite_eq_right Bool.false_ne_true, lift, bind_ok]
        simp only [Bool.false_eq_true, ↓reduceIte, Option.bind_some]
        by_cases ha0 : IScalar.cast .I128 a.m = 0#i128
        · rw [ite_eq_left ha0]
          have ha0' : a.m.val = 0 := by rw [← hamV, ha0, hz128]
          by_cases hb0 : IScalar.cast .I128 b.m = 0#i128
          · rw [ite_eq_left hb0]
            have hb0' : b.m.val = 0 := by rw [← hbmV, hb0, hz128]
            simp only [ha0', hb0', decide_true, Bool.and_self, ↓reduceIte, WP.spec_ok, Option.map_some]
            unfold dyadicToP; decide
          · rw [ite_eq_right hb0, ite_eq_left ha0]
            have hb0' : b.m.val ≠ 0 := by
              intro h; apply hb0; exact IScalar.eq_of_val_eq (by rw [hbmV, hz128]; exact h)
            simp only [ha0', hb0', decide_false, Bool.and_false, ↓reduceIte]
            have h := pack_i128_eval_spec (IScalar.cast .I128 b.m) b.e round_up
            rwa [hbmV] at h
        · rw [ite_eq_right ha0, ite_eq_right ha0]
          have ha0' : a.m.val ≠ 0 := by
            intro h; apply ha0; exact IScalar.eq_of_val_eq (by rw [hamV, hz128]; exact h)
          by_cases hb0 : IScalar.cast .I128 b.m = 0#i128
          · rw [ite_eq_left hb0]
            have hb0' : b.m.val = 0 := by rw [← hbmV, hb0, hz128]
            simp only [ha0', hb0', decide_false, Bool.false_and, ↓reduceIte]
            have h := pack_i128_eval_spec (IScalar.cast .I128 a.m) a.e round_up
            rwa [hamV] at h
          · rw [ite_eq_right hb0]
            have hb0' : b.m.val ≠ 0 := by
              intro h; apply hb0; exact IScalar.eq_of_val_eq (by rw [hbmV, hz128]; exact h)
            simp only [ha0', hb0', decide_false, Bool.false_and, ↓reduceIte]
            have h := dyadic_add_ordered_eval_spec (IScalar.cast .I128 a.m) a.e
              (IScalar.cast .I128 b.m) b.e round_up
            rwa [hamV, hbmV] at h

private theorem dyadic_neg_eval_spec (a : aeneas_cert.Dyadic) :
    dyadic_neg a ⦃ o => o.map dyadicToP = dyadicNegP (dyadicToP a) ⦄ := by
  unfold dyadic_neg dyadicNegP
  refine WP.spec_bind (valid_exp_eval_spec a.e) ?_
  intro b hb
  cases hve : validExpP a.e.val with
  | false => rw [hve] at hb; subst hb; simp [dyadicToP, hve]
  | true =>
    rw [hve] at hb; subst hb
    simp only [↓reduceIte, dyadicToP, hve, Bool.not_true]
    have hsub := cSubI64_eq 0#i64 a.m
    have hz : (0#i64 : Std.I64).val = 0 := by decide
    rw [hz] at hsub
    refine try_branch_lift_eval_spec hsub ?_
    intro nm _; dsimp only []
    simp [dyadicToP]

private theorem dyadic_mul_outward_eval_spec (a b : aeneas_cert.Dyadic) (round_up : Bool) :
    dyadic_mul_outward a b round_up ⦃ o =>
      o.map dyadicToP = dyadicMulOutwardP (dyadicToP a) (dyadicToP b) round_up ⦄ := by
  unfold dyadic_mul_outward dyadicMulOutwardP
  refine WP.spec_bind (valid_exp_eval_spec a.e) ?_
  intro b1 hb1
  cases hve1 : validExpP a.e.val with
  | false => rw [hve1] at hb1; subst hb1; simp [dyadicToP, hve1]
  | true =>
    rw [hve1] at hb1; subst hb1
    simp only [↓reduceIte, dyadicToP, hve1, Bool.not_true, Bool.false_or]
    refine WP.spec_bind (valid_exp_eval_spec b.e) ?_
    intro b2 hb2
    cases hve2 : validExpP b.e.val with
    | false => rw [hve2] at hb2; subst hb2; simp
    | true =>
      rw [hve2] at hb2; subst hb2
      rw [ite_eq_left rfl, lift, bind_ok, lift, bind_ok]
      simp only [Bool.not_true, Bool.false_eq_true, ↓reduceIte]
      have hmul := cMulI128_eq (IScalar.cast .I128 a.m) (IScalar.cast .I128 b.m)
      rw [i64_cast_i128_val, i64_cast_i128_val] at hmul
      refine try_branch_lift_eval_spec hmul ?_
      intro prod _; dsimp only []
      refine try_branch_lift_eval_spec (cAddI32_eq a.e b.e) ?_
      intro exp _; dsimp only []
      exact pack_i128_eval_spec prod exp round_up

private theorem scale_div_numerator_loop_eval_spec
    (num0 limit neg_limit : Std.I128) (shift0 : Std.I32) (ok0 : Bool)
    (n : ℕ) (_hsh0 : ok0 = true → 0 ≤ shift0.val ∧ shift0.val ≤ 125)
    (hn : (if ok0 then (125 - shift0.val).toNat + 1 else 0) < n) :
    scale_div_numerator_loop num0 limit neg_limit shift0 ok0 ⦃ res =>
      (res.1.val, res.2.1.val, res.2.2) =
        scaleLoopP limit.val neg_limit.val n num0.val shift0.val ok0 ⦄ := by
  unfold scale_div_numerator_loop
  let measure : Std.I128 × Std.I32 × Bool → ℕ :=
    fun s => if s.2.2 then (125 - s.2.1.val).toNat + 1 else 0
  let pLoop : ℕ → Std.I128 × Std.I32 × Bool → ℤ × ℤ × Bool :=
    fun k s => scaleLoopP limit.val neg_limit.val k s.1.val s.2.1.val s.2.2
  have h2V : (2#i128 : Std.I128).val = 2 := by decide
  have h1V : (1#i32 : Std.I32).val = 1 := by decide
  refine loop_eval_by_fuel _ measure (fun r : Std.I128 × Std.I32 × Bool => (r.1.val, r.2.1.val, r.2.2)) pLoop ?_ n
    (num0, shift0, ok0) hn
  rintro k ⟨num, shift, ok1⟩ _
  dsimp only [pLoop, measure]
  unfold scale_div_numerator_loop.body
  cases ok1 with
  | false => simp [scaleLoopP]
  | true =>
    simp only [↓reduceIte]
    by_cases hlo : num ≥ neg_limit
    · have hlo' : num.val ≥ neg_limit.val := by simpa [ge_iff_le] using hlo
      rw [ite_eq_left hlo]
      by_cases hhi : num ≤ limit
      · have hhi' : num.val ≤ limit.val := by simpa using hhi
        rw [ite_eq_left hhi]
        by_cases hsh : shift < 125#i32
        · have hsh' : shift.val < 125 := by simpa using hsh
          rw [ite_eq_left hsh, lift, bind_ok]
          have hm := cMulI128_eq num 2#i128; rw [h2V] at hm
          have ha := cAddI32_eq shift 1#i32; rw [h1V] at ha
          have hcond : (true && decide (num.val ≥ neg_limit.val) && decide (num.val ≤ limit.val) &&
              decide (shift.val < 125)) = true := by simp [hlo', hhi', hsh']
          cases hmc : I128.checked_mul num 2#i128 with
          | none =>
            rw [hmc] at hm; simp only [Option.map_none] at hm
            simp only [bind_ok, uncurry, lift]
            cases hac : I32.checked_add shift 1#i32 with
            | none =>
              rw [hac] at ha; simp only [Option.map_none] at ha
              simp only [WP.spec_ok, Bool.false_eq_true, ↓reduceIte]
              refine ⟨by omega, ?_⟩
              simp only [scaleLoopP, hcond, ↓reduceIte, ← hm, ← ha]
            | some s2 =>
              rw [hac] at ha; simp only [Option.map_some] at ha
              simp only [WP.spec_ok, Bool.false_eq_true, ↓reduceIte]
              refine ⟨by omega, ?_⟩
              simp only [scaleLoopP, hcond, ↓reduceIte, ← hm, ← ha]
          | some n2 =>
            rw [hmc] at hm; simp only [Option.map_some] at hm
            simp only [bind_ok, uncurry, lift]
            cases hac : I32.checked_add shift 1#i32 with
            | none =>
              rw [hac] at ha; simp only [Option.map_none] at ha
              simp only [WP.spec_ok, Bool.false_eq_true, ↓reduceIte]
              refine ⟨by omega, ?_⟩
              simp only [scaleLoopP, hcond, ↓reduceIte, ← hm, ← ha]
            | some s2 =>
              rw [hac] at ha; simp only [Option.map_some] at ha
              have hs2_eq : s2.val = shift.val + 1 := by
                unfold cAddI32 i32Min i32Max at ha; dsimp only at ha
                split_ifs at ha
                exact Option.some.inj ha
              simp only [WP.spec_ok, ↓reduceIte]
              refine ⟨by omega, ?_⟩
              simp only [scaleLoopP, hcond, ↓reduceIte, ← hm, ← ha]
        · have hsh' : ¬ (shift.val < 125) := by simpa using hsh
          rw [ite_eq_right hsh]; simp [scaleLoopP, hsh']
      · have hhi' : ¬ (num.val ≤ limit.val) := by simpa using hhi
        rw [ite_eq_right hhi]; simp [scaleLoopP, hhi']
    · have hlo' : ¬ (num.val ≥ neg_limit.val) := by simpa [ge_iff_le] using hlo
      rw [ite_eq_right hlo]; simp [scaleLoopP, hlo']

private theorem scale_div_numerator_eval_spec (num : Std.I128) :
    scale_div_numerator num ⦃ o =>
      o.map (fun p => (p.1.val, p.2.val)) = scaleDivNumeratorP num.val ⦄ := by
  unfold scale_div_numerator scaleDivNumeratorP
  have h124 : (124#u32 : Std.U32).val = 124 := by decide
  have hp := pow2_i128_eval_spec 124#u32; rw [h124] at hp
  refine try_branch_eval_spec hp ?_
  intro lim _; dsimp only []
  have hz : (0#i128 : Std.I128).val = 0 := by decide
  have hsub := cSubI128_eq 0#i128 lim; rw [hz] at hsub
  refine try_branch_lift_eval_spec hsub ?_
  intro neg_lim _; dsimp only []
  have hz32 : (0#i32 : Std.I32).val = 0 := by decide
  refine WP.spec_bind (scale_div_numerator_loop_eval_spec num lim neg_lim 0#i32 true 127
    (fun _ => by simp [hz32]) (by simp [hz32])) ?_
  rintro ⟨n1, sh, ok1⟩ hloop
  simp only [uncurry]
  rw [hz32] at hloop
  rw [← hloop]
  cases ok1 <;> simp

private theorem dyadic_div_body_eval_spec (a b : aeneas_cert.Dyadic)
    (norm_num pos_denom : Std.I128) (round_up : Bool) :
    (do
      let o2 ← scale_div_numerator norm_num
      let cf2 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o2
      match cf2 with
      | core.ops.control_flow.ControlFlow.Continue val2 =>
        let (scaled_num, shift) := val2
        let o3 ← div_pos_outward scaled_num pos_denom round_up
        let cf3 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o3
        match cf3 with
        | core.ops.control_flow.ControlFlow.Continue val3 =>
          let o4 ← lift (I32.checked_sub a.e b.e)
          let cf4 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o4
          match cf4 with
          | core.ops.control_flow.ControlFlow.Continue val4 =>
            let o5 ← lift (I32.checked_sub val4 shift)
            let cf5 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o5
            match cf5 with
            | core.ops.control_flow.ControlFlow.Continue val5 =>
              pack_i128 val3 val5 round_up
            | core.ops.control_flow.ControlFlow.Break residual =>
              core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
                aeneas_cert.Dyadic residual
          | core.ops.control_flow.ControlFlow.Break residual =>
            core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
              aeneas_cert.Dyadic residual
        | core.ops.control_flow.ControlFlow.Break residual =>
          core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
            aeneas_cert.Dyadic residual
      | core.ops.control_flow.ControlFlow.Break residual =>
        core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
          aeneas_cert.Dyadic residual)
    ⦃ o => o.map dyadicToP = dyadicDivBodyP a.e.val b.e.val norm_num.val pos_denom.val round_up ⦄ := by
  unfold dyadicDivBodyP
  refine try_branch_eval_spec (scale_div_numerator_eval_spec norm_num) ?_
  rintro ⟨sn, sh⟩ _; dsimp only []
  refine try_branch_eval_spec (div_pos_outward_eval_spec sn pos_denom round_up) ?_
  intro q _; dsimp only []
  refine try_branch_lift_eval_spec (cSubI32_eq a.e b.e) ?_
  intro ed _; dsimp only []
  refine try_branch_lift_eval_spec (cSubI32_eq ed sh) ?_
  intro exp _; dsimp only []
  exact pack_i128_eval_spec q exp round_up

private theorem dyadic_div_outward_eval_spec (a b : aeneas_cert.Dyadic) (round_up : Bool) :
    dyadic_div_outward a b round_up ⦃ o =>
      o.map dyadicToP = dyadicDivOutwardP (dyadicToP a) (dyadicToP b) round_up ⦄ := by
  unfold dyadic_div_outward dyadicDivOutwardP
  refine WP.spec_bind (valid_exp_eval_spec a.e) ?_
  intro b1 hb1
  cases hve1 : validExpP a.e.val with
  | false => rw [hve1] at hb1; subst hb1; simp [dyadicToP, hve1]
  | true =>
    rw [hve1] at hb1; subst hb1
    simp only [↓reduceIte, dyadicToP, hve1, Bool.not_true, Bool.false_or]
    refine WP.spec_bind (valid_exp_eval_spec b.e) ?_
    intro b2 hb2
    cases hve2 : validExpP b.e.val with
    | false => rw [hve2] at hb2; subst hb2; simp
    | true =>
      rw [hve2] at hb2; subst hb2
      simp only [↓reduceIte, Bool.not_true, Bool.false_or]
      by_cases hbm0 : b.m = 0#i64
      · simp [hbm0]
      · have hbm0' : b.m.val ≠ 0 := by
          intro h; apply hbm0
          have hz : (0#i64 : Std.I64).val = 0 := by decide
          exact IScalar.eq_of_val_eq (h.trans hz.symm)
        rw [ite_eq_right hbm0]; simp only [hbm0', decide_false, Bool.false_eq_true, ↓reduceIte]
        by_cases ham0 : a.m = 0#i64
        · have ham0' : a.m.val = 0 := by simp [ham0]
          rw [ite_eq_left ham0]; simp only [ham0', ↓reduceIte, WP.spec_ok, Option.map_some]
          unfold dyadicToP; decide
        · have ham0' : a.m.val ≠ 0 := by
            intro h; apply ham0
            have hz : (0#i64 : Std.I64).val = 0 := by decide
            exact IScalar.eq_of_val_eq (h.trans hz.symm)
          rw [ite_eq_right ham0, lift, bind_ok, lift, bind_ok]
          simp only [ham0', ↓reduceIte]
          have hamV : (IScalar.cast .I128 a.m).val = a.m.val := i64_cast_i128_val a.m
          have hbmV : (IScalar.cast .I128 b.m).val = b.m.val := i64_cast_i128_val b.m
          have hz : (0#i128 : Std.I128).val = 0 := by decide
          by_cases hneg : IScalar.cast .I128 b.m < 0#i128
          · have hneg' : b.m.val < 0 := by
              have h1 : (IScalar.cast .I128 b.m).val < 0 := by simpa using hneg
              omega
            rw [ite_eq_left hneg]; simp only [hneg', ↓reduceIte]
            have hs1 := cSubI128_eq 0#i128 (IScalar.cast .I128 a.m); rw [hz, hamV] at hs1
            refine try_branch_lift_eval_spec hs1 ?_
            intro nn _; dsimp only []
            have hs2 := cSubI128_eq 0#i128 (IScalar.cast .I128 b.m); rw [hz, hbmV] at hs2
            refine try_branch_lift_eval_spec hs2 ?_
            intro pd _; dsimp only []
            exact dyadic_div_body_eval_spec a b nn pd round_up
          · have hneg' : ¬ (b.m.val < 0) := by
              have h1 : ¬ ((IScalar.cast .I128 b.m).val < 0) := by simpa using hneg
              omega
            rw [ite_eq_right hneg]; simp only [hneg', ↓reduceIte]
            have h := dyadic_div_body_eval_spec a b
              (IScalar.cast .I128 a.m) (IScalar.cast .I128 b.m) round_up
            rwa [hamV, hbmV] at h

private theorem dyadic_min_eval_spec (a b : aeneas_cert.Dyadic) :
    dyadic_min a b ⦃ o => o.map dyadicToP = dyadicMinP (dyadicToP a) (dyadicToP b) ⦄ := by
  unfold dyadic_min dyadicMinP
  refine try_branch_eval_spec (dyadic_cmp_eval_spec a b) ?_
  intro c _; dsimp only []
  by_cases hle : c <= 0#i8
  · have hle' : c.val ≤ 0 := by simpa using hle
    simp [hle, hle']
  · have hle' : ¬ (c.val ≤ 0) := by simpa using hle
    simp [hle, hle']

private theorem dyadic_max_eval_spec (a b : aeneas_cert.Dyadic) :
    dyadic_max a b ⦃ o => o.map dyadicToP = dyadicMaxP (dyadicToP a) (dyadicToP b) ⦄ := by
  unfold dyadic_max dyadicMaxP
  refine try_branch_eval_spec (dyadic_cmp_eval_spec a b) ?_
  intro c _; dsimp only []
  by_cases hge : c >= 0#i8
  · have hge' : c.val ≥ 0 := by simpa [ge_iff_le] using hge
    simp [hge, hge']
  · have hge' : ¬ (c.val ≥ 0) := by simpa [ge_iff_le] using hge
    simp [hge, hge']

private theorem min4_eval_spec (a b c d : aeneas_cert.Dyadic) :
    min4 a b c d ⦃ o =>
      o.map dyadicToP = min4P (dyadicToP a) (dyadicToP b) (dyadicToP c) (dyadicToP d) ⦄ := by
  unfold min4 min4P
  refine try_branch_eval_spec (dyadic_min_eval_spec a b) ?_; intro x _; dsimp only []
  refine try_branch_eval_spec (dyadic_min_eval_spec c d) ?_; intro y _; dsimp only []
  exact dyadic_min_eval_spec x y

private theorem max4_eval_spec (a b c d : aeneas_cert.Dyadic) :
    max4 a b c d ⦃ o =>
      o.map dyadicToP = max4P (dyadicToP a) (dyadicToP b) (dyadicToP c) (dyadicToP d) ⦄ := by
  unfold max4 max4P
  refine try_branch_eval_spec (dyadic_max_eval_spec a b) ?_; intro x _; dsimp only []
  refine try_branch_eval_spec (dyadic_max_eval_spec c d) ?_; intro y _; dsimp only []
  exact dyadic_max_eval_spec x y

private theorem point_iv_eval_spec (d : aeneas_cert.Dyadic) :
    point_iv d ⦃ o => o.map ivToP = pointIvP (dyadicToP d) ⦄ := by
  unfold point_iv pointIvP
  refine WP.spec_bind (valid_exp_eval_spec d.e) ?_
  intro b hb
  cases hve : validExpP d.e.val with
  | false => rw [hve] at hb; subst hb; simp [dyadicToP, hve]
  | true => rw [hve] at hb; subst hb; simp [ivToP, dyadicToP, hve]

private theorem iv_is_valid_eval_spec (x : Interval) :
    iv_is_valid x ⦃ o => o = ivIsValidP (ivToP x) ⦄ := by
  have h : iv_is_valid x ⦃ o => o.map id = ivIsValidP (ivToP x) ⦄ := by
    unfold iv_is_valid ivIsValidP ivToP; dsimp only []
    refine try_branch_eval_spec (dyadic_cmp_eval_spec x.lo x.hi) ?_
    intro c _; dsimp only []
    simp only [WP.spec_ok, Option.map_some, id_eq]
    congr 1
  simpa [Option.map_id] using h

private theorem iv_contains_eval_spec (outer inner : Interval) :
    iv_contains outer inner ⦃ o => o = ivContainsP (ivToP outer) (ivToP inner) ⦄ := by
  have h : iv_contains outer inner ⦃ o => o.map id = ivContainsP (ivToP outer) (ivToP inner) ⦄ := by
    unfold iv_contains ivContainsP
    refine try_branch_eval_spec (f := id) (by simpa [Option.map_id] using iv_is_valid_eval_spec outer) ?_
    intro b1 _; dsimp only []
    cases b1 with
    | false => simp
    | true =>
      simp only [↓reduceIte]
      refine try_branch_eval_spec (f := id) (by simpa [Option.map_id] using iv_is_valid_eval_spec inner) ?_
      intro b2 _; dsimp only []
      cases b2 with
      | false => simp
      | true =>
        simp only [↓reduceIte]
        dsimp only [ivToP]
        refine try_branch_eval_spec (dyadic_cmp_eval_spec outer.lo inner.lo) ?_
        intro c1 _; dsimp only []
        refine try_branch_eval_spec (dyadic_cmp_eval_spec inner.hi outer.hi) ?_
        intro c2 _; dsimp only []
        by_cases h1 : c1 <= 0#i8
        · have h1' : c1.val ≤ 0 := by simpa using h1
          rw [ite_eq_left h1]; simp only [WP.spec_ok, Option.map_some, id_eq, h1', decide_true, Bool.true_and]
          congr 1
        · have h1' : ¬ (c1.val ≤ 0) := by simpa using h1
          simp [h1, h1']
  simpa [Option.map_id] using h

private theorem iv_contains_zero_eval_spec (x : Interval) :
    iv_contains_zero x ⦃ o => o = ivContainsZeroP (ivToP x) ⦄ := by
  have h : iv_contains_zero x ⦃ o => o.map id = ivContainsZeroP (ivToP x) ⦄ := by
    unfold iv_contains_zero ivContainsZeroP
    refine try_branch_eval_spec (f := id) (by simpa [Option.map_id] using iv_is_valid_eval_spec x) ?_
    intro b _; dsimp only []
    cases b with
    | false => simp
    | true =>
      simp only [↓reduceIte]
      dsimp only [ivToP]
      have hz : dyadicToP { m := 0#i64, e := 0#i32 } = ⟨0, 0⟩ := by unfold dyadicToP; decide
      have hc1 := dyadic_cmp_eval_spec x.lo { m := 0#i64, e := 0#i32 }; rw [hz] at hc1
      refine try_branch_eval_spec hc1 ?_; intro c1 _; dsimp only []
      have hc2 := dyadic_cmp_eval_spec { m := 0#i64, e := 0#i32 } x.hi; rw [hz] at hc2
      refine try_branch_eval_spec hc2 ?_; intro c2 _; dsimp only []
      by_cases h1 : c1 <= 0#i8
      · have h1' : c1.val ≤ 0 := by simpa using h1
        rw [ite_eq_left h1]; simp only [WP.spec_ok, Option.map_some, id_eq, h1', decide_true, Bool.true_and]
        congr 1
      · have h1' : ¬ (c1.val ≤ 0) := by simpa using h1
        simp [h1, h1']
  simpa [Option.map_id] using h

private theorem iv_add_eval_spec (a b : Interval) :
    iv_add a b ⦃ o => o.map ivToP = ivAddP (ivToP a) (ivToP b) ⦄ := by
  unfold iv_add ivAddP
  refine try_branch_eval_spec (f := id) (by simpa [Option.map_id] using iv_is_valid_eval_spec a) ?_
  intro b1 _; dsimp only []
  cases b1 with
  | false => simp
  | true =>
    simp only [↓reduceIte]
    refine try_branch_eval_spec (f := id) (by simpa [Option.map_id] using iv_is_valid_eval_spec b) ?_
    intro b2 _; dsimp only []
    cases b2 with
    | false => simp
    | true =>
      simp only [↓reduceIte]
      dsimp only [ivToP]
      refine try_branch_eval_spec (by simpa [dyadic_add_lo] using dyadic_add_signed_eval_spec a.lo b.lo false false) ?_
      intro lo _; dsimp only []
      refine try_branch_eval_spec (by simpa [dyadic_add_hi] using dyadic_add_signed_eval_spec a.hi b.hi false true) ?_
      intro hi _; dsimp only []
      simp [ivToP]

private theorem iv_sub_eval_spec (a b : Interval) :
    iv_sub a b ⦃ o => o.map ivToP = ivSubP (ivToP a) (ivToP b) ⦄ := by
  unfold iv_sub ivSubP
  refine try_branch_eval_spec (f := id) (by simpa [Option.map_id] using iv_is_valid_eval_spec a) ?_
  intro b1 _; dsimp only []
  cases b1 with
  | false => simp
  | true =>
    simp only [↓reduceIte]
    refine try_branch_eval_spec (f := id) (by simpa [Option.map_id] using iv_is_valid_eval_spec b) ?_
    intro b2 _; dsimp only []
    cases b2 with
    | false => simp
    | true =>
      simp only [↓reduceIte]
      dsimp only [ivToP]
      refine try_branch_eval_spec (by simpa [dyadic_sub_lo] using dyadic_add_signed_eval_spec a.lo b.hi true false) ?_
      intro lo _; dsimp only []
      refine try_branch_eval_spec (by simpa [dyadic_sub_hi] using dyadic_add_signed_eval_spec a.hi b.lo true true) ?_
      intro hi _; dsimp only []
      simp [ivToP]

private theorem iv_mul_eval_spec (a b : Interval) :
    iv_mul a b ⦃ o => o.map ivToP = ivMulP (ivToP a) (ivToP b) ⦄ := by
  unfold iv_mul ivMulP
  refine try_branch_eval_spec (f := id) (by simpa [Option.map_id] using iv_is_valid_eval_spec a) ?_
  intro b1 _; dsimp only []
  cases b1 with
  | false => simp
  | true =>
    simp only [↓reduceIte]
    refine try_branch_eval_spec (f := id) (by simpa [Option.map_id] using iv_is_valid_eval_spec b) ?_
    intro b2 _; dsimp only []
    cases b2 with
    | false => simp
    | true =>
      simp only [↓reduceIte]
      dsimp only [ivToP]
      refine try_branch_eval_spec (by simpa [dyadic_mul_lo] using dyadic_mul_outward_eval_spec a.lo b.lo false) ?_; intro l1 _; dsimp only []
      refine try_branch_eval_spec (by simpa [dyadic_mul_lo] using dyadic_mul_outward_eval_spec a.lo b.hi false) ?_; intro l2 _; dsimp only []
      refine try_branch_eval_spec (by simpa [dyadic_mul_lo] using dyadic_mul_outward_eval_spec a.hi b.lo false) ?_; intro l3 _; dsimp only []
      refine try_branch_eval_spec (by simpa [dyadic_mul_lo] using dyadic_mul_outward_eval_spec a.hi b.hi false) ?_; intro l4 _; dsimp only []
      refine try_branch_eval_spec (by simpa [dyadic_mul_hi] using dyadic_mul_outward_eval_spec a.lo b.lo true) ?_; intro u1 _; dsimp only []
      refine try_branch_eval_spec (by simpa [dyadic_mul_hi] using dyadic_mul_outward_eval_spec a.lo b.hi true) ?_; intro u2 _; dsimp only []
      refine try_branch_eval_spec (by simpa [dyadic_mul_hi] using dyadic_mul_outward_eval_spec a.hi b.lo true) ?_; intro u3 _; dsimp only []
      refine try_branch_eval_spec (by simpa [dyadic_mul_hi] using dyadic_mul_outward_eval_spec a.hi b.hi true) ?_; intro u4 _; dsimp only []
      refine try_branch_eval_spec (min4_eval_spec l1 l2 l3 l4) ?_; intro lo _; dsimp only []
      refine try_branch_eval_spec (max4_eval_spec u1 u2 u3 u4) ?_; intro hi _; dsimp only []
      simp [ivToP]

private theorem iv_div_eval_spec (a b : Interval) :
    iv_div a b ⦃ o => o.map ivToP = ivDivP (ivToP a) (ivToP b) ⦄ := by
  unfold iv_div ivDivP
  refine try_branch_eval_spec (f := id) (by simpa [Option.map_id] using iv_is_valid_eval_spec a) ?_
  intro b1 _; dsimp only []
  cases b1 with
  | false => simp
  | true =>
    simp only [↓reduceIte]
    refine try_branch_eval_spec (f := id) (by simpa [Option.map_id] using iv_contains_zero_eval_spec b) ?_
    intro has0 _; dsimp only []
    cases has0 with
    | true => simp
    | false =>
      simp only [Bool.false_eq_true, ↓reduceIte]
      dsimp only [ivToP]
      refine try_branch_eval_spec (by simpa [dyadic_div_lo] using dyadic_div_outward_eval_spec a.lo b.lo false) ?_; intro l1 _; dsimp only []
      refine try_branch_eval_spec (by simpa [dyadic_div_lo] using dyadic_div_outward_eval_spec a.lo b.hi false) ?_; intro l2 _; dsimp only []
      refine try_branch_eval_spec (by simpa [dyadic_div_lo] using dyadic_div_outward_eval_spec a.hi b.lo false) ?_; intro l3 _; dsimp only []
      refine try_branch_eval_spec (by simpa [dyadic_div_lo] using dyadic_div_outward_eval_spec a.hi b.hi false) ?_; intro l4 _; dsimp only []
      refine try_branch_eval_spec (by simpa [dyadic_div_hi] using dyadic_div_outward_eval_spec a.lo b.lo true) ?_; intro u1 _; dsimp only []
      refine try_branch_eval_spec (by simpa [dyadic_div_hi] using dyadic_div_outward_eval_spec a.lo b.hi true) ?_; intro u2 _; dsimp only []
      refine try_branch_eval_spec (by simpa [dyadic_div_hi] using dyadic_div_outward_eval_spec a.hi b.lo true) ?_; intro u3 _; dsimp only []
      refine try_branch_eval_spec (by simpa [dyadic_div_hi] using dyadic_div_outward_eval_spec a.hi b.hi true) ?_; intro u4 _; dsimp only []
      refine try_branch_eval_spec (min4_eval_spec l1 l2 l3 l4) ?_; intro lo _; dsimp only []
      refine try_branch_eval_spec (max4_eval_spec u1 u2 u3 u4) ?_; intro hi _; dsimp only []
      simp [ivToP]

private theorem get_coeff_eval_spec (coeffs : Array aeneas_cert.Dyadic 8#usize) (idx : Std.Usize) :
    get_coeff coeffs idx ⦃ o => o.map dyadicToP = getCoeffP (coeffsToP coeffs) idx.val ⦄ := by
  unfold get_coeff getCoeffP coeffsToP
  have hlen : coeffs.length = 8 := by simp [Array.length]
  have hval_len : coeffs.val.length = 8 := coeffs.property
  match h : idx.val with
  | 0 =>
    refine WP.spec_bind (Array.index_usize_spec coeffs 0#usize (by rw [hlen]; decide)) ?_
    intro d hd; simp [hd, hval_len]
  | 1 =>
    refine WP.spec_bind (Array.index_usize_spec coeffs 1#usize (by rw [hlen]; decide)) ?_
    intro d hd; simp [hd, hval_len]
  | 2 =>
    refine WP.spec_bind (Array.index_usize_spec coeffs 2#usize (by rw [hlen]; decide)) ?_
    intro d hd; simp [hd, hval_len]
  | 3 =>
    refine WP.spec_bind (Array.index_usize_spec coeffs 3#usize (by rw [hlen]; decide)) ?_
    intro d hd; simp [hd, hval_len]
  | 4 =>
    refine WP.spec_bind (Array.index_usize_spec coeffs 4#usize (by rw [hlen]; decide)) ?_
    intro d hd; simp [hd, hval_len]
  | 5 =>
    refine WP.spec_bind (Array.index_usize_spec coeffs 5#usize (by rw [hlen]; decide)) ?_
    intro d hd; simp [hd, hval_len]
  | 6 =>
    refine WP.spec_bind (Array.index_usize_spec coeffs 6#usize (by rw [hlen]; decide)) ?_
    intro d hd; simp [hd, hval_len]
  | 7 =>
    refine WP.spec_bind (Array.index_usize_spec coeffs 7#usize (by rw [hlen]; decide)) ?_
    intro d hd; simp [hd, hval_len]
  | n + 8 =>
    have : ¬ (n + 8 < 8) := by omega
    simp [this]

private theorem scaled_deriv_coeff_eval_spec (c : aeneas_cert.Dyadic) (k : Std.Usize) :
    scaled_deriv_coeff c k ⦃ o => o.map ivToP = scaledDerivCoeffP (dyadicToP c) k.val ⦄ := by
  unfold scaled_deriv_coeff scaledDerivCoeffP
  refine WP.spec_bind (valid_exp_eval_spec c.e) ?_
  intro b hb
  cases hve : validExpP c.e.val with
  | false => rw [hve] at hb; subst hb; simp [dyadicToP, hve]
  | true =>
    rw [hve] at hb; subst hb
    simp only [↓reduceIte, dyadicToP, hve, Bool.not_true, Bool.false_or]
    by_cases hk0 : k = 0#usize
    · simp [hk0]
    · have hk0' : k.val ≠ 0 := by
        intro h; apply hk0
        have hz : (0#usize : Std.Usize).val = 0 := by decide
        exact UScalar.eq_of_val_eq (h.trans hz.symm)
      rw [ite_eq_right hk0]; simp only [hk0', decide_false, Bool.false_or]
      by_cases hk7 : k > MAX_POLY_DEGREE
      · have hk7' : k.val > 7 := by
          have hm : MAX_POLY_DEGREE.val = 7 := by unfold MAX_POLY_DEGREE; decide
          have : MAX_POLY_DEGREE.val < k.val := by simpa [gt_iff_lt] using hk7
          omega
        simp [hk7, hk7']
      · have hk7' : ¬ (k.val > 7) := by
          have hm : MAX_POLY_DEGREE.val = 7 := by unfold MAX_POLY_DEGREE; decide
          have : ¬ (MAX_POLY_DEGREE.val < k.val) := by simpa [gt_iff_lt] using hk7
          omega
        rw [ite_eq_right hk7, lift, bind_ok]
        simp only [hk7', decide_false, Bool.false_eq_true, ↓reduceIte]
        have hkd : dyadicToP { m := UScalar.hcast .I64 k, e := 0#i32 } = ⟨(k.val : ℤ), 0⟩ := by
          unfold dyadicToP
          have h0 : (0#i32 : Std.I32).val = 0 := by decide
          rw [usize_hcast_i64_val k (by omega), h0]
        have hp1 := point_iv_eval_spec { m := UScalar.hcast .I64 k, e := 0#i32 }
        rw [hkd] at hp1
        refine try_branch_eval_spec hp1 ?_; intro kiv _; dsimp only []
        refine try_branch_eval_spec (point_iv_eval_spec c) ?_; intro civ _; dsimp only []
        exact iv_mul_eval_spec civ kiv

private theorem horner_step_eval_spec (acc : Option Interval) (c : Option aeneas_cert.Dyadic)
    (x : Interval) :
    horner_step acc c x ⦃ o =>
      o.map ivToP = hornerStepP (acc.map ivToP) (c.map dyadicToP) (ivToP x) ⦄ := by
  unfold horner_step hornerStepP
  refine try_branch_opt_eval_spec (rfl : acc.map ivToP = acc.map ivToP) ?_
  intro a _; dsimp only []
  refine try_branch_opt_eval_spec (rfl : c.map dyadicToP = c.map dyadicToP) ?_
  intro d _; dsimp only []
  refine try_branch_eval_spec (point_iv_eval_spec d) ?_; intro div _; dsimp only []
  refine try_branch_eval_spec (iv_mul_eval_spec a x) ?_; intro prod _; dsimp only []
  exact iv_add_eval_spec prod div

private theorem deriv_horner_step_eval_spec (acc : Option Interval) (c : Option aeneas_cert.Dyadic)
    (k : Std.Usize) (x : Interval) :
    deriv_horner_step acc c k x ⦃ o =>
      o.map ivToP = derivHornerStepP (acc.map ivToP) (c.map dyadicToP) k.val (ivToP x) ⦄ := by
  unfold deriv_horner_step derivHornerStepP
  refine try_branch_opt_eval_spec (rfl : acc.map ivToP = acc.map ivToP) ?_
  intro a _; dsimp only []
  refine try_branch_opt_eval_spec (rfl : c.map dyadicToP = c.map dyadicToP) ?_
  intro d _; dsimp only []
  refine try_branch_eval_spec (scaled_deriv_coeff_eval_spec d k) ?_; intro sc _; dsimp only []
  refine try_branch_eval_spec (iv_mul_eval_spec a x) ?_; intro prod _; dsimp only []
  exact iv_add_eval_spec prod sc

private theorem step_horner_eval_spec (acc : Option Interval)
    (coeffs : Array aeneas_cert.Dyadic 8#usize) (deg k : Std.Usize) (x : Interval) :
    step_horner acc coeffs deg k x ⦃ o =>
      o.map ivToP = stepHornerP (acc.map ivToP) (coeffsToP coeffs) deg.val k.val (ivToP x) ⦄ := by
  unfold step_horner stepHornerP
  by_cases hgt : deg > k
  · have hgt' : deg.val > k.val := by simpa using hgt
    rw [ite_eq_left hgt, ite_eq_left hgt']
    refine WP.spec_bind (get_coeff_eval_spec coeffs k) ?_
    intro oc hoc
    have hs := horner_step_eval_spec acc oc x
    rwa [hoc] at hs
  · have hgt' : ¬ (deg.val > k.val) := by simpa using hgt
    simp [hgt, hgt']

private theorem step_deriv_horner_eval_spec (acc : Option Interval)
    (coeffs : Array aeneas_cert.Dyadic 8#usize) (deg k : Std.Usize) (x : Interval) :
    step_deriv_horner acc coeffs deg k x ⦃ o =>
      o.map ivToP =
        stepDerivHornerP (acc.map ivToP) (coeffsToP coeffs) deg.val k.val (ivToP x) ⦄ := by
  unfold step_deriv_horner stepDerivHornerP
  by_cases hgt : deg > k
  · have hgt' : deg.val > k.val := by simpa using hgt
    rw [ite_eq_left hgt, ite_eq_left hgt']
    refine WP.spec_bind (get_coeff_eval_spec coeffs k) ?_
    intro oc hoc
    have hs := deriv_horner_step_eval_spec acc oc k x
    rwa [hoc] at hs
  · have hgt' : ¬ (deg.val > k.val) := by simpa using hgt
    simp [hgt, hgt']

private theorem poly_eval_iv_eval_spec
    (coeffs : Array aeneas_cert.Dyadic 8#usize) (deg : Std.Usize) (x : Interval) :
    poly_eval_iv coeffs deg x ⦃ o =>
      o.map ivToP = polyEvalIvP (coeffsToP coeffs) deg.val (ivToP x) ⦄ := by
  unfold poly_eval_iv polyEvalIvP
  by_cases hgt : deg > MAX_POLY_DEGREE
  · have hgt' : deg.val > 7 := by
      have hm : MAX_POLY_DEGREE.val = 7 := by unfold MAX_POLY_DEGREE; decide
      have : MAX_POLY_DEGREE.val < deg.val := by simpa [gt_iff_lt] using hgt
      omega
    simp [hgt, hgt']
  · have hgt' : ¬ (deg.val > 7) := by
      have hm : MAX_POLY_DEGREE.val = 7 := by unfold MAX_POLY_DEGREE; decide
      have : ¬ (MAX_POLY_DEGREE.val < deg.val) := by simpa [gt_iff_lt] using hgt
      omega
    rw [ite_eq_right hgt, ite_eq_right hgt']
    refine try_branch_eval_spec (f := id) (by simpa [Option.map_id] using iv_is_valid_eval_spec x) ?_
    intro b _; dsimp only []
    cases b with
    | false => simp
    | true =>
      simp only [↓reduceIte]
      refine try_branch_eval_spec (get_coeff_eval_spec coeffs deg) ?_; intro c _; dsimp only []
      refine try_branch_eval_spec (point_iv_eval_spec c) ?_; intro acc0 _; dsimp only []
      refine WP.spec_bind (step_horner_eval_spec (some acc0) coeffs deg 6#usize x) ?_; intro a6 ha6
      refine WP.spec_bind (step_horner_eval_spec a6 coeffs deg 5#usize x) ?_; intro a5 ha5
      refine WP.spec_bind (step_horner_eval_spec a5 coeffs deg 4#usize x) ?_; intro a4 ha4
      refine WP.spec_bind (step_horner_eval_spec a4 coeffs deg 3#usize x) ?_; intro a3 ha3
      refine WP.spec_bind (step_horner_eval_spec a3 coeffs deg 2#usize x) ?_; intro a2 ha2
      refine WP.spec_bind (step_horner_eval_spec a2 coeffs deg 1#usize x) ?_; intro a1 ha1
      refine WP.spec_mono (step_horner_eval_spec a1 coeffs deg 0#usize x) ?_; intro a0 ha0
      have h6 : (6#usize : Std.Usize).val = 6 := by decide
      have h5 : (5#usize : Std.Usize).val = 5 := by decide
      have h4 : (4#usize : Std.Usize).val = 4 := by decide
      have h3 : (3#usize : Std.Usize).val = 3 := by decide
      have h2 : (2#usize : Std.Usize).val = 2 := by decide
      have h1 : (1#usize : Std.Usize).val = 1 := by decide
      have h0 : (0#usize : Std.Usize).val = 0 := by decide
      rw [ha0, ha1, ha2, ha3, ha4, ha5, ha6, h6, h5, h4, h3, h2, h1, h0]
      rfl

private theorem poly_deriv_eval_iv_eval_spec
    (coeffs : Array aeneas_cert.Dyadic 8#usize) (deg : Std.Usize) (x : Interval) :
    poly_deriv_eval_iv coeffs deg x ⦃ o =>
      o.map ivToP = polyDerivEvalIvP (coeffsToP coeffs) deg.val (ivToP x) ⦄ := by
  unfold poly_deriv_eval_iv polyDerivEvalIvP
  by_cases hgt : deg > MAX_POLY_DEGREE
  · have hgt' : deg.val > 7 := by
      have hm : MAX_POLY_DEGREE.val = 7 := by unfold MAX_POLY_DEGREE; decide
      have : MAX_POLY_DEGREE.val < deg.val := by simpa [gt_iff_lt] using hgt
      omega
    simp [hgt, hgt']
  · have hgt' : ¬ (deg.val > 7) := by
      have hm : MAX_POLY_DEGREE.val = 7 := by unfold MAX_POLY_DEGREE; decide
      have : ¬ (MAX_POLY_DEGREE.val < deg.val) := by simpa [gt_iff_lt] using hgt
      omega
    rw [ite_eq_right hgt, ite_eq_right hgt']
    refine try_branch_eval_spec (f := id) (by simpa [Option.map_id] using iv_is_valid_eval_spec x) ?_
    intro b _; dsimp only []
    cases b with
    | false => simp
    | true =>
      simp only [↓reduceIte]
      have h0 : (0#usize : Std.Usize).val = 0 := by decide
      have hc0 := get_coeff_eval_spec coeffs 0#usize; rw [h0] at hc0
      refine try_branch_eval_spec hc0 ?_; intro c0 _; dsimp only []
      refine try_branch_eval_spec (point_iv_eval_spec c0) ?_; intro _ _; dsimp only []
      by_cases hd0 : deg = 0#usize
      · have hd0' : deg.val = 0 := by simp [hd0]
        rw [ite_eq_left hd0, ite_eq_left hd0']
        have hz : dyadicToP { m := 0#i64, e := 0#i32 } = ⟨0, 0⟩ := by unfold dyadicToP; decide
        simpa [hz] using point_iv_eval_spec { m := 0#i64, e := 0#i32 }
      · have hd0' : deg.val ≠ 0 := by
          intro h; apply hd0; exact UScalar.eq_of_val_eq (h.trans h0.symm)
        rw [ite_eq_right hd0, ite_eq_right hd0']
        refine try_branch_eval_spec (get_coeff_eval_spec coeffs deg) ?_; intro cd _; dsimp only []
        refine try_branch_eval_spec (scaled_deriv_coeff_eval_spec cd deg) ?_; intro acc0 _; dsimp only []
        refine WP.spec_bind (step_deriv_horner_eval_spec (some acc0) coeffs deg 6#usize x) ?_; intro a6 ha6
        refine WP.spec_bind (step_deriv_horner_eval_spec a6 coeffs deg 5#usize x) ?_; intro a5 ha5
        refine WP.spec_bind (step_deriv_horner_eval_spec a5 coeffs deg 4#usize x) ?_; intro a4 ha4
        refine WP.spec_bind (step_deriv_horner_eval_spec a4 coeffs deg 3#usize x) ?_; intro a3 ha3
        refine WP.spec_bind (step_deriv_horner_eval_spec a3 coeffs deg 2#usize x) ?_; intro a2 ha2
        refine WP.spec_mono (step_deriv_horner_eval_spec a2 coeffs deg 1#usize x) ?_; intro a1 ha1
        have h6 : (6#usize : Std.Usize).val = 6 := by decide
        have h5 : (5#usize : Std.Usize).val = 5 := by decide
        have h4 : (4#usize : Std.Usize).val = 4 := by decide
        have h3 : (3#usize : Std.Usize).val = 3 := by decide
        have h2 : (2#usize : Std.Usize).val = 2 := by decide
        have h1 : (1#usize : Std.Usize).val = 1 := by decide
        rw [ha1, ha2, ha3, ha4, ha5, ha6, h6, h5, h4, h3, h2, h1]
        rfl

private theorem check_ivt_root_eval_spec
    (coeffs : Array aeneas_cert.Dyadic 8#usize) (deg : Std.Usize) (a b : aeneas_cert.Dyadic) :
    check_ivt_root coeffs deg a b ⦃ o =>
      o = checkIvtRootP (coeffsToP coeffs) deg.val (dyadicToP a) (dyadicToP b) ⦄ := by
  have h : check_ivt_root coeffs deg a b ⦃ o =>
      o.map id = checkIvtRootP (coeffsToP coeffs) deg.val (dyadicToP a) (dyadicToP b) ⦄ := by
    unfold check_ivt_root checkIvtRootP
    by_cases hgt : deg > MAX_POLY_DEGREE
    · have hgt' : deg.val > 7 := by
        have hm : MAX_POLY_DEGREE.val = 7 := by unfold MAX_POLY_DEGREE; decide
        have : MAX_POLY_DEGREE.val < deg.val := by simpa [gt_iff_lt] using hgt
        omega
      simp [hgt, hgt']
    · have hgt' : ¬ (deg.val > 7) := by
        have hm : MAX_POLY_DEGREE.val = 7 := by unfold MAX_POLY_DEGREE; decide
        have : ¬ (MAX_POLY_DEGREE.val < deg.val) := by simpa [gt_iff_lt] using hgt
        omega
      rw [ite_eq_right hgt, ite_eq_right hgt']
      refine try_branch_eval_spec (point_iv_eval_spec a) ?_; intro aIv _; dsimp only []
      refine try_branch_eval_spec (point_iv_eval_spec b) ?_; intro bIv _; dsimp only []
      refine try_branch_eval_spec (dyadic_cmp_eval_spec a b) ?_; intro cmpAb _; dsimp only []
      by_cases hge : cmpAb >= 0#i8
      · have hge' : cmpAb.val ≥ 0 := by simpa [ge_iff_le] using hge
        simp [hge, hge']
      · have hge' : ¬ (cmpAb.val ≥ 0) := by simpa [ge_iff_le] using hge
        rw [ite_eq_right hge, ite_eq_right hge']
        refine try_branch_eval_spec (poly_eval_iv_eval_spec coeffs deg aIv) ?_; intro fa _; dsimp only []
        refine try_branch_eval_spec (poly_eval_iv_eval_spec coeffs deg bIv) ?_; intro fb _; dsimp only []
        dsimp only [ivToP]
        have hz : dyadicToP { m := 0#i64, e := 0#i32 } = ⟨0, 0⟩ := by unfold dyadicToP; decide
        have hc1 := dyadic_cmp_eval_spec fa.lo { m := 0#i64, e := 0#i32 }; rw [hz] at hc1
        refine try_branch_eval_spec hc1 ?_; intro faLo _; dsimp only []
        have hc2 := dyadic_cmp_eval_spec fa.hi { m := 0#i64, e := 0#i32 }; rw [hz] at hc2
        refine try_branch_eval_spec hc2 ?_; intro faHi _; dsimp only []
        have hc3 := dyadic_cmp_eval_spec fb.lo { m := 0#i64, e := 0#i32 }; rw [hz] at hc3
        refine try_branch_eval_spec hc3 ?_; intro fbLo _; dsimp only []
        have hc4 := dyadic_cmp_eval_spec fb.hi { m := 0#i64, e := 0#i32 }; rw [hz] at hc4
        refine try_branch_eval_spec hc4 ?_; intro fbHi _; dsimp only []
        by_cases h1 : faHi < 0#i8
        · have h1' : faHi.val < 0 := by simpa using h1
          rw [ite_eq_left h1]
          by_cases h2 : fbLo > 0#i8
          · have h2' : fbLo.val > 0 := by simpa using h2
            simp [h2, h1', h2']
          · have h2' : ¬ (fbLo.val > 0) := by simpa using h2
            rw [ite_eq_right h2]
            by_cases h3 : faLo > 0#i8
            · have h3' : faLo.val > 0 := by simpa using h3
              rw [ite_eq_left h3]; simp only [WP.spec_ok, Option.map_some, id_eq, h1', h2', h3',
                decide_true, decide_false, Bool.and_false, Bool.false_or, Bool.true_and]
              congr 1
            · have h3' : ¬ (faLo.val > 0) := by simpa using h3
              simp [h3, h1', h2', h3']
        · have h1' : ¬ (faHi.val < 0) := by simpa using h1
          rw [ite_eq_right h1]
          by_cases h3 : faLo > 0#i8
          · have h3' : faLo.val > 0 := by simpa using h3
            rw [ite_eq_left h3]; simp only [WP.spec_ok, Option.map_some, id_eq, h1', h3',
              decide_true, decide_false, Bool.false_and, Bool.false_or, Bool.true_and]
            congr 1
          · have h3' : ¬ (faLo.val > 0) := by simpa using h3
            simp [h3, h1', h3']
  simpa [Option.map_id] using h

private theorem check_krawczyk_root_eval_spec
    (coeffs : Array aeneas_cert.Dyadic 8#usize) (deg : Std.Usize)
    (x_box : Interval) (y_pt precond_m : aeneas_cert.Dyadic) :
    check_krawczyk_root coeffs deg x_box y_pt precond_m ⦃ o =>
      o = checkKrawczykRootP (coeffsToP coeffs) deg.val
            (ivToP x_box) (dyadicToP y_pt) (dyadicToP precond_m) ⦄ := by
  have h : check_krawczyk_root coeffs deg x_box y_pt precond_m ⦃ o =>
      o.map id = checkKrawczykRootP (coeffsToP coeffs) deg.val
            (ivToP x_box) (dyadicToP y_pt) (dyadicToP precond_m) ⦄ := by
    unfold check_krawczyk_root checkKrawczykRootP
    by_cases hgt : deg > MAX_POLY_DEGREE
    · have hgt' : deg.val > 7 := by
        have hm : MAX_POLY_DEGREE.val = 7 := by unfold MAX_POLY_DEGREE; decide
        have : MAX_POLY_DEGREE.val < deg.val := by simpa [gt_iff_lt] using hgt
        omega
      simp [hgt, hgt']
    · have hgt' : ¬ (deg.val > 7) := by
        have hm : MAX_POLY_DEGREE.val = 7 := by unfold MAX_POLY_DEGREE; decide
        have : ¬ (MAX_POLY_DEGREE.val < deg.val) := by simpa [gt_iff_lt] using hgt
        omega
      rw [ite_eq_right hgt, ite_eq_right hgt']
      refine try_branch_eval_spec (f := id)
        (by simpa [Option.map_id] using iv_is_valid_eval_spec x_box) ?_
      intro bValid _; dsimp only []
      cases bValid with
      | false => simp
      | true =>
        simp only [↓reduceIte]
        refine try_branch_eval_spec (point_iv_eval_spec y_pt) ?_; intro yIv _; dsimp only []
        refine try_branch_eval_spec (point_iv_eval_spec precond_m) ?_; intro mIv _; dsimp only []
        by_cases hm0 : precond_m.m = 0#i64
        · have hm0' : (dyadicToP precond_m).m = 0 := by unfold dyadicToP; simp [hm0]
          simp [hm0, hm0']
        · have hm0' : (dyadicToP precond_m).m ≠ 0 := by
            unfold dyadicToP; dsimp only []
            intro h; apply hm0
            have hz : (0#i64 : Std.I64).val = 0 := by decide
            exact IScalar.eq_of_val_eq (h.trans hz.symm)
          rw [ite_eq_right hm0, ite_eq_right hm0']
          refine try_branch_eval_spec (f := id)
            (by simpa [Option.map_id] using iv_contains_eval_spec x_box yIv) ?_
          intro hyIn _; dsimp only []
          cases hyIn with
          | false => simp
          | true =>
            simp only [↓reduceIte]
            refine try_branch_eval_spec (poly_deriv_eval_iv_eval_spec coeffs deg x_box) ?_
            intro dfX _; dsimp only []
            refine try_branch_eval_spec (f := id)
              (by simpa [Option.map_id] using iv_contains_zero_eval_spec dfX) ?_
            intro dfHas0 _; dsimp only []
            cases dfHas0 with
            | true => simp
            | false =>
              simp only [Bool.false_eq_true, ↓reduceIte]
              refine try_branch_eval_spec (poly_eval_iv_eval_spec coeffs deg yIv) ?_
              intro fY _; dsimp only []
              refine try_branch_eval_spec (iv_div_eval_spec fY mIv) ?_; intro fyOverM _; dsimp only []
              refine try_branch_eval_spec (iv_sub_eval_spec yIv fyOverM) ?_; intro newtonPt _; dsimp only []
              refine try_branch_eval_spec (iv_div_eval_spec dfX mIv) ?_; intro dfOverM _; dsimp only []
              have h1 : dyadicToP { m := 1#i64, e := 0#i32 } = ⟨1, 0⟩ := by unfold dyadicToP; decide
              have hp1 := point_iv_eval_spec { m := 1#i64, e := 0#i32 }; rw [h1] at hp1
              refine try_branch_eval_spec hp1 ?_; intro oneIv _; dsimp only []
              refine try_branch_eval_spec (iv_sub_eval_spec oneIv dfOverM) ?_; intro slope _; dsimp only []
              refine try_branch_eval_spec (iv_sub_eval_spec x_box yIv) ?_; intro xMinusY _; dsimp only []
              refine try_branch_eval_spec (iv_mul_eval_spec slope xMinusY) ?_; intro corr _; dsimp only []
              refine try_branch_eval_spec (iv_add_eval_spec newtonPt corr) ?_; intro krawczyk _; dsimp only []
              simpa [Option.map_id] using iv_contains_eval_spec x_box krawczyk
  simpa [Option.map_id] using h

/-! ### 9C. Constructive Witnesses (Kernel-Checked Reduction) -/

/-- Zero dyadic constant `{ m := 0, e := 0 }`. -/
def d0 : aeneas_cert.Dyadic := { m := 0#i64, e := 0#i32 }

/-- Polynomial coefficient array for `p(x) = x^2 - 2` (degree 2). -/
def coeffsSqrt2 : Array aeneas_cert.Dyadic 8#usize :=
  Array.make 8#usize
    [{ m := (-2)#i64, e := 0#i32 }, d0, { m := 1#i64, e := 0#i32 },
     d0, d0, d0, d0, d0]

/-- Polynomial coefficient array for `p(x) = x - 1` (degree 1). -/
def coeffsXSub1 : Array aeneas_cert.Dyadic 8#usize :=
  Array.make 8#usize
    [{ m := (-1)#i64, e := 0#i32 }, { m := 1#i64, e := 0#i32 },
     d0, d0, d0, d0, d0, d0]

/-- Coefficient array for `x^2 - 2` with an out-of-range exponent `e = 61` in trailing slot `3`. -/
def coeffsSqrt2TrailingInvalid : Array aeneas_cert.Dyadic 8#usize :=
  Array.make 8#usize
    [{ m := (-2)#i64, e := 0#i32 }, d0, { m := 1#i64, e := 0#i32 },
     { m := 1#i64, e := 61#i32 }, d0, d0, d0, d0]

private theorem coeffsToP_sqrt2 :
    coeffsToP coeffsSqrt2 =
      [⟨-2, 0⟩, ⟨0, 0⟩, ⟨1, 0⟩, ⟨0, 0⟩, ⟨0, 0⟩, ⟨0, 0⟩, ⟨0, 0⟩, ⟨0, 0⟩] := by
  unfold coeffsToP coeffsSqrt2 d0 dyadicToP; decide

private theorem coeffsToP_xSub1 :
    coeffsToP coeffsXSub1 =
      [⟨-1, 0⟩, ⟨1, 0⟩, ⟨0, 0⟩, ⟨0, 0⟩, ⟨0, 0⟩, ⟨0, 0⟩, ⟨0, 0⟩, ⟨0, 0⟩] := by
  unfold coeffsToP coeffsXSub1 d0 dyadicToP; decide

private theorem coeffsToP_sqrt2TrailingInvalid :
    coeffsToP coeffsSqrt2TrailingInvalid =
      [⟨-2, 0⟩, ⟨0, 0⟩, ⟨1, 0⟩, ⟨1, 61⟩, ⟨0, 0⟩, ⟨0, 0⟩, ⟨0, 0⟩, ⟨0, 0⟩] := by
  unfold coeffsToP coeffsSqrt2TrailingInvalid d0 dyadicToP; decide

private theorem dyadic_toReal_const (m : Std.I64) (e : Std.I32) (mv ev : ℤ)
    (hm : m.val = mv) (he : e.val = ev) :
    ({ m := m, e := e } : aeneas_cert.Dyadic).toReal =
      (((mv : ℚ) * (2 : ℚ) ^ ev : ℚ) : ℝ) := by
  unfold aeneas_cert.Dyadic.toReal aeneas_cert.Dyadic.toRat
  rw [hm, he]

private theorem polyOfCoeffs_sqrt2_eq :
    polyOfCoeffs coeffsSqrt2 2 = Polynomial.X ^ 2 - Polynomial.C (2 : ℝ) := by
  unfold polyOfCoeffs
  rw [Finset.sum_range_succ, Finset.sum_range_succ, Finset.sum_range_succ, Finset.sum_range_zero]
  simp only [show (0 : ℕ) < 8 by omega, show (1 : ℕ) < 8 by omega,
    show (2 : ℕ) < 8 by omega, ↓reduceDIte, zero_add, pow_zero, pow_one, mul_one]
  have hc0 : coeffsSqrt2.val[0]'(by rw [coeffsSqrt2.property]; decide) = { m := (-2)#i64, e := 0#i32 } := rfl
  have hc1 : coeffsSqrt2.val[1]'(by rw [coeffsSqrt2.property]; decide) = d0 := rfl
  have hc2 : coeffsSqrt2.val[2]'(by rw [coeffsSqrt2.property]; decide) = { m := 1#i64, e := 0#i32 } := rfl
  rw [hc0, hc1, hc2]
  have hm2 : ({ m := (-2)#i64, e := 0#i32 } : aeneas_cert.Dyadic).toReal = -2 := by
    rw [dyadic_toReal_const _ _ (-2) 0 (by decide) (by decide)]; norm_num
  have h0 : d0.toReal = 0 := by
    unfold d0; rw [dyadic_toReal_const _ _ 0 0 (by decide) (by decide)]; norm_num
  have h1 : ({ m := 1#i64, e := 0#i32 } : aeneas_cert.Dyadic).toReal = 1 := by
    rw [dyadic_toReal_const _ _ 1 0 (by decide) (by decide)]; norm_num
  rw [hm2, h0, h1]
  simp only [map_neg, map_zero, map_one, zero_mul, add_zero, one_mul]
  ring

private theorem polyOfCoeffs_xSub1_eq :
    polyOfCoeffs coeffsXSub1 1 = Polynomial.X - Polynomial.C (1 : ℝ) := by
  unfold polyOfCoeffs
  rw [Finset.sum_range_succ, Finset.sum_range_succ, Finset.sum_range_zero]
  simp only [show (0 : ℕ) < 8 by omega, show (1 : ℕ) < 8 by omega,
    ↓reduceDIte, zero_add, pow_zero, pow_one, mul_one]
  have hc0 : coeffsXSub1.val[0]'(by rw [coeffsXSub1.property]; decide) = { m := (-1)#i64, e := 0#i32 } := rfl
  have hc1 : coeffsXSub1.val[1]'(by rw [coeffsXSub1.property]; decide) = { m := 1#i64, e := 0#i32 } := rfl
  rw [hc0, hc1]
  have hm1 : ({ m := (-1)#i64, e := 0#i32 } : aeneas_cert.Dyadic).toReal = -1 := by
    rw [dyadic_toReal_const _ _ (-1) 0 (by decide) (by decide)]; norm_num
  have h1 : ({ m := 1#i64, e := 0#i32 } : aeneas_cert.Dyadic).toReal = 1 := by
    rw [dyadic_toReal_const _ _ 1 0 (by decide) (by decide)]; norm_num
  rw [hm1, h1]
  simp only [map_neg, map_one, one_mul]
  ring

private theorem sqrt2_lo_toReal :
    ({ m := 1482687#i64, e := (-20)#i32 } : aeneas_cert.Dyadic).toReal = (1482687 : ℝ) / 2 ^ 20 := by
  rw [dyadic_toReal_const _ _ 1482687 (-20) (by decide) (by decide)]
  norm_num

private theorem sqrt2_hi_toReal :
    ({ m := 1483735#i64, e := (-20)#i32 } : aeneas_cert.Dyadic).toReal = (1483735 : ℝ) / 2 ^ 20 := by
  rw [dyadic_toReal_const _ _ 1483735 (-20) (by decide) (by decide)]
  norm_num

/-- Constructive Witness 1 (Certificate Evaluation): `check_ivt_root` accepts `p(x) = x^2 - 2`
    on the tight dyadic bracket `[1_482_687 / 2^20, 1_483_735 / 2^20]`. -/
theorem witness_ivt_sqrt2_cert :
    check_ivt_root coeffsSqrt2 2#usize
      { m := 1482687#i64, e := (-20)#i32 }
      { m := 1483735#i64, e := (-20)#i32 } = ok (some true) := by
  refine eq_ok_of_spec_eq (WP.spec_mono (check_ivt_root_eval_spec _ _ _ _) ?_)
  intro o ho
  have hdeg : (2#usize : Std.Usize).val = 2 := by decide
  have ha : dyadicToP { m := 1482687#i64, e := (-20)#i32 } = ⟨1482687, -20⟩ := by
    unfold dyadicToP; decide
  have hb : dyadicToP { m := 1483735#i64, e := (-20)#i32 } = ⟨1483735, -20⟩ := by
    unfold dyadicToP; decide
  rw [ho, coeffsToP_sqrt2, hdeg, ha, hb]
  decide

/-- Constructive Witness 1 (End-to-End `ℝ` Root): From `witness_ivt_sqrt2_cert` and
    `check_ivt_root_sound`, there exists `r : ℝ` in `(1_482_687 / 2^20, 1_483_735 / 2^20)`
    satisfying `r ^ 2 - 2 = 0`. -/
theorem witness_ivt_sqrt2_root :
    ∃ r : ℝ, (1482687 : ℝ) / 2 ^ 20 < r ∧ r < (1483735 : ℝ) / 2 ^ 20 ∧ r ^ 2 - 2 = 0 := by
  have hsound := check_ivt_root_sound coeffsSqrt2 2#usize
    { m := 1482687#i64, e := (-20)#i32 } { m := 1483735#i64, e := (-20)#i32 }
    witness_ivt_sqrt2_cert
  rcases hsound with ⟨_, r, hlo, hhi, hroot⟩
  have hdeg : (2#usize : Std.Usize).val = 2 := by decide
  rw [sqrt2_lo_toReal] at hlo
  rw [sqrt2_hi_toReal] at hhi
  rw [hdeg, polyOfCoeffs_sqrt2_eq] at hroot
  simp only [Polynomial.eval_sub, Polynomial.eval_pow, Polynomial.eval_X, Polynomial.eval_C] at hroot
  exact ⟨r, hlo, hhi, hroot⟩

/-- Constructive Witness 2a (Certificate Evaluation): `check_krawczyk_root` accepts
    `p(x) = x^2 - 2` on `[1_482_687 / 2^20, 1_483_735 / 2^20]` with midpoint `1_483_211 / 2^20`
    and preconditioner `2_966_422 / 2^20`. -/
theorem witness_krawczyk_sqrt2_cert :
    check_krawczyk_root coeffsSqrt2 2#usize
      { lo := { m := 1482687#i64, e := (-20)#i32 }, hi := { m := 1483735#i64, e := (-20)#i32 } }
      { m := 1483211#i64, e := (-20)#i32 }
      { m := 2966422#i64, e := (-20)#i32 } = ok (some true) := by
  refine eq_ok_of_spec_eq (WP.spec_mono (check_krawczyk_root_eval_spec _ _ _ _ _) ?_)
  intro o ho
  have hdeg : (2#usize : Std.Usize).val = 2 := by decide
  have hbox : ivToP { lo := { m := 1482687#i64, e := (-20)#i32 },
                      hi := { m := 1483735#i64, e := (-20)#i32 } } =
      ⟨⟨1482687, -20⟩, ⟨1483735, -20⟩⟩ := by
    unfold ivToP dyadicToP; decide
  have hy : dyadicToP { m := 1483211#i64, e := (-20)#i32 } = ⟨1483211, -20⟩ := by
    unfold dyadicToP; decide
  have hm : dyadicToP { m := 2966422#i64, e := (-20)#i32 } = ⟨2966422, -20⟩ := by
    unfold dyadicToP; decide
  rw [ho, coeffsToP_sqrt2, hdeg, hbox, hy, hm]
  decide

/-- Constructive Witness 2a (End-to-End Unique Simple `ℝ` Root): From
    `witness_krawczyk_sqrt2_cert` and `check_krawczyk_root_sound`, there is a unique real root
    `r` of `r ^ 2 - 2 = 0` in `[1_482_687 / 2^20, 1_483_735 / 2^20]`, and `2 * r ≠ 0`. -/
theorem witness_krawczyk_sqrt2_root :
    ∃! r : ℝ, (1482687 : ℝ) / 2 ^ 20 ≤ r ∧ r ≤ (1483735 : ℝ) / 2 ^ 20 ∧
      r ^ 2 - 2 = 0 ∧ 2 * r ≠ 0 := by
  have hsound := check_krawczyk_root_sound coeffsSqrt2 2#usize
    { lo := { m := 1482687#i64, e := (-20)#i32 }, hi := { m := 1483735#i64, e := (-20)#i32 } }
    { m := 1483211#i64, e := (-20)#i32 }
    { m := 2966422#i64, e := (-20)#i32 }
    witness_krawczyk_sqrt2_cert
  rcases hsound with ⟨_, r, ⟨hlo, hhi, hroot, hderiv⟩, huniq⟩
  have hdeg : (2#usize : Std.Usize).val = 2 := by decide
  have heval : ∀ x : ℝ, (polyOfCoeffs coeffsSqrt2 (2#usize : Std.Usize).val).eval x = x ^ 2 - 2 := by
    intro x; rw [hdeg, polyOfCoeffs_sqrt2_eq]; simp
  have hdeval : ∀ x : ℝ, (polyOfCoeffs coeffsSqrt2 (2#usize : Std.Usize).val).derivative.eval x = 2 * x := by
    intro x
    rw [hdeg, polyOfCoeffs_sqrt2_eq]
    simp; norm_num
  refine ⟨r, ?_, ?_⟩
  · refine ⟨?_, ?_, ?_, ?_⟩
    · rwa [← sqrt2_lo_toReal]
    · rwa [← sqrt2_hi_toReal]
    · rwa [← heval r]
    · rwa [← hdeval r]
  · rintro r' ⟨hlo', hhi', hroot', hderiv'⟩
    exact huniq r' ⟨by rwa [sqrt2_lo_toReal], by rwa [sqrt2_hi_toReal],
      by rwa [heval r'], by rwa [hdeval r']⟩

/-- Constructive Witness 2b (Boundary Root Evaluation): `check_krawczyk_root` legitimately
    accepts the boundary root `p(x) = x - 1` on `[1, 2]` (non-strict closed-interval contract). -/
theorem witness_krawczyk_boundary_cert :
    check_krawczyk_root coeffsXSub1 1#usize
      { lo := { m := 1#i64, e := 0#i32 }, hi := { m := 2#i64, e := 0#i32 } }
      { m := 3#i64, e := (-1)#i32 }
      { m := 1#i64, e := 0#i32 } = ok (some true) := by
  refine eq_ok_of_spec_eq (WP.spec_mono (check_krawczyk_root_eval_spec _ _ _ _ _) ?_)
  intro o ho
  have hdeg : (1#usize : Std.Usize).val = 1 := by decide
  have hbox : ivToP { lo := { m := 1#i64, e := 0#i32 }, hi := { m := 2#i64, e := 0#i32 } } =
      ⟨⟨1, 0⟩, ⟨2, 0⟩⟩ := by
    unfold ivToP dyadicToP; decide
  have hy : dyadicToP { m := 3#i64, e := (-1)#i32 } = ⟨3, -1⟩ := by
    unfold dyadicToP; decide
  have hm : dyadicToP { m := 1#i64, e := 0#i32 } = ⟨1, 0⟩ := by
    unfold dyadicToP; decide
  rw [ho, coeffsToP_xSub1, hdeg, hbox, hy, hm]
  decide

/-- Constructive Witness 2b (End-to-End Boundary Unique Simple `ℝ` Root): From
    `witness_krawczyk_boundary_cert` and `check_krawczyk_root_sound`, `p(x) = x - 1` has a
    unique simple root on the closed interval `[1, 2]` (namely `r = 1` at the left endpoint). -/
theorem witness_krawczyk_boundary_root :
    ∃! r : ℝ, (1 : ℝ) ≤ r ∧ r ≤ (2 : ℝ) ∧ r - 1 = 0 ∧ (1 : ℝ) ≠ 0 := by
  have hsound := check_krawczyk_root_sound coeffsXSub1 1#usize
    { lo := { m := 1#i64, e := 0#i32 }, hi := { m := 2#i64, e := 0#i32 } }
    { m := 3#i64, e := (-1)#i32 }
    { m := 1#i64, e := 0#i32 }
    witness_krawczyk_boundary_cert
  rcases hsound with ⟨_, r, ⟨hlo, hhi, hroot, hderiv⟩, huniq⟩
  have hdeg : (1#usize : Std.Usize).val = 1 := by decide
  have h1r : ({ m := 1#i64, e := 0#i32 } : aeneas_cert.Dyadic).toReal = 1 := by
    rw [dyadic_toReal_const _ _ 1 0 (by decide) (by decide)]; norm_num
  have h2r : ({ m := 2#i64, e := 0#i32 } : aeneas_cert.Dyadic).toReal = 2 := by
    rw [dyadic_toReal_const _ _ 2 0 (by decide) (by decide)]; norm_num
  have heval : ∀ x : ℝ, (polyOfCoeffs coeffsXSub1 (1#usize : Std.Usize).val).eval x = x - 1 := by
    intro x; rw [hdeg, polyOfCoeffs_xSub1_eq]; simp
  have hdeval : ∀ x : ℝ, (polyOfCoeffs coeffsXSub1 (1#usize : Std.Usize).val).derivative.eval x = 1 := by
    intro x; rw [hdeg, polyOfCoeffs_xSub1_eq]; simp
  refine ⟨r, ?_, ?_⟩
  · exact ⟨by rwa [← h1r], by rwa [← h2r], by rwa [← heval r], by rwa [← hdeval r]⟩
  · rintro r' ⟨hlo', hhi', hroot', hderiv'⟩
    exact huniq r' ⟨by rwa [h1r], by rwa [h2r], by rwa [heval r'], by rwa [hdeval r']⟩

/-- Negative Sanity Witness 1: `check_ivt_root` rejects `x^2 - 2` on root-free `[3/2, 7/4]`. -/
theorem witness_no_root_ivt_false :
    check_ivt_root coeffsSqrt2 2#usize
      { m := 3#i64, e := (-1)#i32 }
      { m := 7#i64, e := (-2)#i32 } = ok (some false) := by
  refine eq_ok_of_spec_eq (WP.spec_mono (check_ivt_root_eval_spec _ _ _ _) ?_)
  intro o ho
  have hdeg : (2#usize : Std.Usize).val = 2 := by decide
  have ha : dyadicToP { m := 3#i64, e := (-1)#i32 } = ⟨3, -1⟩ := by unfold dyadicToP; decide
  have hb : dyadicToP { m := 7#i64, e := (-2)#i32 } = ⟨7, -2⟩ := by unfold dyadicToP; decide
  rw [ho, coeffsToP_sqrt2, hdeg, ha, hb]
  decide

/-- Negative Sanity Witness 2: `check_krawczyk_root` rejects `x^2 - 2` on root-free `[3/2, 7/4]`. -/
theorem witness_no_root_krawczyk_false :
    check_krawczyk_root coeffsSqrt2 2#usize
      { lo := { m := 3#i64, e := (-1)#i32 }, hi := { m := 7#i64, e := (-2)#i32 } }
      { m := 13#i64, e := (-3)#i32 }
      { m := 3#i64, e := 0#i32 } = ok (some false) := by
  refine eq_ok_of_spec_eq (WP.spec_mono (check_krawczyk_root_eval_spec _ _ _ _ _) ?_)
  intro o ho
  have hdeg : (2#usize : Std.Usize).val = 2 := by decide
  have hbox : ivToP { lo := { m := 3#i64, e := (-1)#i32 }, hi := { m := 7#i64, e := (-2)#i32 } } =
      ⟨⟨3, -1⟩, ⟨7, -2⟩⟩ := by unfold ivToP dyadicToP; decide
  have hy : dyadicToP { m := 13#i64, e := (-3)#i32 } = ⟨13, -3⟩ := by unfold dyadicToP; decide
  have hm : dyadicToP { m := 3#i64, e := 0#i32 } = ⟨3, 0⟩ := by unfold dyadicToP; decide
  rw [ho, coeffsToP_sqrt2, hdeg, hbox, hy, hm]
  decide

/-- Fail-Closed Sanity Witness 3: `check_krawczyk_root` returns `ok none` on zero preconditioner. -/
theorem witness_zero_precond_none :
    check_krawczyk_root coeffsSqrt2 2#usize
      { lo := { m := 1#i64, e := 0#i32 }, hi := { m := 2#i64, e := 0#i32 } }
      { m := 3#i64, e := (-1)#i32 }
      { m := 0#i64, e := 0#i32 } = ok none := by
  refine eq_ok_of_spec_eq (WP.spec_mono (check_krawczyk_root_eval_spec _ _ _ _ _) ?_)
  intro o ho
  have hdeg : (2#usize : Std.Usize).val = 2 := by decide
  have hbox : ivToP { lo := { m := 1#i64, e := 0#i32 }, hi := { m := 2#i64, e := 0#i32 } } =
      ⟨⟨1, 0⟩, ⟨2, 0⟩⟩ := by unfold ivToP dyadicToP; decide
  have hy : dyadicToP { m := 3#i64, e := (-1)#i32 } = ⟨3, -1⟩ := by unfold dyadicToP; decide
  have hm : dyadicToP { m := 0#i64, e := 0#i32 } = ⟨0, 0⟩ := by unfold dyadicToP; decide
  rw [ho, coeffsToP_sqrt2, hdeg, hbox, hy, hm]
  decide

/-- Fail-Closed Sanity Witness 4: `dyadic_neg` returns `ok none` on `I64.MIN` overflow. -/
theorem witness_dyadic_neg_i64_min_none :
    dyadic_neg { m := core.num.I64.MIN, e := 0#i32 } = ok none := by
  refine eq_ok_of_spec_eq (WP.spec_mono (dyadic_neg_eval_spec _) ?_)
  intro o ho
  have hd : dyadicToP { m := core.num.I64.MIN, e := 0#i32 } = ⟨-9223372036854775808, 0⟩ := by
    unfold dyadicToP; decide
  rw [hd] at ho
  have hnone : dyadicNegP ⟨-9223372036854775808, 0⟩ = none := by decide
  rw [hnone] at ho
  exact Option.map_eq_none_iff.mp ho

/-- Strict `0..=deg` Domain Witness 5: Trailing slot `coeffs[3]` with invalid exponent `61` is
    ignored at `deg = 2` (accepting `x^2 - 2` on `[1, 2]`) and fails closed with `ok none` at
    `deg = 3`. -/
theorem witness_trailing_slot_domain_boundary :
    check_ivt_root coeffsSqrt2TrailingInvalid 2#usize
      { m := 1#i64, e := 0#i32 } { m := 2#i64, e := 0#i32 } = ok (some true) ∧
    check_ivt_root coeffsSqrt2TrailingInvalid 3#usize
      { m := 1#i64, e := 0#i32 } { m := 2#i64, e := 0#i32 } = ok none := by
  constructor
  · refine eq_ok_of_spec_eq (WP.spec_mono (check_ivt_root_eval_spec _ _ _ _) ?_)
    intro o ho
    have hdeg : (2#usize : Std.Usize).val = 2 := by decide
    have ha : dyadicToP { m := 1#i64, e := 0#i32 } = ⟨1, 0⟩ := by unfold dyadicToP; decide
    have hb : dyadicToP { m := 2#i64, e := 0#i32 } = ⟨2, 0⟩ := by unfold dyadicToP; decide
    rw [ho, coeffsToP_sqrt2TrailingInvalid, hdeg, ha, hb]
    decide
  · refine eq_ok_of_spec_eq (WP.spec_mono (check_ivt_root_eval_spec _ _ _ _) ?_)
    intro o ho
    have hdeg : (3#usize : Std.Usize).val = 3 := by decide
    have ha : dyadicToP { m := 1#i64, e := 0#i32 } = ⟨1, 0⟩ := by unfold dyadicToP; decide
    have hb : dyadicToP { m := 2#i64, e := 0#i32 } = ⟨2, 0⟩ := by unfold dyadicToP; decide
    rw [ho, coeffsToP_sqrt2TrailingInvalid, hdeg, ha, hb]
    decide

end AeneasCertSoundness
