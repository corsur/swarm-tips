/-
Copyright (c) 2026 Swarm Tips Research. All rights reserved.
Authors: Swarm Tips Research

End-to-end formal verification of the Aeneas-extracted cross-chain match
state machine, 8-window dispute schedule, 9-outcome payoff conservation,
multi-match float pool solvency, and two-leg clock-skew dispute soundness in
`XchainCore.lean`.

## Soundness & Trusted Computing Base
- Zero `sorry`, zero `admit`, zero custom `axiom`, zero `unsafe`, zero `opaque`,
  zero `native_decide` / `bv_decide`.
- Every top-level theorem depends ONLY on standard Lean 4 axioms
  (`{propext, Classical.choice, Quot.sound}` or empty).
- Verifies the Aeneas-extracted Lean 4 model (`XchainCore.lean`) directly,
  without shadowing or duplicating the extracted state machine.
-/
import Aeneas
import XchainCore

open Aeneas Aeneas.Std Result ControlFlow Error
open xchain_core

namespace XchainCoreSoundness

/-! ## 1. Core WP, `Result`, `Option`, Checked-Arithmetic, and Scalar Cast Helpers -/

/-- Postcondition lift for `Option`-returning functions (`none` is always safe). -/
def optPost {α : Type _} (P : α → Prop) : Option α → Prop
  | none => True
  | some x => P x

@[simp] theorem optPost_none {α : Type _} {P : α → Prop} : optPost P none = True := rfl
@[simp] theorem optPost_some {α : Type _} {P : α → Prop} (x : α) : optPost P (some x) = P x := rfl

/-- Postcondition lift for Rust `Result<T, E>` (`Err` is always safe). -/
def resPost {α ε : Type _} (P : α → Prop) : core.result.Result α ε → Prop
  | core.result.Result.Ok x => P x
  | core.result.Result.Err _ => True

@[simp] theorem resPost_ok {α ε : Type _} {P : α → Prop} (x : α) :
    resPost (ε := ε) P (core.result.Result.Ok x) = P x := rfl

@[simp] theorem resPost_err {α ε : Type _} {P : α → Prop} (e : ε) :
    resPost (α := α) P (core.result.Result.Err e) = True := rfl

theorem resPost_mono {α ε : Type _} {P Q : α → Prop} (h : ∀ x, P x → Q x) :
    ∀ r, resPost (ε := ε) P r → resPost Q r
  | core.result.Result.Ok x, hx => h x hx
  | core.result.Result.Err _, _ => trivial

/-- Bidirectional postcondition lift for Rust `Result<T, E>`, tracking both `Ok` and `Err`. -/
def resPostBoth {α ε : Type _} (P : α → Prop) (E : ε → Prop) : core.result.Result α ε → Prop
  | core.result.Result.Ok x => P x
  | core.result.Result.Err e => E e

@[simp] theorem resPostBoth_ok {α ε : Type _} {P : α → Prop} {E : ε → Prop} (x : α) :
    resPostBoth P E (core.result.Result.Ok x) = P x := rfl

@[simp] theorem resPostBoth_err {α ε : Type _} {P : α → Prop} {E : ε → Prop} (e : ε) :
    resPostBoth P E (core.result.Result.Err e) = E e := rfl

@[simp] theorem from_residual_same_err (T E : Type _) (e : E) :
    core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
      T (core.convert.FromSame E) (core.result.Result.Err e) = ok (core.result.Result.Err e) := by
  simp [core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual]

@[simp] theorem from_residual_opt_none (T : Type _) :
    xchain_core.core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
      T none = ok none := rfl

theorem ok_inj {α : Type _} {x y : α} (h : (ok x : Result α) = ok y) : x = y := by
  have hspec : (ok x : Result α) ⦃ z => z = x ⦄ := by simp
  rw [h] at hspec
  exact (by simpa using hspec : y = x).symm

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

theorem ok_val_of_res_spec {α ε : Type _} {m : Result (core.result.Result α ε)}
    {v : α} {P : α → Prop}
    (hm : m ⦃ resPost P ⦄) (heq : m = ok (core.result.Result.Ok v)) : P v := by
  have h := spec_of_eq_ok hm heq
  simpa using h

theorem err_val_of_resBoth_spec {α ε : Type _} {m : Result (core.result.Result α ε)}
    {e : ε} {P : α → Prop} {E : ε → Prop}
    (hm : m ⦃ resPostBoth P E ⦄) (heq : m = ok (core.result.Result.Err e)) : E e := by
  have h := spec_of_eq_ok hm heq
  simpa using h

/-- Specification combinator for Rust `?` on `core.result.Result`. -/
theorem try_res_spec {α β ε : Type _}
    {m : Result (core.result.Result α ε)} {P : α → Prop}
    {k : core.ops.control_flow.ControlFlow (core.result.Result Never ε) α →
         Result (core.result.Result β ε)} {Q : β → Prop}
    (hm : m ⦃ resPost P ⦄)
    (hcont : ∀ x, P x → k (core.ops.control_flow.ControlFlow.Continue x) ⦃ resPost Q ⦄)
    (hbreak : ∀ e, k (core.ops.control_flow.ControlFlow.Break (core.result.Result.Err e))
        ⦃ resPost Q ⦄) :
    (Std.bind m fun r =>
      Std.bind (core.result.Result.Insts.CoreOpsTry.branch r) k)
    ⦃ resPost Q ⦄ := by
  refine WP.spec_bind hm ?_
  intro r hr
  cases r with
  | Ok x =>
    simp only [core.result.Result.Insts.CoreOpsTry.branch, bind_ok]
    exact hcont x hr
  | Err e =>
    simp only [core.result.Result.Insts.CoreOpsTry.branch, bind_ok]
    exact hbreak e

/-- Specification combinator for `Option.ok_or` followed by Rust `?` on `core.result.Result`
    (after `simp only [lift, bind_ok]`). -/
theorem try_ok_or_spec {α β ε : Type _}
    {o : Option α} {err : ε} {P : α → Prop}
    {k : core.ops.control_flow.ControlFlow (core.result.Result Never ε) α →
         Result (core.result.Result β ε)} {Q : β → Prop}
    (ho : optPost P o)
    (hcont : ∀ x, P x → k (core.ops.control_flow.ControlFlow.Continue x) ⦃ resPost Q ⦄)
    (hbreak : k (core.ops.control_flow.ControlFlow.Break (core.result.Result.Err err))
        ⦃ resPost Q ⦄) :
    (Std.bind (core.option.Option.ok_or o err) fun r =>
      Std.bind (core.result.Result.Insts.CoreOpsTry.branch r) k)
    ⦃ resPost Q ⦄ := by
  cases o with
  | none =>
    simp only [core.option.Option.ok_or, bind_ok, core.result.Result.Insts.CoreOpsTry.branch]
    exact hbreak
  | some x =>
    simp only [core.option.Option.ok_or, bind_ok, core.result.Result.Insts.CoreOpsTry.branch]
    exact hcont x ho

/-- Specification combinator for `Result (Option α)` followed by `ok_or` and `?`. -/
theorem try_m_ok_or_spec {α β ε : Type _}
    {m : Result (Option α)} {err : ε} {P : α → Prop}
    {k : core.ops.control_flow.ControlFlow (core.result.Result Never ε) α →
         Result (core.result.Result β ε)} {Q : β → Prop}
    (hm : m ⦃ optPost P ⦄)
    (hcont : ∀ x, P x → k (core.ops.control_flow.ControlFlow.Continue x) ⦃ resPost Q ⦄)
    (hbreak : k (core.ops.control_flow.ControlFlow.Break (core.result.Result.Err err))
        ⦃ resPost Q ⦄) :
    (Std.bind m fun o =>
      Std.bind (core.option.Option.ok_or o err) fun r =>
        Std.bind (core.result.Result.Insts.CoreOpsTry.branch r) k)
    ⦃ resPost Q ⦄ := by
  refine WP.spec_bind hm ?_
  intro o ho
  cases o with
  | none =>
    simp only [core.option.Option.ok_or, bind_ok, core.result.Result.Insts.CoreOpsTry.branch]
    exact hbreak
  | some x =>
    simp only [core.option.Option.ok_or, bind_ok, core.result.Result.Insts.CoreOpsTry.branch]
    exact hcont x ho

/-- Specification combinator for Rust `?` on `Option` (after `simp only [lift, bind_ok]`). -/
theorem try_opt_lift_spec {α β : Type _}
    {o : Option α} {P : α → Prop}
    {k : core.ops.control_flow.ControlFlow (Option Never) α → Result (Option β)} {Q : β → Prop}
    (ho : optPost P o)
    (hcont : ∀ x, P x → k (core.ops.control_flow.ControlFlow.Continue x) ⦃ optPost Q ⦄)
    (hbreak : k (core.ops.control_flow.ControlFlow.Break none) ⦃ optPost Q ⦄) :
    (Std.bind (xchain_core.core.option.Option.Insts.CoreOpsTry_traitTry.branch o) k)
    ⦃ optPost Q ⦄ := by
  cases o with
  | none =>
    simp only [xchain_core.core.option.Option.Insts.CoreOpsTry_traitTry.branch, bind_ok]
    exact hbreak
  | some x =>
    simp only [xchain_core.core.option.Option.Insts.CoreOpsTry_traitTry.branch, bind_ok]
    exact hcont x ho

macro "step_res " h:term : tactic =>
  `(tactic| refine try_res_spec $h ?_ (fun _ => by simp))
macro "step_ok_or " h:term : tactic =>
  `(tactic| refine try_ok_or_spec $h ?_ (by simp))
macro "step_m_ok_or " h:term : tactic =>
  `(tactic| refine try_m_ok_or_spec $h ?_ (by simp))
macro "step_opt " h:term : tactic =>
  `(tactic| refine try_opt_lift_spec $h ?_ (by simp))
macro "open_res" : tactic =>
  `(tactic| (rw [WP.spec_ok, resPost_ok]; try dsimp only))

/-! ### Checked-arithmetic, saturating-op, and scalar-cast lemmas -/

theorem uscalar_eq_of_bv {ty : UScalarTy} {a b : UScalar ty} (h : a.bv = b.bv) : a = b := by
  cases a; cases b; cases h; rfl

theorem u64_checked_add_opt (a b : Std.U64) :
    optPost (fun z : Std.U64 => z.val = a.val + b.val) (U64.checked_add a b) := by
  have h := U64.checked_add_bv_spec a b
  cases hc : U64.checked_add a b with
  | none => trivial
  | some z => rw [hc] at h; exact h.2.1

theorem u64_checked_add_some {a b : Std.U64} (h : a.val + b.val ≤ 2 ^ 64 - 1) :
    ∃ z : Std.U64, U64.checked_add a b = some z ∧ z.val = a.val + b.val := by
  have hspec := U64.checked_add_bv_spec a b
  have hmax : U64.max = 2 ^ 64 - 1 := by simp [U64.max, U64.numBits]
  cases hc : U64.checked_add a b with
  | none => rw [hc] at hspec; omega
  | some z => rw [hc] at hspec; exact ⟨z, rfl, hspec.2.1⟩

theorem u64_checked_sub_opt (a b : Std.U64) :
    optPost (fun z : Std.U64 => b.val ≤ a.val ∧ z.val = a.val - b.val) (U64.checked_sub a b) := by
  have h := U64.checked_sub_bv_spec a b
  cases hc : U64.checked_sub a b with
  | none => trivial
  | some z => rw [hc] at h; exact ⟨by omega, h.2.1⟩

theorem u64_checked_sub_some {a b : Std.U64} (h : b.val ≤ a.val) :
    ∃ z : Std.U64, U64.checked_sub a b = some z ∧ z.val = a.val - b.val := by
  have hspec := U64.checked_sub_bv_spec a b
  cases hc : U64.checked_sub a b with
  | none => rw [hc] at hspec; omega
  | some z => rw [hc] at hspec; exact ⟨z, rfl, hspec.2.1⟩

theorem u64_checked_mul_opt (a b : Std.U64) :
    optPost (fun z : Std.U64 => z.val = a.val * b.val) (U64.checked_mul a b) := by
  have h := U64.checked_mul_bv_spec a b
  cases hc : U64.checked_mul a b with
  | none => trivial
  | some z => rw [hc] at h; exact h.2.1

theorem u64_checked_div_opt (a b : Std.U64) :
    optPost (fun z : Std.U64 => b.val ≠ 0 ∧ z.val = a.val / b.val) (U64.checked_div a b) := by
  have h := U64.checked_div_bv_spec a b
  cases hc : U64.checked_div a b with
  | none => trivial
  | some z => rw [hc] at h; exact ⟨h.1, h.2.1⟩

theorem u64_checked_div_some {a b : Std.U64} (hb : b.val ≠ 0) :
    ∃ z : Std.U64, U64.checked_div a b = some z ∧ z.val = a.val / b.val := by
  have hspec := U64.checked_div_bv_spec a b
  cases hc : U64.checked_div a b with
  | none => rw [hc] at hspec; exact False.elim (hb hspec)
  | some z => rw [hc] at hspec; exact ⟨z, rfl, hspec.2.1⟩

theorem u32_checked_mul_opt (a b : Std.U32) :
    optPost (fun z : Std.U32 => z.val = a.val * b.val) (U32.checked_mul a b) := by
  have h := U32.checked_mul_bv_spec a b
  cases hc : U32.checked_mul a b with
  | none => trivial
  | some z => rw [hc] at h; exact h.2.1

theorem u128_checked_add_opt (a b : Std.U128) :
    optPost (fun z : Std.U128 => z.val = a.val + b.val) (U128.checked_add a b) := by
  have h := U128.checked_add_bv_spec a b
  cases hc : U128.checked_add a b with
  | none => trivial
  | some z => rw [hc] at h; exact h.2.1

theorem u128_checked_mul_opt (a b : Std.U128) :
    optPost (fun z : Std.U128 => z.val = a.val * b.val) (U128.checked_mul a b) := by
  have h := U128.checked_mul_bv_spec a b
  cases hc : U128.checked_mul a b with
  | none => trivial
  | some z => rw [hc] at h; exact h.2.1

theorem u128_checked_mul_some {a b : Std.U128} (h : a.val * b.val ≤ 2 ^ 128 - 1) :
    ∃ z : Std.U128, U128.checked_mul a b = some z ∧ z.val = a.val * b.val := by
  have hspec := U128.checked_mul_bv_spec a b
  have hmax : U128.max = 2 ^ 128 - 1 := by simp [U128.max, U128.numBits]
  cases hc : U128.checked_mul a b with
  | none => rw [hc] at hspec; omega
  | some z => rw [hc] at hspec; exact ⟨z, rfl, hspec.2.1⟩

theorem u128_checked_div_opt (a b : Std.U128) :
    optPost (fun z : Std.U128 => b.val ≠ 0 ∧ z.val = a.val / b.val) (U128.checked_div a b) := by
  have h := U128.checked_div_bv_spec a b
  cases hc : U128.checked_div a b with
  | none => trivial
  | some z => rw [hc] at h; exact ⟨h.1, h.2.1⟩

theorem u128_checked_div_some {a b : Std.U128} (hb : b.val ≠ 0) :
    ∃ z : Std.U128, U128.checked_div a b = some z ∧ z.val = a.val / b.val := by
  have hspec := U128.checked_div_bv_spec a b
  cases hc : U128.checked_div a b with
  | none => rw [hc] at hspec; exact False.elim (hb hspec)
  | some z => rw [hc] at hspec; exact ⟨z, rfl, hspec.2.1⟩

theorem i64_checked_add_opt (a b : Std.I64) :
    optPost (fun z : Std.I64 => z.val = a.val + b.val) (I64.checked_add a b) := by
  have h := I64.checked_add_bv_spec a b
  change match I64.checked_add a b with | some _ => _ | none => _ at h
  cases hc : I64.checked_add a b with
  | none => trivial
  | some z => rw [hc] at h; exact h.2.2.1

theorem i64_checked_add_some {a b : Std.I64}
    (hlo : -(2 ^ 63 : ℤ) ≤ a.val + b.val) (hhi : a.val + b.val ≤ 2 ^ 63 - 1) :
    ∃ z : Std.I64, I64.checked_add a b = some z ∧ z.val = a.val + b.val := by
  have h := I64.checked_add_bv_spec a b
  change match I64.checked_add a b with | some _ => _ | none => _ at h
  have hmin : I64.min = -(2 ^ 63 : ℤ) := by simp [I64.min, I64.numBits]
  have hmax : I64.max = (2 ^ 63 - 1 : ℤ) := by simp [I64.max, I64.numBits]
  cases hc : I64.checked_add a b with
  | none => rw [hc] at h; omega
  | some z => rw [hc] at h; exact ⟨z, rfl, h.2.2.1⟩

theorem i64_checked_sub_opt (a b : Std.I64) :
    optPost (fun z : Std.I64 => z.val = a.val - b.val) (I64.checked_sub a b) := by
  have h := I64.checked_sub_bv_spec a b
  change match I64.checked_sub a b with | some _ => _ | none => _ at h
  cases hc : I64.checked_sub a b with
  | none => trivial
  | some z => rw [hc] at h; exact h.2.2.1

theorem i64_checked_sub_some {a b : Std.I64}
    (hlo : -(2 ^ 63 : ℤ) ≤ a.val - b.val) (hhi : a.val - b.val ≤ 2 ^ 63 - 1) :
    ∃ z : Std.I64, I64.checked_sub a b = some z ∧ z.val = a.val - b.val := by
  have h := I64.checked_sub_bv_spec a b
  change match I64.checked_sub a b with | some _ => _ | none => _ at h
  have hmin : I64.min = -(2 ^ 63 : ℤ) := by simp [I64.min, I64.numBits]
  have hmax : I64.max = (2 ^ 63 - 1 : ℤ) := by simp [I64.max, I64.numBits]
  cases hc : I64.checked_sub a b with
  | none => rw [hc] at h; omega
  | some z => rw [hc] at h; exact ⟨z, rfl, h.2.2.1⟩

theorem i64_checked_mul_opt (a b : Std.I64) :
    optPost (fun z : Std.I64 => z.val = a.val * b.val) (I64.checked_mul a b) := by
  have h := I64.checked_mul_bv_spec a b
  change match I64.checked_mul a b with | some _ => _ | none => _ at h
  cases hc : I64.checked_mul a b with
  | none => trivial
  | some z => rw [hc] at h; exact h.2.2.1

theorem i64_checked_mul_some {a b : Std.I64}
    (hlo : -(2 ^ 63 : ℤ) ≤ a.val * b.val) (hhi : a.val * b.val ≤ 2 ^ 63 - 1) :
    ∃ z : Std.I64, I64.checked_mul a b = some z ∧ z.val = a.val * b.val := by
  have h := I64.checked_mul_bv_spec a b
  change match I64.checked_mul a b with | some _ => _ | none => _ at h
  have hmin : I64.min = -(2 ^ 63 : ℤ) := by simp [I64.min, I64.numBits]
  have hmax : I64.max = (2 ^ 63 - 1 : ℤ) := by simp [I64.max, I64.numBits]
  cases hc : I64.checked_mul a b with
  | none => rw [hc] at h; omega
  | some z => rw [hc] at h; exact ⟨z, rfl, h.2.2.1⟩

theorem i128_checked_add_opt (a b : Std.I128) :
    optPost (fun z : Std.I128 => z.val = a.val + b.val) (I128.checked_add a b) := by
  have h := I128.checked_add_bv_spec a b
  change match I128.checked_add a b with | some _ => _ | none => _ at h
  cases hc : I128.checked_add a b with
  | none => trivial
  | some z => rw [hc] at h; exact h.2.2.1

theorem i128_checked_add_some {a b : Std.I128}
    (hlo : -(2 ^ 127 : ℤ) ≤ a.val + b.val) (hhi : a.val + b.val ≤ 2 ^ 127 - 1) :
    ∃ z : Std.I128, I128.checked_add a b = some z ∧ z.val = a.val + b.val := by
  have h := I128.checked_add_bv_spec a b
  change match I128.checked_add a b with | some _ => _ | none => _ at h
  have hmin : I128.min = -(2 ^ 127 : ℤ) := by simp [I128.min, I128.numBits]
  have hmax : I128.max = (2 ^ 127 - 1 : ℤ) := by simp [I128.max, I128.numBits]
  cases hc : I128.checked_add a b with
  | none => rw [hc] at h; omega
  | some z => rw [hc] at h; exact ⟨z, rfl, h.2.2.1⟩

theorem i128_checked_mul_opt (a b : Std.I128) :
    optPost (fun z : Std.I128 => z.val = a.val * b.val) (I128.checked_mul a b) := by
  have h := I128.checked_mul_bv_spec a b
  change match I128.checked_mul a b with | some _ => _ | none => _ at h
  cases hc : I128.checked_mul a b with
  | none => trivial
  | some z => rw [hc] at h; exact h.2.2.1

theorem i128_checked_mul_some {a b : Std.I128}
    (hlo : -(2 ^ 127 : ℤ) ≤ a.val * b.val) (hhi : a.val * b.val ≤ 2 ^ 127 - 1) :
    ∃ z : Std.I128, I128.checked_mul a b = some z ∧ z.val = a.val * b.val := by
  have h := I128.checked_mul_bv_spec a b
  change match I128.checked_mul a b with | some _ => _ | none => _ at h
  have hmin : I128.min = -(2 ^ 127 : ℤ) := by simp [I128.min, I128.numBits]
  have hmax : I128.max = (2 ^ 127 - 1 : ℤ) := by simp [I128.max, I128.numBits]
  cases hc : I128.checked_mul a b with
  | none => rw [hc] at h; omega
  | some z => rw [hc] at h; exact ⟨z, rfl, h.2.2.1⟩

theorem u64_val_lt (x : Std.U64) : x.val < 2 ^ 64 := by
  have h := x.hBounds; simp [UScalarTy.numBits] at h; omega

theorem u32_val_lt (x : Std.U32) : x.val < 2 ^ 32 := by
  have h := x.hBounds; simp [UScalarTy.numBits] at h; omega

theorem u16_val_lt (x : Std.U16) : x.val < 2 ^ 16 := by
  have h := x.hBounds; simp [UScalarTy.numBits] at h; omega

theorem u8_val_lt (x : Std.U8) : x.val < 2 ^ 8 := by
  have h := x.hBounds; simp [UScalarTy.numBits] at h; omega

theorem i64_val_bounds (x : Std.I64) : -(2 ^ 63 : ℤ) ≤ x.val ∧ x.val ≤ 2 ^ 63 - 1 := by
  have h := x.hBounds; simp [IScalarTy.numBits] at h; omega

theorem i128_val_bounds (x : Std.I128) : -(2 ^ 127 : ℤ) ≤ x.val ∧ x.val ≤ 2 ^ 127 - 1 := by
  have h := x.hBounds; simp [IScalarTy.numBits] at h; omega

theorem u64_saturating_sub_val (a b : Std.U64) :
    (core.num.U64.saturating_sub a b).val = a.val - b.val := by
  have ha := u64_val_lt a
  change (BitVec.ofNat 64 (Max.max 0 (a.val - b.val))).toNat = a.val - b.val
  rw [BitVec.toNat_ofNat]
  have hlt : Max.max 0 (a.val - b.val) < 2 ^ 64 := by omega
  rw [Nat.mod_eq_of_lt hlt]
  omega

theorem u64_saturating_add_val (a b : Std.U64) :
    (core.num.U64.saturating_add a b).val = min (a.val + b.val) (2 ^ 64 - 1) := by
  have hmax : UScalar.max .U64 = 2 ^ 64 - 1 := by simp [U64.max, U64.numBits]
  change (BitVec.ofNat 64 (Min.min (UScalar.max .U64) (a.val + b.val))).toNat =
    min (a.val + b.val) (2 ^ 64 - 1)
  rw [BitVec.toNat_ofNat, hmax]
  have hlt : Min.min (2 ^ 64 - 1) (a.val + b.val) < 2 ^ 64 := by omega
  rw [Nat.mod_eq_of_lt hlt]
  omega

theorem u16_cast_u64_val (x : Std.U16) : (UScalar.cast .U64 x).val = x.val := by
  have hx := u16_val_lt x
  have hmax : UScalar.max .U64 = 2 ^ 64 - 1 := by simp [U64.max, U64.numBits]
  have hs := UScalar.cast_inBounds_spec .U64 x (by omega)
  simp only [lift, WP.spec_ok] at hs; exact hs

theorem u32_cast_u64_val (x : Std.U32) : (UScalar.cast .U64 x).val = x.val := by
  have hx := u32_val_lt x
  have hmax : UScalar.max .U64 = 2 ^ 64 - 1 := by simp [U64.max, U64.numBits]
  have hs := UScalar.cast_inBounds_spec .U64 x (by omega)
  simp only [lift, WP.spec_ok] at hs; exact hs

theorem u32_cast_u128_val (x : Std.U32) : (UScalar.cast .U128 x).val = x.val := by
  have hx := u32_val_lt x
  have hmax : UScalar.max .U128 = 2 ^ 128 - 1 := by simp [U128.max, U128.numBits]
  have hs := UScalar.cast_inBounds_spec .U128 x (by omega)
  simp only [lift, WP.spec_ok] at hs; exact hs

theorem u64_cast_u128_val (x : Std.U64) : (UScalar.cast .U128 x).val = x.val := by
  have hx := u64_val_lt x
  have hmax : UScalar.max .U128 = 2 ^ 128 - 1 := by simp [U128.max, U128.numBits]
  have hs := UScalar.cast_inBounds_spec .U128 x (by omega)
  simp only [lift, WP.spec_ok] at hs; exact hs

theorem u128_cast_u64_val (x : Std.U128) (hx : x.val ≤ 2 ^ 64 - 1) :
    (UScalar.cast .U64 x).val = x.val := by
  have hmax : UScalar.max .U64 = 2 ^ 64 - 1 := by simp [U64.max, U64.numBits]
  have hs := UScalar.cast_inBounds_spec .U64 x (by omega)
  simp only [lift, WP.spec_ok] at hs; exact hs

theorem u8_hcast_i64_val (x : Std.U8) : (UScalar.hcast .I64 x).val = (x.val : ℤ) := by
  have hx := u8_val_lt x
  have hmax : IScalar.max .I64 = 2 ^ 63 - 1 := by simp [I64.max, I64.numBits]
  have hs := UScalar.hcast_inBounds_spec .I64 x (by omega)
  simp only [lift, WP.spec_ok] at hs; exact hs

theorem u32_hcast_i64_val (x : Std.U32) : (UScalar.hcast .I64 x).val = (x.val : ℤ) := by
  have hx := u32_val_lt x
  have hmax : IScalar.max .I64 = 2 ^ 63 - 1 := by simp [I64.max, I64.numBits]
  have hs := UScalar.hcast_inBounds_spec .I64 x (by omega)
  simp only [lift, WP.spec_ok] at hs; exact hs

theorem u32_hcast_i128_val (x : Std.U32) : (UScalar.hcast .I128 x).val = (x.val : ℤ) := by
  have hx := u32_val_lt x
  have hmax : IScalar.max .I128 = 2 ^ 127 - 1 := by simp [I128.max, I128.numBits]
  have hs := UScalar.hcast_inBounds_spec .I128 x (by omega)
  simp only [lift, WP.spec_ok] at hs; exact hs

theorem i64_cast_i128_val (x : Std.I64) : (IScalar.cast .I128 x).val = x.val := by
  have hx := i64_val_bounds x
  have hmin : IScalar.min .I128 = -(2 ^ 127 : ℤ) := by simp [I128.min, I128.numBits]
  have hmax : IScalar.max .I128 = (2 ^ 127 - 1 : ℤ) := by simp [I128.max, I128.numBits]
  have hs := IScalar.cast_inBounds_spec .I128 x ⟨by omega, by omega⟩
  simp only [lift, WP.spec_ok] at hs; exact hs

theorem i64_hcast_u128_val (x : Std.I64) (hx0 : 0 ≤ x.val) :
    (IScalar.hcast .U128 x).val = x.val.toNat := by
  have hx := i64_val_bounds x
  have hmax : (UScalar.max .U128 : ℤ) = (2 ^ 128 - 1 : ℤ) := by simp [U128.max, U128.numBits]
  have hs := IScalar.hcast_inBounds_spec .U128 x ⟨hx0, by omega⟩
  simp only [lift, WP.spec_ok] at hs
  omega

/-! ## 2. Tier 1 — Bit-Flag Independence & Round-Trip Algebra -/

/-- Bit-3 helper corresponding to `MIRROR_LOCK_CLAMPED_FLAG` (`0x08`). -/
def flagIsMirrorLockClamped (flags : Std.U8) : Bool :=
  (flags &&& MIRROR_LOCK_CLAMPED_FLAG) != 0#u8

/-- Exact boolean projections of the 4 flag bits via `BitVec.getLsbD`. -/
def bitIsP1 (flags : Std.U8) : Bool := flags.bv.getLsbD 0
def bitClaimExtended (flags : Std.U8) : Bool := flags.bv.getLsbD 1
def bitLateMirror (flags : Std.U8) : Bool := flags.bv.getLsbD 2
def bitMirrorClamped (flags : Std.U8) : Bool := flags.bv.getLsbD 3

private theorem u8_and_mask_ne_zero_iff (flags : Std.U8) (k : Nat) (hk : k < 8)
    (mask : Std.U8) (hmask : mask.bv = BitVec.ofNat 8 (2 ^ k)) :
    ((flags &&& mask) != 0#u8) = flags.bv.getLsbD k := by
  have hbv : (flags &&& mask).bv = flags.bv &&& mask.bv := rfl
  have h0 : (0#u8 : Std.U8).bv = 0#8 := rfl
  have hne : ((flags &&& mask) != 0#u8) = decide ((flags &&& mask).bv ≠ (0#u8 : Std.U8).bv) := by
    cases h : (flags &&& mask == 0#u8) with
    | true =>
      have heq : flags &&& mask = 0#u8 := by simpa using h
      simp [bne, heq]
    | false =>
      have hneq : flags &&& mask ≠ 0#u8 := by simpa using h
      have hbv_neq : (flags &&& mask).bv ≠ (0#u8 : Std.U8).bv := by
        intro heq; apply hneq; exact uscalar_eq_of_bv heq
      rw [bne, h, Bool.not_false, eq_comm, decide_eq_true_iff]
      exact hbv_neq
  rw [hne, hbv, hmask, h0]
  have hall : ∀ (v : BitVec 8) (i : Fin 8),
      decide ((v &&& BitVec.ofNat 8 (2 ^ i.val)) ≠ 0#8) = v.getLsbD i.val := by
    decide
  exact hall flags.bv ⟨k, hk⟩

theorem flag_is_p1_spec (flags : Std.U8) :
    flag_is_p1 flags = ok (bitIsP1 flags) := by
  unfold flag_is_p1 bitIsP1
  simp only [lift, bind_ok]
  congr 1
  exact u8_and_mask_ne_zero_iff flags 0 (by omega) PLAYER_IS_P1_MASK
    (by unfold PLAYER_IS_P1_MASK; decide)

theorem flag_claim_extended_spec (flags : Std.U8) :
    flag_claim_extended flags = ok (bitClaimExtended flags) := by
  unfold flag_claim_extended bitClaimExtended
  simp only [lift, bind_ok]
  congr 1
  exact u8_and_mask_ne_zero_iff flags 1 (by omega) CLAIM_EXTENDED_FLAG
    (by unfold CLAIM_EXTENDED_FLAG; decide)

theorem flag_is_late_mirror_claim_spec (flags : Std.U8) :
    flag_is_late_mirror_claim flags = ok (bitLateMirror flags) := by
  unfold flag_is_late_mirror_claim bitLateMirror
  simp only [lift, bind_ok]
  congr 1
  exact u8_and_mask_ne_zero_iff flags 2 (by omega) LATE_MIRROR_CLAIM_FLAG
    (by unfold LATE_MIRROR_CLAIM_FLAG; decide)

theorem flagIsMirrorLockClamped_eq (flags : Std.U8) :
    flagIsMirrorLockClamped flags = bitMirrorClamped flags := by
  unfold flagIsMirrorLockClamped bitMirrorClamped
  exact u8_and_mask_ne_zero_iff flags 3 (by omega) MIRROR_LOCK_CLAMPED_FLAG
    (by unfold MIRROR_LOCK_CLAMPED_FLAG; decide)

/-- Round-trip of `pack_initial_flags`: sets bit 0 to `player_is_p1` and clears bits 1, 2, 3. -/
theorem pack_initial_flags_roundtrip (player_is_p1 : Bool) :
    ∃ f, pack_initial_flags player_is_p1 = ok f ∧
      flag_is_p1 f = ok player_is_p1 ∧
      flag_claim_extended f = ok false ∧
      flag_is_late_mirror_claim f = ok false ∧
      flagIsMirrorLockClamped f = false := by
  cases player_is_p1 with
  | false =>
    refine ⟨0#u8, by simp [pack_initial_flags], ?_, ?_, ?_, ?_⟩ <;>
      simp [flag_is_p1_spec, flag_claim_extended_spec, flag_is_late_mirror_claim_spec,
        flagIsMirrorLockClamped_eq, bitIsP1, bitClaimExtended, bitLateMirror, bitMirrorClamped]
  | true =>
    refine ⟨PLAYER_IS_P1_MASK, by simp [pack_initial_flags], ?_, ?_, ?_, ?_⟩ <;>
      simp [flag_is_p1_spec, flag_claim_extended_spec, flag_is_late_mirror_claim_spec,
        flagIsMirrorLockClamped_eq, bitIsP1, bitClaimExtended, bitLateMirror, bitMirrorClamped,
        PLAYER_IS_P1_MASK]

/-- Setting `CLAIM_EXTENDED_FLAG` sets bit 1 and preserves bits 0, 2, 3. -/
theorem set_claim_extended_flag_independence (flags : Std.U8) :
    ∃ f', set_claim_extended_flag flags = ok f' ∧
      flag_claim_extended f' = ok true ∧
      flag_is_p1 f' = flag_is_p1 flags ∧
      flag_is_late_mirror_claim f' = flag_is_late_mirror_claim flags ∧
      flagIsMirrorLockClamped f' = flagIsMirrorLockClamped flags := by
  refine ⟨flags ||| CLAIM_EXTENDED_FLAG, rfl, ?_, ?_, ?_, ?_⟩
  · rw [flag_claim_extended_spec]; unfold bitClaimExtended
    simp [CLAIM_EXTENDED_FLAG]
  · rw [flag_is_p1_spec, flag_is_p1_spec]; congr 1; unfold bitIsP1
    simp [CLAIM_EXTENDED_FLAG]
  · rw [flag_is_late_mirror_claim_spec, flag_is_late_mirror_claim_spec]; congr 1; unfold bitLateMirror
    simp [CLAIM_EXTENDED_FLAG]
  · rw [flagIsMirrorLockClamped_eq, flagIsMirrorLockClamped_eq]; unfold bitMirrorClamped
    simp [CLAIM_EXTENDED_FLAG]

/-- Setting `LATE_MIRROR_CLAIM_FLAG` sets bit 2 and preserves bits 0, 1, 3. -/
theorem set_late_mirror_claim_flag_independence (flags : Std.U8) :
    ∃ f', set_late_mirror_claim_flag flags = ok f' ∧
      flag_is_late_mirror_claim f' = ok true ∧
      flag_is_p1 f' = flag_is_p1 flags ∧
      flag_claim_extended f' = flag_claim_extended flags ∧
      flagIsMirrorLockClamped f' = flagIsMirrorLockClamped flags := by
  refine ⟨flags ||| LATE_MIRROR_CLAIM_FLAG, rfl, ?_, ?_, ?_, ?_⟩
  · rw [flag_is_late_mirror_claim_spec]; unfold bitLateMirror
    simp [LATE_MIRROR_CLAIM_FLAG]
  · rw [flag_is_p1_spec, flag_is_p1_spec]; congr 1; unfold bitIsP1
    simp [LATE_MIRROR_CLAIM_FLAG]
  · rw [flag_claim_extended_spec, flag_claim_extended_spec]; congr 1; unfold bitClaimExtended
    simp [LATE_MIRROR_CLAIM_FLAG]
  · rw [flagIsMirrorLockClamped_eq, flagIsMirrorLockClamped_eq]; unfold bitMirrorClamped
    simp [LATE_MIRROR_CLAIM_FLAG]

/-- Exact characterization of `clear_late_mirror_claim_flag` (`ISA-CHAIN-1`). -/
theorem clear_late_mirror_claim_flag_spec (flags : Std.U8) :
    clear_late_mirror_claim_flag flags = ok (flags &&& (~~~ LATE_MIRROR_CLAIM_FLAG)) := by
  simp [clear_late_mirror_claim_flag, lift, bind_ok]

/-- Clearing `LATE_MIRROR_CLAIM_FLAG` (`ISA-CHAIN-1`) clears bit 2 and preserves bits 0, 1, 3. -/
theorem clear_late_mirror_claim_flag_independence (flags : Std.U8) :
    ∃ f', clear_late_mirror_claim_flag flags = ok f' ∧
      flag_is_late_mirror_claim f' = ok false ∧
      flag_is_p1 f' = flag_is_p1 flags ∧
      flag_claim_extended f' = flag_claim_extended flags ∧
      flagIsMirrorLockClamped f' = flagIsMirrorLockClamped flags := by
  refine ⟨flags &&& (~~~ LATE_MIRROR_CLAIM_FLAG), clear_late_mirror_claim_flag_spec flags,
    ?_, ?_, ?_, ?_⟩
  · rw [flag_is_late_mirror_claim_spec]; unfold bitLateMirror
    simp [LATE_MIRROR_CLAIM_FLAG]
  · rw [flag_is_p1_spec, flag_is_p1_spec]; congr 1; unfold bitIsP1
    simp [LATE_MIRROR_CLAIM_FLAG]
  · rw [flag_claim_extended_spec, flag_claim_extended_spec]; congr 1; unfold bitClaimExtended
    simp [LATE_MIRROR_CLAIM_FLAG]
  · rw [flagIsMirrorLockClamped_eq, flagIsMirrorLockClamped_eq]; unfold bitMirrorClamped
    simp [LATE_MIRROR_CLAIM_FLAG]

/-- Algebraic laws for `clear_late_mirror_claim_flag` (`ISA-CHAIN-1`): idempotence,
    cancellation with `set_late_mirror_claim_flag`, and commutativity with orthogonal setters. -/
theorem clear_late_mirror_flag_laws (flags : Std.U8) :
    (Std.bind (clear_late_mirror_claim_flag flags) clear_late_mirror_claim_flag) =
      clear_late_mirror_claim_flag flags ∧
    (Std.bind (set_late_mirror_claim_flag flags) clear_late_mirror_claim_flag) =
      clear_late_mirror_claim_flag flags ∧
    (Std.bind (clear_late_mirror_claim_flag flags) set_late_mirror_claim_flag) =
      set_late_mirror_claim_flag flags ∧
    (Std.bind (clear_late_mirror_claim_flag flags) set_claim_extended_flag) =
      (Std.bind (set_claim_extended_flag flags) clear_late_mirror_claim_flag) ∧
    (Std.bind (clear_late_mirror_claim_flag flags) set_mirror_lock_clamped_flag) =
      (Std.bind (set_mirror_lock_clamped_flag flags) clear_late_mirror_claim_flag) := by
  simp only [clear_late_mirror_claim_flag_spec, set_late_mirror_claim_flag,
    set_claim_extended_flag, set_mirror_lock_clamped_flag, bind_ok]
  unfold LATE_MIRROR_CLAIM_FLAG CLAIM_EXTENDED_FLAG MIRROR_LOCK_CLAMPED_FLAG
  refine ⟨?_, ?_, ?_, ?_, ?_⟩ <;> (congr 1; apply uscalar_eq_of_bv)
  · exact (by decide : ∀ v : BitVec 8, (v &&& ~~~4#8) &&& ~~~4#8 = v &&& ~~~4#8) flags.bv
  · exact (by decide : ∀ v : BitVec 8, (v ||| 4#8) &&& ~~~4#8 = v &&& ~~~4#8) flags.bv
  · exact (by decide : ∀ v : BitVec 8, (v &&& ~~~4#8) ||| 4#8 = v ||| 4#8) flags.bv
  · exact (by decide : ∀ v : BitVec 8, (v &&& ~~~4#8) ||| 2#8 = (v ||| 2#8) &&& ~~~4#8) flags.bv
  · exact (by decide : ∀ v : BitVec 8, (v &&& ~~~4#8) ||| 8#8 = (v ||| 8#8) &&& ~~~4#8) flags.bv

/-- Setting `MIRROR_LOCK_CLAMPED_FLAG` sets bit 3 and preserves bits 0, 1, 2. -/
theorem set_mirror_lock_clamped_flag_independence (flags : Std.U8) :
    ∃ f', set_mirror_lock_clamped_flag flags = ok f' ∧
      flagIsMirrorLockClamped f' = true ∧
      flag_is_p1 f' = flag_is_p1 flags ∧
      flag_claim_extended f' = flag_claim_extended flags ∧
      flag_is_late_mirror_claim f' = flag_is_late_mirror_claim flags := by
  refine ⟨flags ||| MIRROR_LOCK_CLAMPED_FLAG, rfl, ?_, ?_, ?_, ?_⟩
  · rw [flagIsMirrorLockClamped_eq]; unfold bitMirrorClamped
    simp [MIRROR_LOCK_CLAMPED_FLAG]
  · rw [flag_is_p1_spec, flag_is_p1_spec]; congr 1; unfold bitIsP1
    simp [MIRROR_LOCK_CLAMPED_FLAG]
  · rw [flag_claim_extended_spec, flag_claim_extended_spec]; congr 1; unfold bitClaimExtended
    simp [MIRROR_LOCK_CLAMPED_FLAG]
  · rw [flag_is_late_mirror_claim_spec, flag_is_late_mirror_claim_spec]; congr 1; unfold bitLateMirror
    simp [MIRROR_LOCK_CLAMPED_FLAG]

/-- Bitwise flag setters commute pairwise and are idempotent. -/
theorem set_flags_comm_idemp (flags : Std.U8) :
    (Std.bind (set_claim_extended_flag flags) set_late_mirror_claim_flag) =
      (Std.bind (set_late_mirror_claim_flag flags) set_claim_extended_flag) ∧
    (Std.bind (set_late_mirror_claim_flag flags) set_mirror_lock_clamped_flag) =
      (Std.bind (set_mirror_lock_clamped_flag flags) set_late_mirror_claim_flag) ∧
    (Std.bind (set_claim_extended_flag flags) set_claim_extended_flag) =
      set_claim_extended_flag flags ∧
    (Std.bind (set_late_mirror_claim_flag flags) set_late_mirror_claim_flag) =
      set_late_mirror_claim_flag flags ∧
    (Std.bind (set_mirror_lock_clamped_flag flags) set_mirror_lock_clamped_flag) =
      set_mirror_lock_clamped_flag flags := by
  simp only [set_claim_extended_flag, set_late_mirror_claim_flag, set_mirror_lock_clamped_flag,
    bind_ok]
  unfold CLAIM_EXTENDED_FLAG LATE_MIRROR_CLAIM_FLAG MIRROR_LOCK_CLAMPED_FLAG
  refine ⟨?_, ?_, ?_, ?_, ?_⟩ <;> (congr 1; apply uscalar_eq_of_bv)
  · exact (by decide : ∀ v : BitVec 8, (v ||| 2#8) ||| 4#8 = (v ||| 4#8) ||| 2#8) flags.bv
  · exact (by decide : ∀ v : BitVec 8, (v ||| 4#8) ||| 8#8 = (v ||| 8#8) ||| 4#8) flags.bv
  · exact (by decide : ∀ v : BitVec 8, (v ||| 2#8) ||| 2#8 = v ||| 2#8) flags.bv
  · exact (by decide : ∀ v : BitVec 8, (v ||| 4#8) ||| 4#8 = v ||| 4#8) flags.bv
  · exact (by decide : ∀ v : BitVec 8, (v ||| 8#8) ||| 8#8 = v ||| 8#8) flags.bv

/-! ## 3. Tier 1 — Outcome Algebra, Wire Bijection, Late-Mirror Cap, & Equivocation -/

/-- Pure specification for `outcome_to_u8`. -/
def outcomeCode : XOutcomeCore → Std.U8
  | .HomogBothCorrect   => 0#u8
  | .HomogP1Correct     => 1#u8
  | .HomogP2Correct     => 2#u8
  | .BothWrong          => 3#u8
  | .HeteroP1Wins       => 4#u8
  | .HeteroP2Wins       => 5#u8
  | .TimeoutP1Wins      => 6#u8
  | .TimeoutP2Wins      => 7#u8
  | .TimeoutBothForfeit => 8#u8

/-- Pure specification for `is_timeout_outcome`. -/
def isTimeoutBool : XOutcomeCore → Bool
  | .TimeoutP1Wins | .TimeoutP2Wins | .TimeoutBothForfeit => true
  | _ => false

/-- Pure specification for `is_xleg_win_all`. -/
def isWinAllBool (o : XOutcomeCore) (local_is_p1 : Bool) : Bool :=
  match o with
  | .HeteroP1Wins | .TimeoutP1Wins => local_is_p1
  | .HeteroP2Wins | .TimeoutP2Wins => !local_is_p1
  | _ => false

/-- Pure specification for `is_xleg_lose_all`. -/
def isLoseAllBool (o : XOutcomeCore) (local_is_p1 : Bool) : Bool :=
  match o with
  | .HeteroP1Wins | .TimeoutP1Wins => !local_is_p1
  | .HeteroP2Wins | .TimeoutP2Wins => local_is_p1
  | _ => false

/-- Pure specification for `outcome_local_won`. -/
def localWonBool (o : XOutcomeCore) (local_is_p1 : Bool) : Bool :=
  match o with
  | .HomogBothCorrect => true
  | .HomogP1Correct | .HeteroP1Wins | .TimeoutP1Wins => local_is_p1
  | .HomogP2Correct | .HeteroP2Wins | .TimeoutP2Wins => !local_is_p1
  | .BothWrong | .TimeoutBothForfeit => false

/-- Pure specification for `cap_late_mirror_outcome`. -/
def capLateMirror (is_late : Bool) (o : XOutcomeCore) (local_is_p1 : Bool) : XOutcomeCore :=
  if is_late && isWinAllBool o local_is_p1 then .HomogBothCorrect else o

/-- Pure specification for `equivocation_outcome`. -/
def equivOutcome (local_is_p1 local_eq counter_eq : Bool) : XOutcomeCore :=
  if local_eq && counter_eq then .TimeoutBothForfeit
  else if local_eq then (if local_is_p1 then .TimeoutP2Wins else .TimeoutP1Wins)
  else (if local_is_p1 then .TimeoutP1Wins else .TimeoutP2Wins)

/-- Pure specification for `derive_terminal_outcome`. -/
def deriveTerminalPure (p1_guess p2_guess first_committer matchup_type : Std.U8) : XOutcomeCore :=
  if matchup_type.val > 1 ∨ p1_guess.val > 1 ∨ p2_guess.val > 1 then
    .TimeoutBothForfeit
  else if matchup_type.val = 0 then
    if p1_guess.val = 0 ∧ p2_guess.val = 0 then .HomogBothCorrect
    else if p1_guess.val = 0 then .HomogP1Correct
    else if p2_guess.val = 0 then .HomogP2Correct
    else .BothWrong
  else
    if first_committer.val ≠ 1 ∧ first_committer.val ≠ 2 then .TimeoutBothForfeit
    else if p1_guess.val ≠ 1 ∧ p2_guess.val ≠ 1 then .BothWrong
    else if p1_guess.val = p2_guess.val then
      if first_committer.val = 1 then .HeteroP1Wins else .HeteroP2Wins
    else if p1_guess.val = 1 then .HeteroP1Wins
    else .HeteroP2Wins

/-- Pure specification for `derive_claim_outcome`. -/
def deriveClaimPure (step_count p1_guess p2_guess first_committer matchup_type : Std.U8) :
    XOutcomeCore :=
  if step_count.val = 4 then
    deriveTerminalPure p1_guess p2_guess first_committer matchup_type
  else if step_count.val = 1 then
    if first_committer.val = 1 then .TimeoutP1Wins
    else if first_committer.val = 2 then .TimeoutP2Wins
    else .TimeoutBothForfeit
  else if step_count.val = 3 then
    if (p1_guess.val ≠ 255) ↔ (p2_guess.val ≠ 255) then .TimeoutBothForfeit
    else if p1_guess.val ≠ 255 then .TimeoutP1Wins
    else .TimeoutP2Wins
  else
    .TimeoutBothForfeit

theorem outcome_to_u8_spec (o : XOutcomeCore) :
    outcome_to_u8 o = ok (outcomeCode o) := by
  cases o <;> rfl

theorem is_timeout_outcome_spec (o : XOutcomeCore) :
    is_timeout_outcome o = ok (isTimeoutBool o) := by
  cases o <;> rfl

theorem is_xleg_win_all_spec (o : XOutcomeCore) (p : Bool) :
    is_xleg_win_all o p = ok (isWinAllBool o p) := by
  cases o <;> cases p <;> rfl

theorem is_xleg_lose_all_spec (o : XOutcomeCore) (p : Bool) :
    is_xleg_lose_all o p = ok (isLoseAllBool o p) := by
  cases o <;> cases p <;> rfl

theorem outcome_local_won_spec (o : XOutcomeCore) (p : Bool) :
    outcome_local_won o p = ok (localWonBool o p) := by
  cases o <;> cases p <;> rfl

/-- Left inverse: `outcome_from_u8 ∘ outcome_to_u8 = some`. -/
theorem outcome_from_to_u8 (o : XOutcomeCore) :
    ∃ b, outcome_to_u8 o = ok b ∧ b.val ≤ 8 ∧ outcome_from_u8 b = ok (some o) := by
  cases o <;> refine ⟨_, rfl, by decide, by rfl⟩

/-- `outcome_to_u8` is injective. -/
theorem outcome_to_u8_injective {o1 o2 : XOutcomeCore}
    (h : outcome_to_u8 o1 = outcome_to_u8 o2) : o1 = o2 := by
  have h' : outcomeCode o1 = outcomeCode o2 := ok_inj (by rwa [outcome_to_u8_spec, outcome_to_u8_spec] at h)
  cases o1 <;> cases o2 <;> simp [outcomeCode] at h' <;> rfl

/-- Right inverse & exact domain `{0..=8}` characterization for `outcome_from_u8`. -/
theorem outcome_to_from_u8 (b : Std.U8) :
    (b.val ≤ 8 → ∃ o, outcome_from_u8 b = ok (some o) ∧ outcome_to_u8 o = ok b) ∧
    (8 < b.val → outcome_from_u8 b = ok none) := by
  constructor
  · intro hle
    have hcases : b = 0#u8 ∨ b = 1#u8 ∨ b = 2#u8 ∨ b = 3#u8 ∨ b = 4#u8 ∨
        b = 5#u8 ∨ b = 6#u8 ∨ b = 7#u8 ∨ b = 8#u8 := by
      have hb : b.val = 0 ∨ b.val = 1 ∨ b.val = 2 ∨ b.val = 3 ∨ b.val = 4 ∨
          b.val = 5 ∨ b.val = 6 ∨ b.val = 7 ∨ b.val = 8 := by omega
      rcases hb with h | h | h | h | h | h | h | h | h <;>
        [left; (right; left); (right; right; left); (right; right; right; left);
         (right; right; right; right; left); (right; right; right; right; right; left);
         (right; right; right; right; right; right; left);
         (right; right; right; right; right; right; right; left);
         (right; right; right; right; right; right; right; right)] <;>
        (apply UScalar.eq_of_val_eq; simpa using h)
    rcases hcases with rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl <;>
      exact ⟨_, rfl, rfl⟩
  · intro hgt
    unfold outcome_from_u8
    split <;> first | rfl | (exfalso; revert hgt; decide)

/-- Exact bijection between `XOutcomeCore` and `{ b : Std.U8 // b.val ≤ 8 }`. -/
theorem outcome_u8_bijection (b : Std.U8) (o : XOutcomeCore) :
    outcome_from_u8 b = ok (some o) ↔ outcome_to_u8 o = ok b := by
  constructor
  · intro h
    by_cases hle : b.val ≤ 8
    · rcases (outcome_to_from_u8 b).1 hle with ⟨o', ho', hto⟩
      rw [h] at ho'
      have hs : some o = some o' := ok_inj ho'
      injection hs with heq
      subst heq
      exact hto
    · have hnone := (outcome_to_from_u8 b).2 (by omega)
      rw [h] at hnone
      have hcontra := ok_inj hnone
      cases hcontra
  · intro h
    rcases outcome_from_to_u8 o with ⟨b', hto, _, hfrom⟩
    rw [h] at hto
    have hb : b = b' := ok_inj hto
    subst hb
    exact hfrom

/-- Opposite-leg mirror duality & strict mutual exclusion of `WinAll` and `LoseAll`. -/
theorem win_all_lose_all_duality (o : XOutcomeCore) (p : Bool) :
    is_xleg_win_all o p = is_xleg_lose_all o (!p) ∧
    is_xleg_lose_all o p = is_xleg_win_all o (!p) ∧
    ¬ (isWinAllBool o p = true ∧ isLoseAllBool o p = true) ∧
    (isWinAllBool o p = true → localWonBool o p = true) ∧
    (isLoseAllBool o p = true → localWonBool o p = false) := by
  cases o <;> cases p <;> simp [is_xleg_win_all, is_xleg_lose_all, isWinAllBool, isLoseAllBool,
    localWonBool]

/-- Exact functional specification of `cap_late_mirror_outcome`. -/
theorem cap_late_mirror_outcome_spec (is_late : Bool) (o : XOutcomeCore) (p : Bool) :
    cap_late_mirror_outcome is_late o p = ok (capLateMirror is_late o p) := by
  unfold cap_late_mirror_outcome capLateMirror
  cases is_late with
  | false => simp
  | true =>
    simp only [↓reduceIte, Bool.true_and, is_xleg_win_all_spec, bind_ok]
    cases isWinAllBool o p <;> simp

/-- **WinAll Downgrade Guarantee:** A late-mirror claim can NEVER settle as `WinAll`!
    Any `WinAll` outcome is downgraded to `HomogBothCorrect` (`KeepStake`), while every
    non-`WinAll` outcome is preserved unchanged, and capping is idempotent. -/
theorem cap_late_mirror_outcome_no_win_all (o : XOutcomeCore) (p : Bool) :
    ∃ o', cap_late_mirror_outcome true o p = ok o' ∧
      is_xleg_win_all o' p = ok false ∧
      (isWinAllBool o p = true → o' = XOutcomeCore.HomogBothCorrect) ∧
      (isWinAllBool o p = false → o' = o) ∧
      cap_late_mirror_outcome true o' p = ok o' := by
  refine ⟨capLateMirror true o p, cap_late_mirror_outcome_spec true o p, ?_, ?_, ?_, ?_⟩
  · cases o <;> cases p <;> rfl
  · cases o <;> cases p <;> simp [capLateMirror, isWinAllBool]
  · cases o <;> cases p <;> simp [capLateMirror, isWinAllBool]
  · rw [cap_late_mirror_outcome_spec]
    congr 1
    cases o <;> cases p <;> rfl

/-- Exact specification of `equivocation_outcome`, including timeout guarantee, slash
    semantics, and opposite-leg verdict agreement when at least one party equivocates. -/
theorem equivocation_outcome_spec (local_is_p1 local_eq counter_eq : Bool) :
    equivocation_outcome local_is_p1 local_eq counter_eq =
      ok (equivOutcome local_is_p1 local_eq counter_eq) ∧
    isTimeoutBool (equivOutcome local_is_p1 local_eq counter_eq) = true ∧
    (local_eq = true → counter_eq = true →
      equivOutcome local_is_p1 local_eq counter_eq = XOutcomeCore.TimeoutBothForfeit) ∧
    (local_eq = true → counter_eq = false →
      isLoseAllBool (equivOutcome local_is_p1 local_eq counter_eq) local_is_p1 = true ∧
      isWinAllBool (equivOutcome local_is_p1 local_eq counter_eq) local_is_p1 = false) ∧
    (local_eq = false → counter_eq = true →
      isWinAllBool (equivOutcome local_is_p1 local_eq counter_eq) local_is_p1 = true ∧
      isLoseAllBool (equivOutcome local_is_p1 local_eq counter_eq) local_is_p1 = false) ∧
    (local_eq = true ∨ counter_eq = true →
      equivOutcome local_is_p1 local_eq counter_eq =
        equivOutcome (!local_is_p1) counter_eq local_eq) := by
  cases local_is_p1 <;> cases local_eq <;> cases counter_eq <;>
    simp [equivocation_outcome, equivOutcome, isTimeoutBool, isLoseAllBool, isWinAllBool]

/-- Exact functional equivalence between extracted `derive_terminal_outcome` and `deriveTerminalPure`. -/
theorem derive_terminal_outcome_eq
    (p1_guess p2_guess first_committer matchup_type : Std.U8) :
    derive_terminal_outcome p1_guess p2_guess first_committer matchup_type =
      ok (deriveTerminalPure p1_guess p2_guess first_committer matchup_type) := by
  unfold derive_terminal_outcome deriveTerminalPure
  by_cases hm : matchup_type > 1#u8
  · have hm' : matchup_type.val > 1 := by simpa [gt_iff_lt] using hm
    simp [hm, hm']
  · have hm' : matchup_type.val ≤ 1 := by
      have h1 : ¬ (1 < matchup_type.val) := by simpa [gt_iff_lt] using hm
      omega
    by_cases hp1 : p1_guess > 1#u8
    · have hp1' : p1_guess.val > 1 := by simpa [gt_iff_lt] using hp1
      simp [hm, hp1, hp1']
    · have hp1' : p1_guess.val ≤ 1 := by
        have h1 : ¬ (1 < p1_guess.val) := by simpa [gt_iff_lt] using hp1
        omega
      by_cases hp2 : p2_guess > 1#u8
      · have hp2' : p2_guess.val > 1 := by simpa [gt_iff_lt] using hp2
        simp [hm, hp1, hp2, hp2']
      · have hp2' : p2_guess.val ≤ 1 := by
          have h1 : ¬ (1 < p2_guess.val) := by simpa [gt_iff_lt] using hp2
          omega
        have hnotgt : ¬ (matchup_type.val > 1 ∨ p1_guess.val > 1 ∨ p2_guess.val > 1) := by omega
        have hm_cases : matchup_type = 0#u8 ∨ matchup_type = 1#u8 := by
          have : matchup_type.val = 0 ∨ matchup_type.val = 1 := by omega
          rcases this with h | h <;> [left; right] <;> (apply UScalar.eq_of_val_eq; simpa using h)
        have hp1_cases : p1_guess = 0#u8 ∨ p1_guess = 1#u8 := by
          have : p1_guess.val = 0 ∨ p1_guess.val = 1 := by omega
          rcases this with h | h <;> [left; right] <;> (apply UScalar.eq_of_val_eq; simpa using h)
        have hp2_cases : p2_guess = 0#u8 ∨ p2_guess = 1#u8 := by
          have : p2_guess.val = 0 ∨ p2_guess.val = 1 := by omega
          rcases this with h | h <;> [left; right] <;> (apply UScalar.eq_of_val_eq; simpa using h)
        rcases hm_cases with rfl | rfl
        · rcases hp1_cases with rfl | rfl <;> rcases hp2_cases with rfl | rfl <;> simp
        · by_cases hf1 : first_committer = 1#u8
          · subst hf1
            rcases hp1_cases with rfl | rfl <;> rcases hp2_cases with rfl | rfl <;> simp
          · by_cases hf2 : first_committer = 2#u8
            · subst hf2
              rcases hp1_cases with rfl | rfl <;> rcases hp2_cases with rfl | rfl <;> simp
            · have hf1' : first_committer.val ≠ 1 := fun h =>
                hf1 (UScalar.eq_of_val_eq (by simpa using h))
              have hf2' : first_committer.val ≠ 2 := fun h =>
                hf2 (UScalar.eq_of_val_eq (by simpa using h))
              have hb1 : (first_committer != 1#u8) = true := by simp [hf1]
              have hb2 : (first_committer != 2#u8) = true := by simp [hf2]
              rcases hp1_cases with rfl | rfl <;> rcases hp2_cases with rfl | rfl <;>
                simp [hb1, hb2, hf1', hf2']

/-- Full algebraic specification of `derive_terminal_outcome` across all valid and fail-closed inputs. -/
theorem derive_terminal_outcome_spec
    (p1_guess p2_guess first_committer matchup_type : Std.U8) :
    let o := deriveTerminalPure p1_guess p2_guess first_committer matchup_type
    derive_terminal_outcome p1_guess p2_guess first_committer matchup_type = ok o ∧
    ((matchup_type.val > 1 ∨ p1_guess.val > 1 ∨ p2_guess.val > 1) →
      o = XOutcomeCore.TimeoutBothForfeit) ∧
    (matchup_type.val = 0 → p1_guess.val ≤ 1 → p2_guess.val ≤ 1 →
      (p1_guess.val = 0 ∧ p2_guess.val = 0 → o = XOutcomeCore.HomogBothCorrect) ∧
      (p1_guess.val = 0 ∧ p2_guess.val = 1 → o = XOutcomeCore.HomogP1Correct) ∧
      (p1_guess.val = 1 ∧ p2_guess.val = 0 → o = XOutcomeCore.HomogP2Correct) ∧
      (p1_guess.val = 1 ∧ p2_guess.val = 1 → o = XOutcomeCore.BothWrong) ∧
      isTimeoutBool o = false ∧
      isWinAllBool o true = false ∧ isWinAllBool o false = false) ∧
    (matchup_type.val = 1 → p1_guess.val ≤ 1 → p2_guess.val ≤ 1 →
      ((first_committer.val ≠ 1 ∧ first_committer.val ≠ 2) →
        o = XOutcomeCore.TimeoutBothForfeit) ∧
      ((first_committer.val = 1 ∨ first_committer.val = 2) →
        (p1_guess.val = 0 ∧ p2_guess.val = 0 → o = XOutcomeCore.BothWrong) ∧
        (p1_guess.val = 1 ∧ p2_guess.val = 0 → o = XOutcomeCore.HeteroP1Wins) ∧
        (p1_guess.val = 0 ∧ p2_guess.val = 1 → o = XOutcomeCore.HeteroP2Wins) ∧
        (p1_guess.val = 1 ∧ p2_guess.val = 1 ∧ first_committer.val = 1 →
          o = XOutcomeCore.HeteroP1Wins) ∧
        (p1_guess.val = 1 ∧ p2_guess.val = 1 ∧ first_committer.val = 2 →
          o = XOutcomeCore.HeteroP2Wins))) := by
  refine ⟨derive_terminal_outcome_eq _ _ _ _, ?_, ?_, ?_⟩
  · intro h; simp [deriveTerminalPure, h]
  · intro hm hp1 hp2
    have hnot : ¬ (matchup_type.val > 1 ∨ p1_guess.val > 1 ∨ p2_guess.val > 1) := by omega
    unfold deriveTerminalPure
    rw [ite_eq_right hnot, ite_eq_left hm]
    refine ⟨fun ⟨h1, h2⟩ => by simp [h1, h2],
      fun ⟨h1, h2⟩ => by simp [h1, h2],
      fun ⟨h1, h2⟩ => by simp [h1, h2],
      fun ⟨h1, h2⟩ => by simp [h1, h2],
      ?_, ?_, ?_⟩ <;> (split_ifs <;> rfl)
  · intro hm hp1 hp2
    have hnot : ¬ (matchup_type.val > 1 ∨ p1_guess.val > 1 ∨ p2_guess.val > 1) := by omega
    have hm0 : matchup_type.val ≠ 0 := by omega
    unfold deriveTerminalPure
    rw [ite_eq_right hnot, ite_eq_right hm0]
    refine ⟨fun ⟨h1, h2⟩ => by simp [h1, h2], fun hfc => ?_⟩
    have hnotfc : ¬ (first_committer.val ≠ 1 ∧ first_committer.val ≠ 2) := by omega
    rw [ite_eq_right hnotfc]
    exact ⟨fun ⟨h1, h2⟩ => by simp [h1, h2],
      fun ⟨h1, h2⟩ => by simp [h1, h2],
      fun ⟨h1, h2⟩ => by simp [h1, h2],
      fun ⟨h1, h2, hf⟩ => by simp [h1, h2, hf],
      fun ⟨h1, h2, hf⟩ => by simp [h1, h2, hf]⟩

/-- Exact functional equivalence between extracted `derive_claim_outcome` and `deriveClaimPure`. -/
theorem derive_claim_outcome_eq
    (step_count p1_guess p2_guess first_committer matchup_type : Std.U8) :
    derive_claim_outcome step_count p1_guess p2_guess first_committer matchup_type =
      ok (deriveClaimPure step_count p1_guess p2_guess first_committer matchup_type) := by
  unfold derive_claim_outcome deriveClaimPure
  have hterm : (TERMINAL_STEP_COUNT : Std.U8).val = 4 := by unfold TERMINAL_STEP_COUNT; decide
  by_cases h4 : step_count = TERMINAL_STEP_COUNT
  · subst h4
    rw [ite_eq_left rfl, ite_eq_left hterm]
    exact derive_terminal_outcome_eq _ _ _ _
  · have h4v : step_count.val ≠ 4 := fun h => h4 (UScalar.eq_of_val_eq (h.trans hterm.symm))
    rw [ite_eq_right h4, ite_eq_right h4v]
    by_cases h1 : step_count = 1#u8
    · subst h1
      have h1v : (1#u8 : Std.U8).val = 1 := by decide
      rw [ite_eq_left rfl, ite_eq_left h1v]
      split
      · have hv : (1#8#uscalar : Std.U8).val = 1 := by decide
        rw [ite_eq_left hv]
      · have hv1 : (2#8#uscalar : Std.U8).val ≠ 1 := by decide
        have hv2 : (2#8#uscalar : Std.U8).val = 2 := by decide
        rw [ite_eq_right hv1, ite_eq_left hv2]
      · rename_i hne1 hne2
        have h1v' : (1#8#uscalar : Std.U8).val = 1 := by decide
        have h2v' : (2#8#uscalar : Std.U8).val = 2 := by decide
        have hf1 : first_committer.val ≠ 1 := fun h =>
          hne1 (UScalar.eq_of_val_eq (h.trans h1v'.symm))
        have hf2 : first_committer.val ≠ 2 := fun h =>
          hne2 (UScalar.eq_of_val_eq (h.trans h2v'.symm))
        rw [ite_eq_right hf1, ite_eq_right hf2]
    · have h1v : step_count.val ≠ 1 := fun h => h1 (UScalar.eq_of_val_eq (by simpa using h))
      rw [ite_eq_right h1, ite_eq_right h1v]
      by_cases h3 : step_count = 3#u8
      · subst h3
        have h3v : (3#u8 : Std.U8).val = 3 := by decide
        rw [ite_eq_left rfl, ite_eq_left h3v]
        have hgu : (GUESS_UNREVEALED : Std.U8).val = 255 := by unfold GUESS_UNREVEALED; decide
        have hp1_iff : (p1_guess != GUESS_UNREVEALED) = decide (p1_guess.val ≠ 255) := by
          by_cases h : p1_guess = GUESS_UNREVEALED
          · subst h; simp [hgu]
          · have hv : p1_guess.val ≠ 255 := fun he => h (UScalar.eq_of_val_eq (he.trans hgu.symm))
            simp [h, hv]
        have hp2_iff : (p2_guess != GUESS_UNREVEALED) = decide (p2_guess.val ≠ 255) := by
          by_cases h : p2_guess = GUESS_UNREVEALED
          · subst h; simp [hgu]
          · have hv : p2_guess.val ≠ 255 := fun he => h (UScalar.eq_of_val_eq (he.trans hgu.symm))
            simp [h, hv]
        rw [hp1_iff, hp2_iff]
        by_cases a : p1_guess.val = 255 <;> by_cases b : p2_guess.val = 255 <;> simp [a, b]
      · have h3v : step_count.val ≠ 3 := fun h => h3 (UScalar.eq_of_val_eq (by simpa using h))
        rw [ite_eq_right h3, ite_eq_right h3v]

/-- Every non-terminal claim step (`step_count ≠ 4`) ALWAYS yields a timeout outcome. -/
theorem derive_claim_outcome_nonterminal_is_timeout
    (step_count p1_guess p2_guess first_committer matchup_type : Std.U8)
    (hne : step_count.val ≠ 4) :
    isTimeoutBool (deriveClaimPure step_count p1_guess p2_guess first_committer matchup_type) = true := by
  unfold deriveClaimPure
  simp only [hne, ↓reduceIte]
  split_ifs <;> rfl

/-! ## 4. Tier 1 — Unified 8-Window Deadline Schedule Soundness & Chronological Ordering -/

theorem step_claim_deadline_spec
    (match_deadline : Std.I64) (claim_window_secs : Std.U32) (step_count : Std.U8) :
    step_claim_deadline match_deadline claim_window_secs step_count ⦃ resPost fun d =>
      step_count.val ≤ 4 ∧
      d.val = match_deadline.val + ((step_count.val : ℤ) + 1) * (claim_window_secs.val : ℤ) ⦄ := by
  unfold step_claim_deadline
  by_cases hgt : step_count > TERMINAL_STEP_COUNT
  · simp [hgt]
  · simp only [hgt, ↓reduceIte, lift, bind_ok]
    have hstep_le : step_count.val ≤ 4 := by
      have hterm : (TERMINAL_STEP_COUNT : Std.U8).val = 4 := by unfold TERMINAL_STEP_COUNT; decide
      have : ¬ (4 < step_count.val) := by simpa [gt_iff_lt, hterm] using hgt
      omega
    step_ok_or (i64_checked_add_opt _ _)
    intro m1 hm1
    step_ok_or (i64_checked_mul_opt _ _)
    intro span hspan
    have hadd := i64_checked_add_opt match_deadline span
    cases hc : I64.checked_add match_deadline span with
    | none => simp [core.option.Option.ok_or, hc]
    | some d =>
      rw [hc] at hadd
      simp only [core.option.Option.ok_or, hc, WP.spec_ok, resPost_ok]
      rw [u8_hcast_i64_val] at hm1
      rw [u32_hcast_i64_val] at hspan
      have h1 : (1#i64 : Std.I64).val = 1 := by decide
      rw [h1] at hm1
      exact ⟨hstep_le, by rw [hadd, hspan, hm1]⟩

theorem step_claim_deadline_ok
    (match_deadline : Std.I64) (claim_window_secs : Std.U32) (step_count : Std.U8)
    (hstep : step_count.val ≤ 4)
    (hlo : -(2 ^ 63 : ℤ) ≤ match_deadline.val + ((step_count.val : ℤ) + 1) * claim_window_secs.val)
    (hhi : match_deadline.val + ((step_count.val : ℤ) + 1) * claim_window_secs.val ≤ 2 ^ 63 - 1) :
    ∃ d, step_claim_deadline match_deadline claim_window_secs step_count = ok (core.result.Result.Ok d) ∧
      d.val = match_deadline.val + ((step_count.val : ℤ) + 1) * (claim_window_secs.val : ℤ) := by
  unfold step_claim_deadline
  have hterm : (TERMINAL_STEP_COUNT : Std.U8).val = 4 := by unfold TERMINAL_STEP_COUNT; decide
  have hgt : ¬ (step_count > TERMINAL_STEP_COUNT) := by
    simp [gt_iff_lt, hterm]; omega
  simp only [hgt, ↓reduceIte, lift, bind_ok]
  have hw := u32_val_lt claim_window_secs
  have h1 : (1#i64 : Std.I64).val = 1 := by decide
  obtain ⟨m1, hm1_eq, hm1_val⟩ := i64_checked_add_some (a := UScalar.hcast .I64 step_count) (b := 1#i64)
    (by rw [u8_hcast_i64_val, h1]; omega) (by rw [u8_hcast_i64_val, h1]; omega)
  rw [hm1_eq]
  simp only [core.option.Option.ok_or, core.result.Result.Insts.CoreOpsTry.branch, bind_ok]
  rw [u8_hcast_i64_val, h1] at hm1_val
  obtain ⟨span, hspan_eq, hspan_val⟩ := i64_checked_mul_some (a := m1)
    (b := UScalar.hcast .I64 claim_window_secs)
    (by rw [hm1_val, u32_hcast_i64_val]; nlinarith)
    (by rw [hm1_val, u32_hcast_i64_val]; nlinarith)
  rw [hspan_eq]
  simp only [bind_ok]
  rw [hm1_val, u32_hcast_i64_val] at hspan_val
  obtain ⟨d, hd_eq, hd_val⟩ := i64_checked_add_some (a := match_deadline) (b := span)
    (by rw [hspan_val]; exact hlo) (by rw [hspan_val]; exact hhi)
  rw [hd_eq]
  exact ⟨d, rfl, by rw [hd_val, hspan_val]⟩

theorem late_mirror_rebuttal_deadline_spec
    (match_deadline : Std.I64) (claim_window_secs : Std.U32) :
    late_mirror_rebuttal_deadline match_deadline claim_window_secs ⦃ resPost fun d =>
      d.val = match_deadline.val + 6 * (claim_window_secs.val : ℤ) ⦄ := by
  unfold late_mirror_rebuttal_deadline
  simp only [lift, bind_ok]
  step_ok_or (i64_checked_mul_opt _ _)
  intro span hspan
  have hadd := i64_checked_add_opt match_deadline span
  cases hc : I64.checked_add match_deadline span with
  | none => simp [core.option.Option.ok_or, hc]
  | some d =>
    rw [hc] at hadd
    simp only [optPost_some] at hadd
    simp only [core.option.Option.ok_or, hc, WP.spec_ok, resPost_ok]
    rw [u32_hcast_i64_val, u32_hcast_i64_val] at hspan
    have h6 : (LATE_MIRROR_REBUTTAL_WINDOW_MULTIPLIER : Std.U32).val = 6 := by
      unfold LATE_MIRROR_REBUTTAL_WINDOW_MULTIPLIER; decide
    rw [h6] at hspan
    omega

theorem late_mirror_rebuttal_deadline_ok
    (match_deadline : Std.I64) (claim_window_secs : Std.U32)
    (hlo : -(2 ^ 63 : ℤ) ≤ match_deadline.val + 6 * claim_window_secs.val)
    (hhi : match_deadline.val + 6 * claim_window_secs.val ≤ 2 ^ 63 - 1) :
    ∃ d, late_mirror_rebuttal_deadline match_deadline claim_window_secs =
        ok (core.result.Result.Ok d) ∧
      d.val = match_deadline.val + 6 * (claim_window_secs.val : ℤ) := by
  unfold late_mirror_rebuttal_deadline
  simp only [lift, bind_ok]
  have hw := u32_val_lt claim_window_secs
  have h6 : (LATE_MIRROR_REBUTTAL_WINDOW_MULTIPLIER : Std.U32).val = 6 := by
    unfold LATE_MIRROR_REBUTTAL_WINDOW_MULTIPLIER; decide
  obtain ⟨span, hspan_eq, hspan_val⟩ := i64_checked_mul_some
    (a := UScalar.hcast .I64 LATE_MIRROR_REBUTTAL_WINDOW_MULTIPLIER)
    (b := UScalar.hcast .I64 claim_window_secs)
    (by rw [u32_hcast_i64_val, u32_hcast_i64_val, h6]; omega)
    (by rw [u32_hcast_i64_val, u32_hcast_i64_val, h6]; omega)
  rw [hspan_eq]
  simp only [core.option.Option.ok_or, core.result.Result.Insts.CoreOpsTry.branch, bind_ok]
  rw [u32_hcast_i64_val, u32_hcast_i64_val, h6] at hspan_val
  obtain ⟨d, hd_eq, hd_val⟩ := i64_checked_add_some (a := match_deadline) (b := span)
    (by omega) (by omega)
  rw [hd_eq]
  exact ⟨d, rfl, by omega⟩

theorem dispute_close_deadline_spec
    (match_deadline : Std.I64) (claim_window_secs : Std.U32) :
    dispute_close_deadline match_deadline claim_window_secs ⦃ resPost fun d =>
      d.val = match_deadline.val + 7 * (claim_window_secs.val : ℤ) ⦄ := by
  unfold dispute_close_deadline
  simp only [lift, bind_ok]
  step_ok_or (i64_checked_mul_opt _ _)
  intro span hspan
  have hadd := i64_checked_add_opt match_deadline span
  cases hc : I64.checked_add match_deadline span with
  | none => simp [core.option.Option.ok_or, hc]
  | some d =>
    rw [hc] at hadd
    simp only [optPost_some] at hadd
    simp only [core.option.Option.ok_or, hc, WP.spec_ok, resPost_ok]
    rw [u32_hcast_i64_val, u32_hcast_i64_val] at hspan
    have h7 : (DISPUTE_CLOSE_WINDOW_MULTIPLIER : Std.U32).val = 7 := by
      unfold DISPUTE_CLOSE_WINDOW_MULTIPLIER; decide
    rw [h7] at hspan
    omega

theorem dispute_close_deadline_ok
    (match_deadline : Std.I64) (claim_window_secs : Std.U32)
    (hlo : -(2 ^ 63 : ℤ) ≤ match_deadline.val + 7 * claim_window_secs.val)
    (hhi : match_deadline.val + 7 * claim_window_secs.val ≤ 2 ^ 63 - 1) :
    ∃ d, dispute_close_deadline match_deadline claim_window_secs =
        ok (core.result.Result.Ok d) ∧
      d.val = match_deadline.val + 7 * (claim_window_secs.val : ℤ) := by
  unfold dispute_close_deadline
  simp only [lift, bind_ok]
  have hw := u32_val_lt claim_window_secs
  have h7 : (DISPUTE_CLOSE_WINDOW_MULTIPLIER : Std.U32).val = 7 := by
    unfold DISPUTE_CLOSE_WINDOW_MULTIPLIER; decide
  obtain ⟨span, hspan_eq, hspan_val⟩ := i64_checked_mul_some
    (a := UScalar.hcast .I64 DISPUTE_CLOSE_WINDOW_MULTIPLIER)
    (b := UScalar.hcast .I64 claim_window_secs)
    (by rw [u32_hcast_i64_val, u32_hcast_i64_val, h7]; omega)
    (by rw [u32_hcast_i64_val, u32_hcast_i64_val, h7]; omega)
  rw [hspan_eq]
  simp only [core.option.Option.ok_or, core.result.Result.Insts.CoreOpsTry.branch, bind_ok]
  rw [u32_hcast_i64_val, u32_hcast_i64_val, h7] at hspan_val
  obtain ⟨d, hd_eq, hd_val⟩ := i64_checked_add_some (a := match_deadline) (b := span)
    (by omega) (by omega)
  rw [hd_eq]
  exact ⟨d, rfl, by omega⟩

theorem late_mirror_open_deadline_spec
    (match_deadline : Std.I64) (claim_window_secs : Std.U32) (step_count : Std.U8) :
    late_mirror_open_deadline match_deadline claim_window_secs step_count ⦃ resPost fun d =>
      step_count.val ≤ 4 ∧
      d.val = min (match_deadline.val + ((step_count.val : ℤ) + 2) * (claim_window_secs.val : ℤ))
                  (match_deadline.val + 6 * (claim_window_secs.val : ℤ)) ⦄ := by
  unfold late_mirror_open_deadline
  by_cases hgt : step_count > TERMINAL_STEP_COUNT
  · simp [hgt]
  · simp only [hgt, ↓reduceIte, lift, bind_ok]
    have hstep_le : step_count.val ≤ 4 := by
      have hterm : (TERMINAL_STEP_COUNT : Std.U8).val = 4 := by unfold TERMINAL_STEP_COUNT; decide
      have : ¬ (4 < step_count.val) := by simpa [gt_iff_lt, hterm] using hgt
      omega
    step_ok_or (i64_checked_add_opt _ _)
    intro m2 hm2
    step_ok_or (i64_checked_mul_opt _ _)
    intro span hspan
    step_ok_or (i64_checked_add_opt _ _)
    intro s2 hs2
    step_res (late_mirror_rebuttal_deadline_spec match_deadline claim_window_secs)
    intro reb hreb
    rw [u8_hcast_i64_val] at hm2
    rw [u32_hcast_i64_val] at hspan
    have h2 : (2#i64 : Std.I64).val = 2 := by decide
    rw [h2] at hm2
    by_cases hle : s2 <= reb
    · simp only [hle, ↓reduceIte, WP.spec_ok, resPost_ok]
      have hle' : s2.val ≤ reb.val := by simpa using hle
      exact ⟨hstep_le, by rw [hs2, hspan, hm2] at hle' ⊢; omega⟩
    · simp only [hle, ↓reduceIte, WP.spec_ok, resPost_ok]
      have hlt' : reb.val < s2.val := by
        have : ¬ (s2.val ≤ reb.val) := by simpa using hle
        omega
      exact ⟨hstep_le, by rw [hs2, hspan, hm2] at hlt'; omega⟩

theorem effective_dispute_close_deadline_spec (m : CoreXMatch) :
    effective_dispute_close_deadline m ⦃ resPost fun d =>
      d.val = min (m.claim_window_end.val - (m.claim_window_secs.val : ℤ))
                  (m.match_deadline.val + 7 * (m.claim_window_secs.val : ℤ)) ⦄ := by
  unfold effective_dispute_close_deadline
  step_res (dispute_close_deadline_spec m.match_deadline m.claim_window_secs)
  intro dc hdc
  simp only [lift, bind_ok]
  step_ok_or (i64_checked_sub_opt _ _)
  intro ce hce
  rw [u32_hcast_i64_val] at hce
  by_cases hlt : ce < dc
  · simp only [hlt, ↓reduceIte, WP.spec_ok, resPost_ok]
    have hlt' : ce.val < dc.val := by simpa using hlt
    omega
  · simp only [hlt, ↓reduceIte, WP.spec_ok, resPost_ok]
    have hge' : dc.val ≤ ce.val := by
      have : ¬ (ce.val < dc.val) := by simpa using hlt
      omega
    omega

theorem effective_dispute_close_deadline_ok (m : CoreXMatch)
    (hlo1 : -(2 ^ 63 : ℤ) ≤ m.match_deadline.val + 7 * m.claim_window_secs.val)
    (hhi1 : m.match_deadline.val + 7 * m.claim_window_secs.val ≤ 2 ^ 63 - 1)
    (hlo2 : -(2 ^ 63 : ℤ) ≤ m.claim_window_end.val - m.claim_window_secs.val)
    (hhi2 : m.claim_window_end.val - m.claim_window_secs.val ≤ 2 ^ 63 - 1) :
    ∃ d, effective_dispute_close_deadline m = ok (core.result.Result.Ok d) ∧
      d.val = min (m.claim_window_end.val - (m.claim_window_secs.val : ℤ))
                  (m.match_deadline.val + 7 * (m.claim_window_secs.val : ℤ)) := by
  unfold effective_dispute_close_deadline
  obtain ⟨dc, hdc_eq, hdc_val⟩ := dispute_close_deadline_ok m.match_deadline m.claim_window_secs hlo1 hhi1
  rw [hdc_eq]
  simp only [core.result.Result.Insts.CoreOpsTry.branch, bind_ok, lift]
  obtain ⟨ce, hce_eq, hce_val⟩ := i64_checked_sub_some (a := m.claim_window_end)
    (b := UScalar.hcast .I64 m.claim_window_secs)
    (by rw [u32_hcast_i64_val]; exact hlo2) (by rw [u32_hcast_i64_val]; exact hhi2)
  rw [hce_eq]
  simp only [core.option.Option.ok_or, bind_ok]
  rw [u32_hcast_i64_val] at hce_val
  by_cases hlt : ce < dc
  · have hlt' : ce.val < dc.val := by simpa using hlt
    exact ⟨ce, by simp [hlt], by omega⟩
  · have hge' : dc.val ≤ ce.val := by
      have h1 : ¬ (ce.val < dc.val) := by simpa using hlt
      omega
    exact ⟨dc, by simp [hlt], by omega⟩

theorem effective_rebuttal_close_deadline_spec (m : CoreXMatch) :
    effective_rebuttal_close_deadline m ⦃ resPost fun d =>
      d.val = min (min (m.claim_window_end.val - (m.claim_window_secs.val : ℤ))
                       (m.match_deadline.val + 7 * (m.claim_window_secs.val : ℤ))
                    - (m.claim_window_secs.val : ℤ))
                  (m.match_deadline.val + 6 * (m.claim_window_secs.val : ℤ)) ⦄ := by
  unfold effective_rebuttal_close_deadline
  step_res (effective_dispute_close_deadline_spec m)
  intro ed hed
  simp only [lift, bind_ok]
  step_ok_or (i64_checked_sub_opt _ _)
  intro ed1 hed1
  rw [u32_hcast_i64_val] at hed1
  step_res (late_mirror_rebuttal_deadline_spec m.match_deadline m.claim_window_secs)
  intro reb hreb
  by_cases hlt : ed1 < reb
  · simp only [hlt, ↓reduceIte, WP.spec_ok, resPost_ok]
    have hlt' : ed1.val < reb.val := by simpa using hlt
    omega
  · simp only [hlt, ↓reduceIte, WP.spec_ok, resPost_ok]
    have hge' : reb.val ≤ ed1.val := by
      have : ¬ (ed1.val < reb.val) := by simpa using hlt
      omega
    omega

theorem effective_rebuttal_close_deadline_ok (m : CoreXMatch)
    (hlo : -(2 ^ 63 : ℤ) ≤ m.match_deadline.val)
    (hhi : m.match_deadline.val + 8 * m.claim_window_secs.val ≤ 2 ^ 63 - 1)
    (hce : m.claim_window_end.val = m.match_deadline.val + 8 * m.claim_window_secs.val) :
    ∃ d, effective_rebuttal_close_deadline m = ok (core.result.Result.Ok d) ∧
      d.val = m.match_deadline.val + 6 * (m.claim_window_secs.val : ℤ) := by
  unfold effective_rebuttal_close_deadline
  obtain ⟨ed, hed_eq, hed_val⟩ := effective_dispute_close_deadline_ok m
    (by omega) (by omega) (by omega) (by omega)
  rw [hed_eq]
  simp only [core.result.Result.Insts.CoreOpsTry.branch, bind_ok, lift]
  obtain ⟨ed1, hed1_eq, hed1_val⟩ := i64_checked_sub_some (a := ed)
    (b := UScalar.hcast .I64 m.claim_window_secs)
    (by rw [u32_hcast_i64_val]; omega) (by rw [u32_hcast_i64_val]; omega)
  rw [hed1_eq]
  simp only [core.option.Option.ok_or, bind_ok]
  rw [u32_hcast_i64_val] at hed1_val
  obtain ⟨reb, hreb_eq, hreb_val⟩ := late_mirror_rebuttal_deadline_ok m.match_deadline m.claim_window_secs
    (by omega) (by omega)
  rw [hreb_eq]
  simp only [bind_ok]
  have heq : ed1.val = reb.val := by omega
  have hnotlt : ¬ (ed1 < reb) := by simp; omega
  exact ⟨reb, by simp [hnotlt], hreb_val⟩

theorem effective_late_mirror_open_deadline_spec (m : CoreXMatch) (step_count : Std.U8) :
    effective_late_mirror_open_deadline m step_count ⦃ resPost fun d =>
      step_count.val ≤ 4 ∧
      d.val = min (min (m.match_deadline.val + ((step_count.val : ℤ) + 2) * (m.claim_window_secs.val : ℤ))
                       (m.match_deadline.val + 6 * (m.claim_window_secs.val : ℤ)))
                  (min (m.claim_window_end.val - (m.claim_window_secs.val : ℤ))
                       (m.match_deadline.val + 7 * (m.claim_window_secs.val : ℤ))) ⦄ := by
  unfold effective_late_mirror_open_deadline
  step_res (late_mirror_open_deadline_spec m.match_deadline m.claim_window_secs step_count)
  intro lo ⟨hstep, hlo⟩
  step_res (effective_dispute_close_deadline_spec m)
  intro ed hed
  by_cases hlt : ed < lo
  · simp only [hlt, ↓reduceIte, WP.spec_ok, resPost_ok]
    have hlt' : ed.val < lo.val := by simpa using hlt
    exact ⟨hstep, by omega⟩
  · simp only [hlt, ↓reduceIte, WP.spec_ok, resPost_ok]
    have hge' : lo.val ≤ ed.val := by
      have : ¬ (ed.val < lo.val) := by simpa using hlt
      omega
    exact ⟨hstep, by omega⟩

theorem claim_window_end_spec
    (match_deadline : Std.I64) (claim_window_secs max_claim_window_secs : Std.U32) :
    claim_window_end match_deadline claim_window_secs max_claim_window_secs ⦃ resPost fun d =>
      claim_window_secs.val ≤ max_claim_window_secs.val ∧
      d.val = match_deadline.val + 8 * (claim_window_secs.val : ℤ) ⦄ := by
  unfold claim_window_end
  by_cases hgt : claim_window_secs > max_claim_window_secs
  · simp [hgt]
  · simp only [hgt, ↓reduceIte, lift, bind_ok]
    have hle : claim_window_secs.val ≤ max_claim_window_secs.val := by
      have : ¬ (max_claim_window_secs.val < claim_window_secs.val) := by
        simpa [gt_iff_lt] using hgt
      omega
    step_ok_or (i64_checked_mul_opt _ _)
    intro span hspan
    have hadd := i64_checked_add_opt match_deadline span
    cases hc : I64.checked_add match_deadline span with
    | none => simp [core.option.Option.ok_or, hc]
    | some d =>
      rw [hc] at hadd
      simp only [optPost_some] at hadd
      simp only [core.option.Option.ok_or, hc, WP.spec_ok, resPost_ok]
      rw [u32_hcast_i64_val, u32_hcast_i64_val] at hspan
      have h8 : (MAX_CLAIM_WINDOW_MULTIPLIER : Std.U32).val = 8 := by
        unfold MAX_CLAIM_WINDOW_MULTIPLIER; decide
      rw [h8] at hspan
      exact ⟨hle, by omega⟩

/-- `compute_refund_timeout_opens_at` is total (never overflows in `I128`) and computes
    `max(match_deadline + 8 * max_claim_window_secs + 2 * skew_margin_secs,
         claim_window_end_ts + 2 * skew_margin_secs)`. -/
theorem compute_refund_timeout_opens_at_spec
    (match_deadline : Std.I64) (max_claim_window_secs skew_margin_secs : Std.U32)
    (claim_window_end_ts : Std.I64) :
    ∃ d, compute_refund_timeout_opens_at match_deadline max_claim_window_secs
        skew_margin_secs claim_window_end_ts = ok (core.result.Result.Ok d) ∧
      d.val = max (match_deadline.val + 8 * (max_claim_window_secs.val : ℤ) +
                    2 * (skew_margin_secs.val : ℤ))
                  (claim_window_end_ts.val + 2 * (skew_margin_secs.val : ℤ)) := by
  unfold compute_refund_timeout_opens_at
  simp only [lift, bind_ok]
  have hmd := i64_val_bounds match_deadline
  have hce := i64_val_bounds claim_window_end_ts
  have hmw := u32_val_lt max_claim_window_secs
  have hsk := u32_val_lt skew_margin_secs
  have h2 : (2#i128 : Std.I128).val = 2 := by decide
  have h8 : (MAX_CLAIM_WINDOW_MULTIPLIER : Std.U32).val = 8 := by
    unfold MAX_CLAIM_WINDOW_MULTIPLIER; decide
  obtain ⟨v0, hv0_eq, hv0_val⟩ := i128_checked_mul_some (a := 2#i128)
    (b := UScalar.hcast .I128 skew_margin_secs)
    (by rw [h2, u32_hcast_i128_val]; omega) (by rw [h2, u32_hcast_i128_val]; omega)
  rw [hv0_eq]
  simp only [core.option.Option.ok_or, core.result.Result.Insts.CoreOpsTry.branch, bind_ok]
  rw [h2, u32_hcast_i128_val] at hv0_val
  obtain ⟨v1, hv1_eq, hv1_val⟩ := i128_checked_mul_some
    (a := UScalar.hcast .I128 MAX_CLAIM_WINDOW_MULTIPLIER)
    (b := UScalar.hcast .I128 max_claim_window_secs)
    (by rw [u32_hcast_i128_val, u32_hcast_i128_val, h8]; omega)
    (by rw [u32_hcast_i128_val, u32_hcast_i128_val, h8]; omega)
  rw [hv1_eq]
  simp only [bind_ok]
  rw [u32_hcast_i128_val, u32_hcast_i128_val, h8] at hv1_val
  obtain ⟨v2, hv2_eq, hv2_val⟩ := i128_checked_add_some
    (a := IScalar.cast .I128 match_deadline) (b := v1)
    (by rw [i64_cast_i128_val, hv1_val]; omega) (by rw [i64_cast_i128_val, hv1_val]; omega)
  rw [hv2_eq]
  simp only [bind_ok]
  rw [i64_cast_i128_val, hv1_val] at hv2_val
  obtain ⟨v3, hv3_eq, hv3_val⟩ := i128_checked_add_some (a := v2) (b := v0)
    (by omega) (by omega)
  rw [hv3_eq]
  simp only [bind_ok]
  obtain ⟨v4, hv4_eq, hv4_val⟩ := i128_checked_add_some
    (a := IScalar.cast .I128 claim_window_end_ts) (b := v0)
    (by rw [i64_cast_i128_val]; omega) (by rw [i64_cast_i128_val]; omega)
  rw [hv4_eq]
  simp only [bind_ok]
  rw [i64_cast_i128_val] at hv4_val
  by_cases hge : v3 >= v4
  · have hge' : v4.val ≤ v3.val := by simpa [ge_iff_le] using hge
    exact ⟨v3, by simp [hge], by omega⟩
  · have hlt' : v3.val < v4.val := by
      have : ¬ (v4.val ≤ v3.val) := by simpa [ge_iff_le] using hge
      omega
    exact ⟨v4, by simp [hge], by omega⟩

/-- **General 8-Window Chronological Ordering (holds for ALL matches, including pre-upgrade
    `7 * W` matches):**
    - Rebuttal close ALWAYS precedes effective dispute close by at least `W`.
    - Effective dispute close ALWAYS precedes `claim_window_end` by at least `W`.
    - Effective late-mirror open NEVER exceeds effective dispute close.
    - Refund timeout ALWAYS opens at least `2 * skew` after `claim_window_end`
      (hence strictly after `effective_dispute_close_deadline` by at least `W + 2 * skew`). -/
theorem deadline_schedule_general_ordering
    (m : CoreXMatch) (max_claim_window_secs skew_margin_secs : Std.U32)
    (step_count : Std.U8)
    {d_lo d_reb d_disp : Std.I64} {d_ref : Std.I128}
    (hlo : effective_late_mirror_open_deadline m step_count = ok (core.result.Result.Ok d_lo))
    (hreb : effective_rebuttal_close_deadline m = ok (core.result.Result.Ok d_reb))
    (hdisp : effective_dispute_close_deadline m = ok (core.result.Result.Ok d_disp))
    (href : compute_refund_timeout_opens_at m.match_deadline max_claim_window_secs
              skew_margin_secs m.claim_window_end = ok (core.result.Result.Ok d_ref)) :
    d_lo.val ≤ d_disp.val ∧
    d_reb.val + (m.claim_window_secs.val : ℤ) ≤ d_disp.val ∧
    d_disp.val + (m.claim_window_secs.val : ℤ) ≤ m.claim_window_end.val ∧
    m.claim_window_end.val + 2 * (skew_margin_secs.val : ℤ) ≤ d_ref.val ∧
    d_disp.val + (m.claim_window_secs.val : ℤ) + 2 * (skew_margin_secs.val : ℤ) ≤ d_ref.val := by
  have h1 := ok_val_of_res_spec (effective_late_mirror_open_deadline_spec m step_count) hlo
  have h2 := ok_val_of_res_spec (effective_rebuttal_close_deadline_spec m) hreb
  have h3 := ok_val_of_res_spec (effective_dispute_close_deadline_spec m) hdisp
  obtain ⟨r, hr_eq, hr_val⟩ := compute_refund_timeout_opens_at_spec
    m.match_deadline max_claim_window_secs skew_margin_secs m.claim_window_end
  rw [href] at hr_eq
  have hr1 : core.result.Result.Ok d_ref = core.result.Result.Ok r := ok_inj hr_eq
  injection hr1 with hr2
  subst hr2
  omega

/-- **Strict Unified 8-Window Chronological Schedule (for all post-upgrade matches locked via
    `plan_lock_tranche`, where `claim_window_end = D + 8 * W` and `2 * skew < W ≤ max_W`):**
    For every non-terminal step `k ≤ 3`, EVERY stage is strictly separated by at least `W`
    (with `W > 2 * skew > 0`):
    `step(k) + W = eff_late_open(k)`,
    `eff_late_open(k) + W ≤ eff_rebut (= D + 6*W)`,
    `eff_rebut + W = eff_disp (= D + 7*W)`,
    `eff_disp + W = claim_window_end (= D + 8*W)`,
    `claim_window_end + 2 * skew ≤ refund_timeout_opens_at`. -/
theorem deadline_schedule_fresh_strict_ordering
    (m : CoreXMatch) (max_claim_window_secs skew_margin_secs : Std.U32)
    (step_count : Std.U8)
    (hce : m.claim_window_end.val = m.match_deadline.val + 8 * (m.claim_window_secs.val : ℤ))
    (hw_pos : 2 * skew_margin_secs.val < m.claim_window_secs.val)
    (_hw_le : m.claim_window_secs.val ≤ max_claim_window_secs.val)
    (hskew_pos : 0 < skew_margin_secs.val)
    (hk : step_count.val ≤ 3)
    {d_step d_lo d_reb d_disp : Std.I64} {d_ref : Std.I128}
    (hstep : step_claim_deadline m.match_deadline m.claim_window_secs step_count =
      ok (core.result.Result.Ok d_step))
    (hlo : effective_late_mirror_open_deadline m step_count = ok (core.result.Result.Ok d_lo))
    (hreb : effective_rebuttal_close_deadline m = ok (core.result.Result.Ok d_reb))
    (hdisp : effective_dispute_close_deadline m = ok (core.result.Result.Ok d_disp))
    (href : compute_refund_timeout_opens_at m.match_deadline max_claim_window_secs
              skew_margin_secs m.claim_window_end = ok (core.result.Result.Ok d_ref)) :
    d_step.val + (m.claim_window_secs.val : ℤ) = d_lo.val ∧
    d_lo.val + (m.claim_window_secs.val : ℤ) ≤ d_reb.val ∧
    d_reb.val + (m.claim_window_secs.val : ℤ) = d_disp.val ∧
    d_disp.val + (m.claim_window_secs.val : ℤ) = m.claim_window_end.val ∧
    m.claim_window_end.val + 2 * (skew_margin_secs.val : ℤ) ≤ d_ref.val ∧
    d_step.val < d_lo.val ∧ d_lo.val < d_reb.val ∧ d_reb.val < d_disp.val ∧
    d_disp.val < m.claim_window_end.val ∧ m.claim_window_end.val < d_ref.val := by
  have hs := ok_val_of_res_spec (step_claim_deadline_spec m.match_deadline m.claim_window_secs step_count) hstep
  have h1 := ok_val_of_res_spec (effective_late_mirror_open_deadline_spec m step_count) hlo
  have h2 := ok_val_of_res_spec (effective_rebuttal_close_deadline_spec m) hreb
  have h3 := ok_val_of_res_spec (effective_dispute_close_deadline_spec m) hdisp
  obtain ⟨r, hr_eq, hr_val⟩ := compute_refund_timeout_opens_at_spec
    m.match_deadline max_claim_window_secs skew_margin_secs m.claim_window_end
  rw [href] at hr_eq
  have hr1 : core.result.Result.Ok d_ref = core.result.Result.Ok r := ok_inj hr_eq
  injection hr1 with hr2
  subst hr2
  have hlin : ((step_count.val : ℤ) + 2) * (m.claim_window_secs.val : ℤ) =
      ((step_count.val : ℤ) + 1) * (m.claim_window_secs.val : ℤ) + (m.claim_window_secs.val : ℤ) := by
    have : ((step_count.val : ℤ) + 2) = ((step_count.val : ℤ) + 1) + 1 := by omega
    rw [this, Int.add_mul, Int.one_mul]
  have h5 : ((step_count.val : ℤ) + 2) * (m.claim_window_secs.val : ℤ) ≤
      5 * (m.claim_window_secs.val : ℤ) := by
    have hk5 : (step_count.val : ℤ) + 2 ≤ 5 := by omega
    exact Int.mul_le_mul_of_nonneg_right hk5 (by omega)
  omega

/-- Monotonicity of `step_claim_deadline` in `step_count`. -/
theorem step_claim_deadline_mono
    (match_deadline : Std.I64) (claim_window_secs : Std.U32)
    (k1 k2 : Std.U8) (hlt : k1.val < k2.val)
    {d1 d2 : Std.I64}
    (h1 : step_claim_deadline match_deadline claim_window_secs k1 = ok (core.result.Result.Ok d1))
    (h2 : step_claim_deadline match_deadline claim_window_secs k2 = ok (core.result.Result.Ok d2)) :
    d1.val + (claim_window_secs.val : ℤ) ≤ d2.val := by
  have hs1 := ok_val_of_res_spec (step_claim_deadline_spec match_deadline claim_window_secs k1) h1
  have hs2 := ok_val_of_res_spec (step_claim_deadline_spec match_deadline claim_window_secs k2) h2
  have hdiff : ((k1.val : ℤ) + 1) * (claim_window_secs.val : ℤ) + (claim_window_secs.val : ℤ) ≤
      ((k2.val : ℤ) + 1) * (claim_window_secs.val : ℤ) := by
    have : (k1.val : ℤ) + 2 ≤ (k2.val : ℤ) + 1 := by omega
    nlinarith
  omega

/-! ## 5. Tier 1 — Arithmetic, Quote Freshness, & Exact 9-Outcome Payoff Conservation -/

/-- Exact specification of `mul_div_u64`: `some r` implies `denom > 0` and
    `r = floor(a * b / denom)`. -/
theorem mul_div_u64_spec (a b denom : Std.U64) :
    mul_div_u64 a b denom ⦃ optPost fun r =>
      denom.val ≠ 0 ∧ r.val = (a.val * b.val) / denom.val ⦄ := by
  unfold mul_div_u64
  by_cases h0 : denom = 0#u64
  · simp [h0]
  · simp only [h0, ↓reduceIte, lift, bind_ok]
    have hd_ne : denom.val ≠ 0 := fun hv => h0 (UScalar.eq_of_val_eq (by simpa using hv))
    step_opt (u128_checked_mul_opt _ _)
    intro prod hprod
    step_opt (u128_checked_div_opt _ _)
    intro quot ⟨_, hquot⟩
    by_cases hgt : quot > UScalar.cast .U128 core.num.U64.MAX
    · simp [hgt]
    · simp only [hgt, ↓reduceIte, WP.spec_ok, optPost_some]
      have hmax_u64 : (core.num.U64.MAX : Std.U64).val = 2 ^ 64 - 1 := by decide
      have hle : quot.val ≤ 2 ^ 64 - 1 := by
        have hnot : ¬ ((UScalar.cast .U128 core.num.U64.MAX).val < quot.val) := by
          simpa [gt_iff_lt] using hgt
        rw [u64_cast_u128_val, hmax_u64] at hnot
        omega
      rw [u128_cast_u64_val quot hle, hquot, hprod,
        u64_cast_u128_val, u64_cast_u128_val, u64_cast_u128_val]
      exact ⟨hd_ne, rfl⟩

/-- Completeness of `mul_div_u64` whenever `0 < denom` and `b ≤ denom`: always succeeds
    with `r = (a * b) / denom ≤ a`. -/
theorem mul_div_u64_ok_of_le (a b denom : Std.U64)
    (hd : 0 < denom.val) (hle : b.val ≤ denom.val) :
    ∃ r, mul_div_u64 a b denom = ok (some r) ∧
      r.val = (a.val * b.val) / denom.val ∧ r.val ≤ a.val := by
  unfold mul_div_u64
  have hd_ne : denom ≠ 0#u64 := fun h => by subst h; simp at hd
  simp only [hd_ne, ↓reduceIte, lift, bind_ok]
  have ha := u64_val_lt a
  have hb := u64_val_lt b
  have hprod_le : (UScalar.cast .U128 a).val * (UScalar.cast .U128 b).val ≤ 2 ^ 128 - 1 := by
    rw [u64_cast_u128_val, u64_cast_u128_val]
    have h1 : a.val ≤ 2 ^ 64 - 1 := by omega
    have h2 : b.val ≤ 2 ^ 64 - 1 := by omega
    calc a.val * b.val ≤ (2 ^ 64 - 1) * (2 ^ 64 - 1) := Nat.mul_le_mul h1 h2
      _ ≤ 2 ^ 128 - 1 := by decide
  obtain ⟨prod, hprod_eq, hprod_val⟩ := u128_checked_mul_some hprod_le
  rw [hprod_eq]
  simp only [xchain_core.core.option.Option.Insts.CoreOpsTry_traitTry.branch, bind_ok]
  rw [u64_cast_u128_val, u64_cast_u128_val] at hprod_val
  have hdenom_ne : (UScalar.cast .U128 denom).val ≠ 0 := by rw [u64_cast_u128_val]; omega
  obtain ⟨quot, hquot_eq, hquot_val⟩ := u128_checked_div_some (a := prod) hdenom_ne
  rw [hquot_eq]
  simp only [bind_ok]
  rw [hprod_val, u64_cast_u128_val] at hquot_val
  have hq_le_a : quot.val ≤ a.val := by
    rw [hquot_val]
    have hmul : a.val * b.val ≤ a.val * denom.val := Nat.mul_le_mul_left a.val hle
    calc (a.val * b.val) / denom.val ≤ (a.val * denom.val) / denom.val := Nat.div_le_div_right hmul
      _ = a.val := Nat.mul_div_cancel a.val hd
  have hmax_u64 : (core.num.U64.MAX : Std.U64).val = 2 ^ 64 - 1 := by decide
  have hnotgt : ¬ (quot > UScalar.cast .U128 core.num.U64.MAX) := by
    intro hgt
    have hgt' : (UScalar.cast .U128 core.num.U64.MAX).val < quot.val := by simpa [gt_iff_lt] using hgt
    rw [u64_cast_u128_val, hmax_u64] at hgt'
    omega
  simp only [hnotgt, ↓reduceIte]
  refine ⟨UScalar.cast .U64 quot, rfl, ?_, ?_⟩
  · rw [u128_cast_u64_val quot (by omega), hquot_val]
  · rw [u128_cast_u64_val quot (by omega)]; exact hq_le_a

/-- Exact bidirectional specification of `checked_tranche_u64`. -/
theorem checked_tranche_u64_spec (tranche : Std.U128) :
    checked_tranche_u64 tranche ⦃ resPostBoth
      (fun r => tranche.val ≤ 2 ^ 64 - 1 ∧ r.val = tranche.val)
      (fun e => e = XChainCoreError.TrancheTooLarge ∧ 2 ^ 64 - 1 < tranche.val) ⦄ := by
  unfold checked_tranche_u64
  simp only [lift, bind_ok]
  have hmax_u64 : (core.num.U64.MAX : Std.U64).val = 2 ^ 64 - 1 := by decide
  by_cases hgt : tranche > UScalar.cast .U128 core.num.U64.MAX
  · simp only [hgt, ↓reduceIte, WP.spec_ok, resPostBoth_err]
    have hgt' : (UScalar.cast .U128 core.num.U64.MAX).val < tranche.val := by
      simpa [gt_iff_lt] using hgt
    rw [u64_cast_u128_val, hmax_u64] at hgt'
    exact ⟨trivial, hgt'⟩
  · simp only [hgt, ↓reduceIte, WP.spec_ok, resPostBoth_ok]
    have hle : tranche.val ≤ 2 ^ 64 - 1 := by
      have : ¬ ((UScalar.cast .U128 core.num.U64.MAX).val < tranche.val) := by
        simpa [gt_iff_lt] using hgt
      rw [u64_cast_u128_val, hmax_u64] at this
      omega
    exact ⟨hle, u128_cast_u64_val tranche hle⟩

/-- Exact specification of `check_quote_freshness`: succeeds iff
    `quote_timestamp + quote_max_age_secs >= max(anchor_time, 0)`. -/
theorem check_quote_freshness_spec
    (quote_timestamp : Std.U64) (quote_max_age_secs : Std.U32) (anchor_time : Std.I64) :
    check_quote_freshness quote_timestamp quote_max_age_secs anchor_time ⦃ resPost fun _ =>
      ((quote_timestamp.val : ℤ) + (quote_max_age_secs.val : ℤ)) ≥ max anchor_time.val 0 ⦄ := by
  unfold check_quote_freshness
  simp only [lift, bind_ok]
  step_ok_or (u128_checked_add_opt _ _)
  intro vu hvu
  rw [u64_cast_u128_val, u32_cast_u128_val] at hvu
  by_cases hle : anchor_time <= 0#i64
  · simp only [hle, ↓reduceIte, bind_ok]
    have ha : anchor_time.val ≤ 0 := by simpa using hle
    by_cases hge : vu >= 0#u128
    · simp only [hge, ↓reduceIte, WP.spec_ok, resPost_ok]; omega
    · simp [hge]
  · simp only [hle, ↓reduceIte, bind_ok]
    have ha : 0 < anchor_time.val := by
      have : ¬ (anchor_time.val ≤ 0) := by simpa using hle
      omega
    by_cases hge : vu >= IScalar.hcast .U128 anchor_time
    · simp only [hge, ↓reduceIte, WP.spec_ok, resPost_ok]
      have hge' : (IScalar.hcast .U128 anchor_time).val ≤ vu.val := by simpa [ge_iff_le] using hge
      rw [i64_hcast_u128_val anchor_time (by omega)] at hge'
      omega
    · simp [hge]

/-- Exact conservation and routing specification of `route_xleg_prize_for_tournament`. -/
theorem route_xleg_prize_for_tournament_spec
    (to_treasury to_prize : Std.U64) (tournament_finalized : Bool) :
    route_xleg_prize_for_tournament to_treasury to_prize tournament_finalized ⦃ resPost fun p =>
      p.1.val + p.2.val = to_treasury.val + to_prize.val ∧
      (tournament_finalized = true → p.1.val = to_treasury.val + to_prize.val ∧ p.2.val = 0) ∧
      (tournament_finalized = false → p.1 = to_treasury ∧ p.2 = to_prize) ⦄ := by
  unfold route_xleg_prize_for_tournament
  cases tournament_finalized with
  | false =>
    simp
  | true =>
    simp only [↓reduceIte, lift, bind_ok]
    step_ok_or (u64_checked_add_opt _ _)
    intro comb hcomb
    simp only [WP.spec_ok, resPost_ok]
    have h0 : (0#u64 : Std.U64).val = 0 := by decide
    exact ⟨by omega, fun _ => ⟨hcomb, h0⟩, fun h => Bool.noConfusion h⟩

/-- **Exact 9-Outcome Payoff Conservation & Per-Outcome Semantics (`compute_xleg_payoff`):**
    Every successful payoff split strictly conserves `stake + tranche`, bounds all legs,
    draws from the locked tranche ONLY on `WinAll`, reimburses the pool ONLY on `LoseAll`,
    and matches the exact 9-outcome payoff table. -/
theorem compute_xleg_payoff_spec
    (outcome : XOutcomeCore) (local_is_p1 : Bool)
    (stake tranche : Std.U64) (treasury_split_bps : Std.U16) :
    compute_xleg_payoff outcome local_is_p1 stake tranche treasury_split_bps ⦃ resPost fun s =>
      0 < stake.val ∧
      2000 ≤ treasury_split_bps.val ∧ treasury_split_bps.val ≤ 8000 ∧
      stake.val + tranche.val < 2 ^ 64 ∧
      -- Exact conservation of stake + tranche:
      s.to_player.val + s.to_treasury.val + s.to_prize.val +
        s.to_pool_reimburse.val + s.tranche_released.val = stake.val + tranche.val ∧
      -- Exact WinAll vs non-WinAll float consumption:
      (isWinAllBool outcome local_is_p1 = true →
        s.to_player.val = stake.val + tranche.val ∧
        s.to_treasury.val = 0 ∧ s.to_prize.val = 0 ∧
        s.to_pool_reimburse.val = 0 ∧ s.tranche_released.val = 0) ∧
      (isWinAllBool outcome local_is_p1 = false →
        s.tranche_released.val = tranche.val ∧
        s.to_player.val + s.to_treasury.val + s.to_prize.val + s.to_pool_reimburse.val = stake.val) ∧
      -- Exact LoseAll vs non-LoseAll pool reimbursement:
      (isLoseAllBool outcome local_is_p1 = true →
        s.to_player.val = 0 ∧ s.to_treasury.val = 0 ∧ s.to_prize.val = 0 ∧
        s.to_pool_reimburse.val = stake.val ∧ s.tranche_released.val = tranche.val) ∧
      (isLoseAllBool outcome local_is_p1 = false → s.to_pool_reimburse.val = 0) ∧
      -- Tranche released never exceeds locked tranche, and player payoff ≥ tranche consumed:
      s.tranche_released.val ≤ tranche.val ∧
      tranche.val - s.tranche_released.val ≤ s.to_player.val ⦄ := by
  unfold compute_xleg_payoff
  by_cases hs0 : stake = 0#u64
  · simp [hs0]
  · simp only [hs0, ↓reduceIte]
    have hs_pos : 0 < stake.val := by
      by_contra h
      exact hs0 (UScalar.eq_of_val_eq (by simp; omega))
    by_cases hmin : treasury_split_bps < MIN_TREASURY_SPLIT_BPS
    · simp [hmin]
    · simp only [hmin, ↓reduceIte]
      have hbps_lo : 2000 ≤ treasury_split_bps.val := by
        have hlo : (MIN_TREASURY_SPLIT_BPS : Std.U16).val = 2000 := by
          unfold MIN_TREASURY_SPLIT_BPS; decide
        have : ¬ (treasury_split_bps.val < 2000) := by simpa [hlo] using hmin
        omega
      by_cases hmax : treasury_split_bps > MAX_TREASURY_SPLIT_BPS
      · simp [hmax]
      · simp only [hmax, ↓reduceIte, lift, bind_ok]
        have hbps_hi : treasury_split_bps.val ≤ 8000 := by
          have hhi : (MAX_TREASURY_SPLIT_BPS : Std.U16).val = 8000 := by
            unfold MAX_TREASURY_SPLIT_BPS; decide
          have : ¬ (8000 < treasury_split_bps.val) := by simpa [gt_iff_lt, hhi] using hmax
          omega
        step_ok_or (u64_checked_add_opt stake tranche)
        intro total_win htw
        have htw_lt : stake.val + tranche.val < 2 ^ 64 := by
          have := u64_val_lt total_win; omega
        step_ok_or (u64_checked_div_opt stake 2#u64)
        intro half ⟨_, hhalf⟩
        step_ok_or (u64_checked_sub_opt stake half)
        intro half_forfeit ⟨hhf_le, hhf⟩
        step_m_ok_or (mul_div_u64_spec half_forfeit (UScalar.cast .U64 treasury_split_bps) BPS_DENOMINATOR)
        intro half_treas ⟨_, hht⟩
        step_ok_or (u64_checked_sub_opt half_forfeit half_treas)
        intro half_prize ⟨hhp_le, hhp⟩
        step_m_ok_or (mul_div_u64_spec stake (UScalar.cast .U64 treasury_split_bps) BPS_DENOMINATOR)
        intro full_treas ⟨_, hft⟩
        step_ok_or (u64_checked_sub_opt stake full_treas)
        intro full_prize ⟨hfp_le, hfp⟩
        have h0 : (0#u64 : Std.U64).val = 0 := by decide
        refine WP.spec_bind (Pₘ := fun t : Std.U64 × Std.U64 × Std.U64 × Std.U64 × Std.U64 =>
            let (i, i1, i2, i3, i4) := t
            i.val + i1.val + i2.val + i3.val + i4.val = stake.val + tranche.val ∧
            (isWinAllBool outcome local_is_p1 = true →
              i.val = stake.val + tranche.val ∧ i1.val = 0 ∧ i2.val = 0 ∧ i3.val = 0 ∧ i4.val = 0) ∧
            (isWinAllBool outcome local_is_p1 = false →
              i4.val = tranche.val ∧ i.val + i1.val + i2.val + i3.val = stake.val) ∧
            (isLoseAllBool outcome local_is_p1 = true →
              i.val = 0 ∧ i1.val = 0 ∧ i2.val = 0 ∧ i3.val = stake.val ∧ i4.val = tranche.val) ∧
            (isLoseAllBool outcome local_is_p1 = false → i3.val = 0) ∧
            i4.val ≤ tranche.val ∧ tranche.val - i4.val ≤ i.val) ?_ ?_
        · cases outcome <;> cases local_is_p1 <;>
            simp only [↓reduceIte, Bool.false_eq_true, bind_ok, uncurry, WP.spec_ok,
              isWinAllBool, isLoseAllBool, h0, Bool.not_true, Bool.not_false] <;>
            refine ⟨by omega, ?_, ?_, ?_, ?_, by omega, by omega⟩ <;>
            intro h <;> cases h <;>
            (repeat' constructor) <;> omega
        · rintro ⟨i, i1, i2, i3, i4⟩ hprops
          dsimp only [uncurry] at hprops ⊢
          step_ok_or (u64_checked_add_opt i i1)
          intro _ _
          step_ok_or (u64_checked_add_opt _ i2)
          intro _ _
          step_ok_or (u64_checked_add_opt _ i3)
          intro _ _
          step_ok_or (u64_checked_add_opt _ i4)
          intro v10 _
          dsimp only
          split_ifs
          · simp
          · simp only [WP.spec_ok, resPost_ok]
            exact ⟨hs_pos, hbps_lo, hbps_hi, htw_lt, hprops⟩

/-- **Completeness of `compute_xleg_payoff`:** Valid inputs (`stake > 0`, `2000 ≤ bps ≤ 8000`,
    `stake + tranche ≤ U64.max`) ALWAYS succeed with no spurious overflow! -/
theorem compute_xleg_payoff_complete
    (outcome : XOutcomeCore) (local_is_p1 : Bool)
    (stake tranche : Std.U64) (treasury_split_bps : Std.U16)
    (hs : 0 < stake.val)
    (hlo : 2000 ≤ treasury_split_bps.val) (hhi : treasury_split_bps.val ≤ 8000)
    (hsum : stake.val + tranche.val ≤ 2 ^ 64 - 1) :
    ∃ s, compute_xleg_payoff outcome local_is_p1 stake tranche treasury_split_bps =
      ok (core.result.Result.Ok s) := by
  unfold compute_xleg_payoff
  have hs0 : stake ≠ 0#u64 := fun h => by subst h; simp at hs
  have hmin : ¬ (treasury_split_bps < MIN_TREASURY_SPLIT_BPS) := by
    have : (MIN_TREASURY_SPLIT_BPS : Std.U16).val = 2000 := by unfold MIN_TREASURY_SPLIT_BPS; decide
    simp [this]; omega
  have hmax : ¬ (treasury_split_bps > MAX_TREASURY_SPLIT_BPS) := by
    have : (MAX_TREASURY_SPLIT_BPS : Std.U16).val = 8000 := by unfold MAX_TREASURY_SPLIT_BPS; decide
    simp [gt_iff_lt, this]; omega
  simp only [hs0, hmin, hmax, ↓reduceIte, lift, bind_ok]
  obtain ⟨tw, htw_eq, htw_val⟩ := u64_checked_add_some hsum
  rw [htw_eq]; simp only [core.option.Option.ok_or, core.result.Result.Insts.CoreOpsTry.branch, bind_ok]
  obtain ⟨half, hhalf_eq, hhalf_val⟩ := u64_checked_div_some (a := stake) (b := 2#u64) (by decide)
  rw [hhalf_eq]; simp only [bind_ok]
  have h2val : (2#u64 : Std.U64).val = 2 := by decide
  rw [h2val] at hhalf_val
  have hhalf_le : half.val ≤ stake.val := by rw [hhalf_val]; exact Nat.div_le_self _ _
  obtain ⟨hf, hhf_eq, hhf_val⟩ := u64_checked_sub_some hhalf_le
  rw [hhf_eq]; simp only [bind_ok]
  have hbps_den : (BPS_DENOMINATOR : Std.U64).val = 10000 := by unfold BPS_DENOMINATOR; decide
  have hbps_le : (UScalar.cast .U64 treasury_split_bps).val ≤ BPS_DENOMINATOR.val := by
    rw [u16_cast_u64_val, hbps_den]; omega
  obtain ⟨ht, hht_eq, _, hht_le⟩ := mul_div_u64_ok_of_le hf (UScalar.cast .U64 treasury_split_bps)
    BPS_DENOMINATOR (by omega) hbps_le
  rw [hht_eq]; simp only [bind_ok]
  obtain ⟨hp, hhp_eq, hhp_val⟩ := u64_checked_sub_some hht_le
  rw [hhp_eq]; simp only [bind_ok]
  obtain ⟨ft, hft_eq, _, hft_le⟩ := mul_div_u64_ok_of_le stake (UScalar.cast .U64 treasury_split_bps)
    BPS_DENOMINATOR (by omega) hbps_le
  rw [hft_eq]; simp only [bind_ok]
  obtain ⟨fp, hfp_eq, hfp_val⟩ := u64_checked_sub_some hft_le
  rw [hfp_eq]; simp only [bind_ok]
  have h0 : (0#u64 : Std.U64).val = 0 := by decide
  suffices hspec :
      (do
        let (i, i1, i2, i3, i4) ←
          match outcome with
          | XOutcomeCore.HomogBothCorrect => ok (stake, 0#u64, 0#u64, 0#u64, tranche)
          | XOutcomeCore.HomogP1Correct =>
            do
            let (i5, i6, i7) ← if local_is_p1 then ok (half, ht, hp) else ok (0#u64, ft, fp)
            ok (i5, i6, i7, 0#u64, tranche)
          | XOutcomeCore.HomogP2Correct =>
            do
            let (i5, i6, i7) ← if local_is_p1 then ok (0#u64, ft, fp) else ok (half, ht, hp)
            ok (i5, i6, i7, 0#u64, tranche)
          | XOutcomeCore.BothWrong => ok (0#u64, ft, fp, 0#u64, tranche)
          | XOutcomeCore.HeteroP1Wins =>
            do
            let (i5, i6, i7) ← if local_is_p1 then ok (tw, 0#u64, 0#u64) else ok (0#u64, stake, tranche)
            ok (i5, 0#u64, 0#u64, i6, i7)
          | XOutcomeCore.HeteroP2Wins =>
            do
            let (i5, i6, i7) ← if local_is_p1 then ok (0#u64, stake, tranche) else ok (tw, 0#u64, 0#u64)
            ok (i5, 0#u64, 0#u64, i6, i7)
          | XOutcomeCore.TimeoutP1Wins =>
            do
            let (i5, i6, i7) ← if local_is_p1 then ok (tw, 0#u64, 0#u64) else ok (0#u64, stake, tranche)
            ok (i5, 0#u64, 0#u64, i6, i7)
          | XOutcomeCore.TimeoutP2Wins =>
            do
            let (i5, i6, i7) ← if local_is_p1 then ok (0#u64, stake, tranche) else ok (tw, 0#u64, 0#u64)
            ok (i5, 0#u64, 0#u64, i6, i7)
          | XOutcomeCore.TimeoutBothForfeit => ok (0#u64, ft, fp, 0#u64, tranche)
        let r7 ← core.option.Option.ok_or (U64.checked_add i i1) XChainCoreError.ArithmeticOverflow
        let cf7 ← core.result.Result.Insts.CoreOpsTry.branch r7
        match cf7 with
        | core.ops.control_flow.ControlFlow.Continue val7 =>
          let r8 ← core.option.Option.ok_or (U64.checked_add val7 i2) XChainCoreError.ArithmeticOverflow
          let cf8 ← core.result.Result.Insts.CoreOpsTry.branch r8
          match cf8 with
          | core.ops.control_flow.ControlFlow.Continue val8 =>
            let r9 ← core.option.Option.ok_or (U64.checked_add val8 i3) XChainCoreError.ArithmeticOverflow
            let cf9 ← core.result.Result.Insts.CoreOpsTry.branch r9
            match cf9 with
            | core.ops.control_flow.ControlFlow.Continue val9 =>
              let r10 ← core.option.Option.ok_or (U64.checked_add val9 i4) XChainCoreError.ArithmeticOverflow
              let cf10 ← core.result.Result.Insts.CoreOpsTry.branch r10
              match cf10 with
              | core.ops.control_flow.ControlFlow.Continue val10 =>
                if val10 != tw
                then ok (core.result.Result.Err XChainCoreError.ArithmeticOverflow)
                else ok (core.result.Result.Ok
                  ({ to_player := i, to_treasury := i1, to_prize := i2,
                     to_pool_reimburse := i3, tranche_released := i4 } : XLegSplitCore))
              | core.ops.control_flow.ControlFlow.Break residual =>
                core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                  XLegSplitCore (core.convert.FromSame XChainCoreError) residual
            | core.ops.control_flow.ControlFlow.Break residual =>
              core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                XLegSplitCore (core.convert.FromSame XChainCoreError) residual
          | core.ops.control_flow.ControlFlow.Break residual =>
            core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
              XLegSplitCore (core.convert.FromSame XChainCoreError) residual
        | core.ops.control_flow.ControlFlow.Break residual =>
          core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
            XLegSplitCore (core.convert.FromSame XChainCoreError) residual)
      ⦃ r => ∃ s, r = core.result.Result.Ok s ⦄ by
    rcases spec_iff_exists_ok.mp hspec with ⟨r, hr, s, rfl⟩
    exact ⟨s, hr⟩
  refine WP.spec_bind (Pₘ := fun t : Std.U64 × Std.U64 × Std.U64 × Std.U64 × Std.U64 =>
      let (i, i1, i2, i3, i4) := t
      i.val + i1.val + i2.val + i3.val + i4.val = stake.val + tranche.val) ?_ ?_
  · cases outcome <;> cases local_is_p1 <;>
      simp only [↓reduceIte, Bool.false_eq_true, bind_ok, uncurry, WP.spec_ok, h0] <;> omega
  · rintro ⟨i, i1, i2, i3, i4⟩ htot
    dsimp only [uncurry] at htot ⊢
    obtain ⟨v7, hv7_eq, hv7_val⟩ := u64_checked_add_some (a := i) (b := i1) (by omega)
    rw [hv7_eq]; simp only [core.option.Option.ok_or, core.result.Result.Insts.CoreOpsTry.branch, bind_ok]
    obtain ⟨v8, hv8_eq, hv8_val⟩ := u64_checked_add_some (a := v7) (b := i2) (by omega)
    rw [hv8_eq]; simp only [bind_ok]
    obtain ⟨v9, hv9_eq, hv9_val⟩ := u64_checked_add_some (a := v8) (b := i3) (by omega)
    rw [hv9_eq]; simp only [bind_ok]
    obtain ⟨v10, hv10_eq, hv10_val⟩ := u64_checked_add_some (a := v9) (b := i4) (by omega)
    rw [hv10_eq]; simp only [bind_ok]
    have heq : v10 = tw := UScalar.eq_of_val_eq (by omega)
    have hnotne : (v10 != tw) = false := by simp [heq]
    simp only [hnotne, Bool.false_eq_true, ↓reduceIte, WP.spec_ok]
    exact ⟨_, rfl⟩

/-- **Two-Leg Cross-Chain Operator Float Neutrality:**
    When opposite legs (`local_is_p1 = true` and `false`) settle to the same `outcome`,
    with each leg's locked tranche bounded by the opposite leg's player stake
    (`tranche_1 ≤ stake_2 ∧ tranche_2 ≤ stake_1`), the operator's combined net float
    delta `(reimburse_1 + reimburse_2) - (consumed_1 + consumed_2)` is ALWAYS `≥ 0`,
    and is EXACTLY `0` (zero-sum float balance!) when `tranche_1 = stake_2 ∧ tranche_2 = stake_1`. -/
theorem compute_xleg_payoff_two_leg_float_neutral
    (outcome : XOutcomeCore)
    (stake1 tranche1 stake2 tranche2 : Std.U64) (bps1 bps2 : Std.U16)
    {s1 s2 : XLegSplitCore}
    (h1 : compute_xleg_payoff outcome true stake1 tranche1 bps1 = ok (core.result.Result.Ok s1))
    (h2 : compute_xleg_payoff outcome false stake2 tranche2 bps2 = ok (core.result.Result.Ok s2))
    (hb1 : tranche1.val ≤ stake2.val) (hb2 : tranche2.val ≤ stake1.val) :
    (tranche1.val - s1.tranche_released.val) + (tranche2.val - s2.tranche_released.val) ≤
      s1.to_pool_reimburse.val + s2.to_pool_reimburse.val ∧
    (tranche1.val = stake2.val → tranche2.val = stake1.val →
      (tranche1.val - s1.tranche_released.val) + (tranche2.val - s2.tranche_released.val) =
        s1.to_pool_reimburse.val + s2.to_pool_reimburse.val) := by
  have p1 := ok_val_of_res_spec (compute_xleg_payoff_spec outcome true stake1 tranche1 bps1) h1
  have p2 := ok_val_of_res_spec (compute_xleg_payoff_spec outcome false stake2 tranche2 bps2) h2
  cases outcome <;>
    simp only [isWinAllBool, isLoseAllBool, Bool.not_true, Bool.not_false,
      false_implies, Bool.false_eq_true, Bool.true_eq_false,
      forall_const, true_and] at p1 p2 <;>
    omega

/-! ## 6. Tier 1 — Status Guards, Validators, & Pool/Match State-Machine Planners -/

/-- Pure predicate identifying terminal match statuses (`Settled | ClaimSettled | Refunded*`). -/
def isTerminalStatus : XMatchStatusCore → Bool
  | .Settled | .ClaimSettled | .RefundedNoCert | .RefundedTimeout => true
  | _ => false

/-- Pure predicate identifying active (locked-float-bearing) match statuses (`Locked | Claiming`). -/
def isActiveLockedStatus : XMatchStatusCore → Bool
  | .Locked | .Claiming => true
  | _ => false

theorem can_lock_xtranche_spec (m : CoreXMatch) :
    can_lock_xtranche m = ok (match m.status with | .Funded => true | _ => false) := by
  unfold can_lock_xtranche; cases m.status <;> rfl

theorem can_settle_xmatch_spec (m : CoreXMatch) :
    can_settle_xmatch m = ok (match m.status with
      | .Locked => true
      | .Claiming => !m.local_equivocated
      | _ => false) := by
  unfold can_settle_xmatch; cases m.status <;> cases m.local_equivocated <;> rfl

theorem can_close_xmatch_spec (s : XMatchStatusCore) :
    can_close_xmatch s = ok (isTerminalStatus s) := by
  unfold can_close_xmatch isTerminalStatus; cases s <;> rfl

theorem can_submit_counter_equivocation_spec (m : CoreXMatch) :
    can_submit_counter_equivocation m =
      ok (isActiveLockedStatus m.status && !m.counter_equivocated) := by
  unfold can_submit_counter_equivocation isActiveLockedStatus
  cases m.status <;> cases m.counter_equivocated <;> simp

theorem can_prove_local_equivocation_spec (m : CoreXMatch) :
    can_prove_local_equivocation m =
      ok (isActiveLockedStatus m.status && !m.local_equivocated) := by
  unfold can_prove_local_equivocation isActiveLockedStatus
  cases m.status <;> cases m.local_equivocated <;> simp

theorem validate_terminal_outcome_spec (outcome_kind step_count : Std.U8) :
    validate_terminal_outcome outcome_kind step_count ⦃ resPost fun o =>
      outcome_from_u8 outcome_kind = ok (some o) ∧
      (step_count.val = 4 ∨ isTimeoutBool o = true) ⦄ := by
  unfold validate_terminal_outcome
  have hspec : outcome_from_u8 outcome_kind ⦃ optPost fun o => outcome_from_u8 outcome_kind = ok (some o) ⦄ := by
    by_cases hle : outcome_kind.val ≤ 8
    · rcases (outcome_to_from_u8 outcome_kind).1 hle with ⟨o, ho, _⟩
      rw [ho]; simp
    · rw [(outcome_to_from_u8 outcome_kind).2 (by omega)]; simp
  step_m_ok_or hspec
  intro o ho
  by_cases hne : step_count != TERMINAL_STEP_COUNT
  · simp only [hne, ↓reduceIte, is_timeout_outcome_spec, bind_ok]
    cases ht : isTimeoutBool o with
    | false => simp
    | true => simp only [↓reduceIte]; open_res; exact ⟨ho, Or.inr ht⟩
  · simp only [hne, Bool.false_eq_true, ↓reduceIte]; open_res
    have hterm : (TERMINAL_STEP_COUNT : Std.U8).val = 4 := by unfold TERMINAL_STEP_COUNT; decide
    have heq : step_count = TERMINAL_STEP_COUNT := by
      have hfalse : (step_count != TERMINAL_STEP_COUNT) = false := by
        cases h : (step_count != TERMINAL_STEP_COUNT) <;> simp_all
      exact beq_iff_eq.mp (by simpa [bne] using hfalse)
    exact ⟨ho, Or.inl (by rw [heq, hterm])⟩

theorem validate_open_claim_step_spec (step_count : Std.U8) :
    validate_open_claim_step step_count ⦃ resPost fun _ => step_count.val ≤ 4 ⦄ := by
  unfold validate_open_claim_step
  have hterm : (TERMINAL_STEP_COUNT : Std.U8).val = 4 := by unfold TERMINAL_STEP_COUNT; decide
  by_cases hgt : step_count > TERMINAL_STEP_COUNT
  · simp [hgt]
  · simp only [hgt, ↓reduceIte, WP.spec_ok, resPost_ok]
    have : ¬ (4 < step_count.val) := by simpa [gt_iff_lt, hterm] using hgt
    omega

theorem validate_open_xclaim_window_spec
    (m : CoreXMatch) (pool : CoreXPool) (step_count : Std.U8) (now : Std.I64) :
    validate_open_xclaim_window m pool step_count now ⦃ resPost fun is_late =>
      m.status = XMatchStatusCore.Locked ∧
      m.local_equivocated = false ∧
      step_count.val ≤ 4 ∧
      now.val ≤ min (m.claim_window_end.val - (m.claim_window_secs.val : ℤ))
                    (m.match_deadline.val + 7 * (m.claim_window_secs.val : ℤ)) ∧
      (is_late = false →
        now.val ≤ m.match_deadline.val + ((step_count.val : ℤ) + 1) * (m.claim_window_secs.val : ℤ)) ∧
      (is_late = true →
        m.match_deadline.val + ((step_count.val : ℤ) + 1) * (m.claim_window_secs.val : ℤ) < now.val ∧
        now.val ≤ min (min (m.match_deadline.val + ((step_count.val : ℤ) + 2) * (m.claim_window_secs.val : ℤ))
                           (m.match_deadline.val + 6 * (m.claim_window_secs.val : ℤ)))
                      (min (m.claim_window_end.val - (m.claim_window_secs.val : ℤ))
                           (m.match_deadline.val + 7 * (m.claim_window_secs.val : ℤ)))) ⦄ := by
  unfold validate_open_xclaim_window
  cases hst : m.status with
  | None | Funded | Claiming | Settled | ClaimSettled | RefundedNoCert | RefundedTimeout =>
    simp [bind_ok, uncurry]
  | Locked =>
    simp only [bind_ok, uncurry, ↓reduceIte]
    cases hleq : m.local_equivocated with
    | true => simp
    | false =>
      simp only [Bool.false_eq_true, ↓reduceIte]
      step_res (validate_open_claim_step_spec step_count)
      intro _ hstep
      step_res (effective_dispute_close_deadline_spec { m with status := XMatchStatusCore.Locked })
      intro ed hed
      by_cases hgt_ed : now > ed
      · simp [hgt_ed]
      · simp only [hgt_ed, ↓reduceIte]
        have hle_ed : now.val ≤ ed.val := by
          have h1 : ¬ (ed.val < now.val) := by simpa [gt_iff_lt] using hgt_ed
          omega
        step_res (step_claim_deadline_spec m.match_deadline m.claim_window_secs step_count)
        intro sd ⟨_, hsd⟩
        by_cases hgt_sd : now > sd
        · simp only [hgt_sd, ↓reduceIte]
          have hlt_sd : sd.val < now.val := by simpa [gt_iff_lt] using hgt_sd
          step_res (effective_late_mirror_open_deadline_spec
            { m with status := XMatchStatusCore.Locked } step_count)
          intro lo ⟨_, hlo⟩
          by_cases hgt_lo : now > lo
          · simp [hgt_lo]
          · simp only [hgt_lo, ↓reduceIte]; open_res
            have hle_lo : now.val ≤ lo.val := by
              have h1 : ¬ (lo.val < now.val) := by simpa [gt_iff_lt] using hgt_lo
              omega
            refine ⟨trivial, trivial, hstep, by dsimp only at hed; omega, ?_, ?_⟩
            · intro hcontra; cases hcontra
            · intro _; dsimp only at hlo; exact ⟨by omega, by omega⟩
        · simp only [hgt_sd, ↓reduceIte]; open_res
          have hle_sd : now.val ≤ sd.val := by
            have h1 : ¬ (sd.val < now.val) := by simpa [gt_iff_lt] using hgt_sd
            omega
          refine ⟨trivial, trivial, hstep, by dsimp only at hed; omega, ?_, ?_⟩
          · intro _; omega
          · intro hcontra; cases hcontra

theorem validate_supersede_window_spec (m : CoreXMatch) (now : Std.I64) :
    validate_supersede_window m now ⦃ resPost fun _ =>
      m.status = XMatchStatusCore.Claiming ∧
      now.val ≤ min (m.claim_window_end.val - (m.claim_window_secs.val : ℤ))
                    (m.match_deadline.val + 7 * (m.claim_window_secs.val : ℤ)) ⦄ := by
  unfold validate_supersede_window
  cases hst : m.status with
  | None | Funded | Locked | Settled | ClaimSettled | RefundedNoCert | RefundedTimeout =>
    simp [bind_ok, uncurry]
  | Claiming =>
    simp only [bind_ok, uncurry, ↓reduceIte]
    step_res (effective_dispute_close_deadline_spec { m with status := XMatchStatusCore.Claiming })
    intro ed hed
    by_cases hgt : now > ed
    · simp [hgt]
    · simp only [hgt, ↓reduceIte]; open_res
      have hle : now.val ≤ ed.val := by
        have h1 : ¬ (ed.val < now.val) := by simpa [gt_iff_lt] using hgt
        omega
      dsimp only at hed
      exact ⟨trivial, by omega⟩

theorem validate_supersede_window_ok (m : CoreXMatch) (now : Std.I64)
    (hst : m.status = XMatchStatusCore.Claiming)
    (hlo1 : -(2 ^ 63 : ℤ) ≤ m.match_deadline.val + 7 * m.claim_window_secs.val)
    (hhi1 : m.match_deadline.val + 7 * m.claim_window_secs.val ≤ 2 ^ 63 - 1)
    (hlo2 : -(2 ^ 63 : ℤ) ≤ m.claim_window_end.val - m.claim_window_secs.val)
    (hhi2 : m.claim_window_end.val - m.claim_window_secs.val ≤ 2 ^ 63 - 1)
    (hnow : now.val ≤ min (m.claim_window_end.val - (m.claim_window_secs.val : ℤ))
                          (m.match_deadline.val + 7 * (m.claim_window_secs.val : ℤ))) :
    validate_supersede_window m now = ok (core.result.Result.Ok ()) := by
  unfold validate_supersede_window
  rw [hst]
  simp only [bind_ok, uncurry, ↓reduceIte]
  obtain ⟨ed, hed_eq, hed_val⟩ := effective_dispute_close_deadline_ok
    { m with status := XMatchStatusCore.Claiming } hlo1 hhi1 hlo2 hhi2
  rw [hed_eq]
  simp only [core.result.Result.Insts.CoreOpsTry.branch, bind_ok]
  dsimp only at hed_val
  have hnotgt : ¬ (now > ed) := by
    intro hgt
    have hgt' : ed.val < now.val := by simpa [gt_iff_lt] using hgt
    omega
  simp [hnotgt]

theorem validate_supersede_step_spec (m : CoreXMatch) (step_count : Std.U8) :
    validate_supersede_step m step_count ⦃ resPost fun _ =>
      m.local_equivocated = false ∧
      m.best_step_count ≠ EQUIVOCATION_FINAL_STEP ∧
      m.best_step_count.val < step_count.val ∧
      step_count.val ≤ 4 ⦄ := by
  unfold validate_supersede_step
  cases hleq : m.local_equivocated with
  | true => simp
  | false =>
    simp only [Bool.false_eq_true, ↓reduceIte]
    by_cases heq : m.best_step_count = EQUIVOCATION_FINAL_STEP
    · simp [heq]
    · simp only [heq, ↓reduceIte]
      by_cases hle : step_count <= m.best_step_count
      · simp [hle]
      · simp only [hle, ↓reduceIte]
        have hlt : m.best_step_count.val < step_count.val := by
          have h1 : ¬ (step_count.val ≤ m.best_step_count.val) := by simpa using hle
          omega
        by_cases hgt : step_count > TERMINAL_STEP_COUNT
        · simp [hgt]
        · simp only [hgt, ↓reduceIte]; open_res
          have hterm : (TERMINAL_STEP_COUNT : Std.U8).val = 4 := by
            unfold TERMINAL_STEP_COUNT; decide
          have hstep : step_count.val ≤ 4 := by
            have h1 : ¬ (4 < step_count.val) := by simpa [gt_iff_lt, hterm] using hgt
            omega
          exact ⟨trivial, heq, hlt, hstep⟩

theorem validate_supersede_step_ok (m : CoreXMatch) (step_count : Std.U8)
    (hleq : m.local_equivocated = false)
    (hlt : m.best_step_count.val < step_count.val)
    (hstep : step_count.val ≤ 4) :
    validate_supersede_step m step_count = ok (core.result.Result.Ok ()) := by
  unfold validate_supersede_step
  have heqf : (EQUIVOCATION_FINAL_STEP : Std.U8).val = 255 := by
    unfold EQUIVOCATION_FINAL_STEP; decide
  have hterm : (TERMINAL_STEP_COUNT : Std.U8).val = 4 := by
    unfold TERMINAL_STEP_COUNT; decide
  have hne : m.best_step_count ≠ EQUIVOCATION_FINAL_STEP := fun h => by
    have : m.best_step_count.val = 255 := by rw [h, heqf]
    omega
  have hnotle : ¬ (step_count <= m.best_step_count) := by
    intro h
    have h1 : step_count.val ≤ m.best_step_count.val := by simpa using h
    omega
  have hnotgt : ¬ (step_count > TERMINAL_STEP_COUNT) := by
    intro h
    have h1 : 4 < step_count.val := by simpa [gt_iff_lt, hterm] using h
    omega
  simp [hleq, hne, hnotle, hnotgt]

/-! ### Pool & Match Transition Planners -/

theorem plan_initialize_xpool_spec
    (max_tranche_lamports : Std.U64) (max_claim_window_secs skew_margin_secs : Std.U32) :
    plan_initialize_xpool max_tranche_lamports max_claim_window_secs skew_margin_secs
      ⦃ resPost fun p =>
        p.free_lamports = 0#u64 ∧
        p.locked_lamports = 0#u64 ∧
        p.max_tranche_lamports = max_tranche_lamports ∧
        p.max_claim_window_secs = max_claim_window_secs ∧
        p.skew_margin_secs = skew_margin_secs ∧
        0 < p.max_tranche_lamports.val ∧
        0 < p.skew_margin_secs.val ∧
        2 * p.skew_margin_secs.val < p.max_claim_window_secs.val ⦄ := by
  unfold plan_initialize_xpool
  by_cases hmt : max_tranche_lamports = 0#u64
  · simp [hmt]
  · simp only [hmt, ↓reduceIte]
    have hmt_pos : 0 < max_tranche_lamports.val := by
      by_contra h; exact hmt (UScalar.eq_of_val_eq (by simp; omega))
    by_cases hsk : skew_margin_secs = 0#u32
    · simp [hsk]
    · simp only [hsk, ↓reduceIte, lift, bind_ok]
      have hsk_pos : 0 < skew_margin_secs.val := by
        by_contra h; exact hsk (UScalar.eq_of_val_eq (by simp; omega))
      step_ok_or (u64_checked_mul_opt _ _)
      intro v2 hv2
      rw [u32_cast_u64_val] at hv2
      have h2 : (2#u64 : Std.U64).val = 2 := by decide
      rw [h2] at hv2
      by_cases hle : UScalar.cast .U64 max_claim_window_secs <= v2
      · simp [hle]
      · simp only [hle, ↓reduceIte]; open_res
        have hgt : v2.val < (UScalar.cast .U64 max_claim_window_secs).val := by
          have h1 : ¬ ((UScalar.cast .U64 max_claim_window_secs).val ≤ v2.val) := by simpa using hle
          omega
        rw [u32_cast_u64_val] at hgt
        exact ⟨rfl, rfl, rfl, rfl, rfl, hmt_pos, hsk_pos, by omega⟩

theorem plan_pool_deposit_spec (pool : CoreXPool) (amount : Std.U64) :
    plan_pool_deposit pool amount ⦃ resPost fun p =>
      0 < amount.val ∧
      p.free_lamports.val = pool.free_lamports.val + amount.val ∧
      p.locked_lamports = pool.locked_lamports ∧
      p.max_tranche_lamports = pool.max_tranche_lamports ∧
      p.max_claim_window_secs = pool.max_claim_window_secs ∧
      p.skew_margin_secs = pool.skew_margin_secs ⦄ := by
  unfold plan_pool_deposit
  by_cases ha : amount = 0#u64
  · simp [ha]
  · simp only [ha, ↓reduceIte, lift, bind_ok]
    have ha_pos : 0 < amount.val := by
      by_contra h; exact ha (UScalar.eq_of_val_eq (by simp; omega))
    step_ok_or (u64_checked_add_opt pool.free_lamports amount)
    intro nf hnf
    open_res
    exact ⟨ha_pos, hnf, rfl, rfl, rfl, rfl⟩

theorem plan_pool_withdraw_spec
    (pool : CoreXPool) (amount pool_lamports pool_rent_floor : Std.U64) :
    plan_pool_withdraw pool amount pool_lamports pool_rent_floor ⦃ resPost fun p =>
      amount.val ≤ pool.free_lamports.val ∧
      pool_rent_floor.val ≤ pool_lamports.val - amount.val ∧
      p.free_lamports.val = pool.free_lamports.val - amount.val ∧
      p.locked_lamports = pool.locked_lamports ∧
      p.max_tranche_lamports = pool.max_tranche_lamports ∧
      p.max_claim_window_secs = pool.max_claim_window_secs ∧
      p.skew_margin_secs = pool.skew_margin_secs ⦄ := by
  unfold plan_pool_withdraw
  by_cases hgt : amount > pool.free_lamports
  · simp [hgt]
  · simp only [hgt, ↓reduceIte, lift, bind_ok]
    have hle : amount.val ≤ pool.free_lamports.val := by
      have h1 : ¬ (pool.free_lamports.val < amount.val) := by simpa [gt_iff_lt] using hgt
      omega
    by_cases hlt : core.num.U64.saturating_sub pool_lamports amount < pool_rent_floor
    · simp [hlt]
    · simp only [hlt, ↓reduceIte]
      have hrent : pool_rent_floor.val ≤ pool_lamports.val - amount.val := by
        have h1 : ¬ ((core.num.U64.saturating_sub pool_lamports amount).val < pool_rent_floor.val) := by
          simpa using hlt
        rw [u64_saturating_sub_val] at h1
        omega
      step_ok_or (u64_checked_sub_opt pool.free_lamports amount)
      intro nf ⟨_, hnf⟩
      open_res
      exact ⟨hle, hrent, hnf, rfl, rfl, rfl, rfl⟩

private theorem max_fund_window_secs_eq : MAX_FUND_WINDOW_SECS = ok 604800#i64 := by
  unfold MAX_FUND_WINDOW_SECS
  have hmin : I64.min = -(2 ^ 63 : ℤ) := by simp [I64.min, I64.numBits]
  have hmax : I64.max = (2 ^ 63 - 1 : ℤ) := by simp [I64.max, I64.numBits]
  have h7 : (7#i64 : Std.I64).val = 7 := by decide
  have hd : (86400#i64 : Std.I64).val = 86400 := by decide
  refine eq_ok_of_spec_eq (WP.spec_mono (I64.mul_spec (x := 7#i64) (y := 86400#i64)
    (by rw [h7, hd, hmin]; omega) (by rw [h7, hd, hmax]; omega)) ?_)
  intro v hv
  apply IScalar.eq_of_val_eq
  have h6 : (604800#i64 : Std.I64).val = 604800 := by decide
  rw [hv, h7, hd, h6]
  decide

private theorem max_match_duration_secs_eq : MAX_MATCH_DURATION_SECS = ok 1209600#i64 := by
  unfold MAX_MATCH_DURATION_SECS
  have hmin : I64.min = -(2 ^ 63 : ℤ) := by simp [I64.min, I64.numBits]
  have hmax : I64.max = (2 ^ 63 - 1 : ℤ) := by simp [I64.max, I64.numBits]
  have h14 : (14#i64 : Std.I64).val = 14 := by decide
  have hd : (86400#i64 : Std.I64).val = 86400 := by decide
  refine eq_ok_of_spec_eq (WP.spec_mono (I64.mul_spec (x := 14#i64) (y := 86400#i64)
    (by rw [h14, hd, hmin]; omega) (by rw [h14, hd, hmax]; omega)) ?_)
  intro v hv
  apply IScalar.eq_of_val_eq
  have h12 : (1209600#i64 : Std.I64).val = 1209600 := by decide
  rw [hv, h14, hd, h12]
  decide

theorem plan_create_xmatch_spec
    (player_is_p1 : Bool) (stake_lamports : Std.U64)
    (fund_deadline match_deadline now : Std.I64) :
    plan_create_xmatch player_is_p1 stake_lamports fund_deadline match_deadline now
      ⦃ resPost fun m =>
        0 < m.stake_lamports.val ∧
        m.stake_lamports = stake_lamports ∧
        m.tranche_lamports = 0#u64 ∧
        m.fund_deadline = fund_deadline ∧
        m.match_deadline = match_deadline ∧
        now.val < fund_deadline.val ∧
        fund_deadline.val < match_deadline.val ∧
        fund_deadline.val ≤ now.val + 7 * 86400 ∧
        match_deadline.val ≤ now.val + 14 * 86400 ∧
        bitIsP1 m.flags = player_is_p1 ∧
        bitClaimExtended m.flags = false ∧
        bitLateMirror m.flags = false ∧
        bitMirrorClamped m.flags = false ∧
        m.local_equivocated = false ∧
        m.counter_equivocated = false ∧
        m.status = XMatchStatusCore.Funded ⦄ := by
  unfold plan_create_xmatch
  by_cases hs : stake_lamports = 0#u64
  · simp [hs]
  · simp only [hs, ↓reduceIte]
    have hs_pos : 0 < stake_lamports.val := by
      by_contra h; exact hs (UScalar.eq_of_val_eq (by simp; omega))
    by_cases hfd : fund_deadline <= now
    · simp [hfd]
    · simp only [hfd, ↓reduceIte]
      have hfd_gt : now.val < fund_deadline.val := by
        have h1 : ¬ (fund_deadline.val ≤ now.val) := by simpa using hfd
        omega
      by_cases hmd : match_deadline <= fund_deadline
      · simp [hmd]
      · simp only [hmd, ↓reduceIte]
        have hmd_gt : fund_deadline.val < match_deadline.val := by
          have h1 : ¬ (match_deadline.val ≤ fund_deadline.val) := by simpa using hmd
          omega
        rw [max_fund_window_secs_eq]
        simp only [lift, bind_ok]
        step_ok_or (i64_checked_add_opt now 604800#i64)
        intro vf hvf
        have h604800 : (604800#i64 : Std.I64).val = 604800 := by decide
        rw [h604800] at hvf
        by_cases hfg : fund_deadline > vf
        · simp [hfg]
        · simp only [hfg, ↓reduceIte, max_match_duration_secs_eq, bind_ok]
          have hfle : fund_deadline.val ≤ now.val + 7 * 86400 := by
            have h1 : ¬ (vf.val < fund_deadline.val) := by simpa [gt_iff_lt] using hfg
            omega
          step_ok_or (i64_checked_add_opt now 1209600#i64)
          intro vm hvm
          have h1209600 : (1209600#i64 : Std.I64).val = 1209600 := by decide
          rw [h1209600] at hvm
          by_cases hmg : match_deadline > vm
          · simp [hmg]
          · simp only [hmg, ↓reduceIte]
            have hmle : match_deadline.val ≤ now.val + 14 * 86400 := by
              have h1 : ¬ (vm.val < match_deadline.val) := by simpa [gt_iff_lt] using hmg
              omega
            obtain ⟨f, hf_eq, hf_p1, hf_ext, hf_late, hf_clamp⟩ :=
              pack_initial_flags_roundtrip player_is_p1
            rw [hf_eq]
            simp only [bind_ok]; open_res
            rw [flag_is_p1_spec] at hf_p1
            rw [flag_claim_extended_spec] at hf_ext
            rw [flag_is_late_mirror_claim_spec] at hf_late
            rw [flagIsMirrorLockClamped_eq] at hf_clamp
            exact ⟨hs_pos, rfl, rfl, rfl, rfl, hfd_gt, hmd_gt, hfle, hmle,
              ok_inj hf_p1, ok_inj hf_ext, ok_inj hf_late, hf_clamp, rfl, rfl, rfl⟩

theorem plan_daily_tranche_rollover_spec
    (window : DailyTrancheWindow) (tranche_lamports : Std.U64) (now : Std.I64) :
    plan_daily_tranche_rollover window tranche_lamports now ⦃ resPost fun w =>
      0 < window.window_secs.val ∧
      w.daily_tranche_cap = window.daily_tranche_cap ∧
      w.window_secs = window.window_secs ∧
      w.locked_in_window.val ≤ w.daily_tranche_cap.val ∧
      (window.window_start.val + window.window_secs.val ≤ now.val →
        w.window_start = now ∧ w.locked_in_window.val = tranche_lamports.val) ∧
      (now.val < window.window_start.val + window.window_secs.val →
        w.window_start = window.window_start ∧
        w.locked_in_window.val = window.locked_in_window.val + tranche_lamports.val) ⦄ := by
  unfold plan_daily_tranche_rollover
  by_cases hws : window.window_secs <= 0#i64
  · simp [hws]
  · simp only [hws, ↓reduceIte, lift, bind_ok]
    have hws_pos : 0 < window.window_secs.val := by
      have h1 : ¬ (window.window_secs.val ≤ 0) := by simpa using hws
      omega
    step_ok_or (i64_checked_add_opt window.window_start window.window_secs)
    intro wend hwend
    by_cases hge : now >= wend
    · simp only [hge, ↓reduceIte, bind_ok]
      have hge' : window.window_start.val + window.window_secs.val ≤ now.val := by
        have h1 : wend.val ≤ now.val := by simpa [ge_iff_le] using hge
        omega
      step_ok_or (u64_checked_add_opt 0#u64 tranche_lamports)
      intro v1 hv1
      have h0 : (0#u64 : Std.U64).val = 0 := by decide
      rw [h0] at hv1
      by_cases hcap : v1 > window.daily_tranche_cap
      · simp [hcap]
      · simp only [hcap, ↓reduceIte]; open_res
        have hle : v1.val ≤ window.daily_tranche_cap.val := by
          have h1 : ¬ (window.daily_tranche_cap.val < v1.val) := by simpa [gt_iff_lt] using hcap
          omega
        exact ⟨hws_pos, rfl, rfl, hle, fun _ => ⟨rfl, by omega⟩, fun hlt => by omega⟩
    · simp only [hge, ↓reduceIte, bind_ok]
      have hlt' : now.val < window.window_start.val + window.window_secs.val := by
        have h1 : ¬ (wend.val ≤ now.val) := by simpa [ge_iff_le] using hge
        omega
      step_ok_or (u64_checked_add_opt window.locked_in_window tranche_lamports)
      intro v1 hv1
      by_cases hcap : v1 > window.daily_tranche_cap
      · simp [hcap]
      · simp only [hcap, ↓reduceIte]; open_res
        have hle : v1.val ≤ window.daily_tranche_cap.val := by
          have h1 : ¬ (window.daily_tranche_cap.val < v1.val) := by simpa [gt_iff_lt] using hcap
          omega
        exact ⟨hws_pos, rfl, rfl, hle, fun hge'' => by omega, fun _ => ⟨rfl, hv1⟩⟩

theorem plan_daily_tranche_rollover_operator_spec
    (window : DailyTrancheWindow) (tranche_lamports : Std.U64) (now : Std.I64) :
    plan_daily_tranche_rollover_operator window tranche_lamports now ⦃ resPost fun w =>
      0 < window.window_secs.val ∧
      w.daily_tranche_cap = window.daily_tranche_cap ∧
      w.window_secs = window.window_secs ∧
      (window.window_start.val + window.window_secs.val ≤ now.val →
        w.window_start = now ∧
        w.locked_in_window.val = min tranche_lamports.val (2 ^ 64 - 1)) ∧
      (now.val < window.window_start.val + window.window_secs.val →
        w.window_start = window.window_start ∧
        w.locked_in_window.val =
          min (window.locked_in_window.val + tranche_lamports.val) (2 ^ 64 - 1)) ⦄ := by
  unfold plan_daily_tranche_rollover_operator
  by_cases hws : window.window_secs <= 0#i64
  · simp [hws]
  · simp only [hws, ↓reduceIte, lift, bind_ok]
    have hws_pos : 0 < window.window_secs.val := by
      have h1 : ¬ (window.window_secs.val ≤ 0) := by simpa using hws
      omega
    step_ok_or (i64_checked_add_opt window.window_start window.window_secs)
    intro wend hwend
    by_cases hge : now >= wend
    · simp only [hge, ↓reduceIte, bind_ok]; open_res
      have hge' : window.window_start.val + window.window_secs.val ≤ now.val := by
        have h1 : wend.val ≤ now.val := by simpa [ge_iff_le] using hge
        omega
      have h0 : (0#u64 : Std.U64).val = 0 := by decide
      rw [u64_saturating_add_val, h0, Nat.zero_add]
      exact ⟨hws_pos, rfl, rfl, fun _ => ⟨rfl, rfl⟩, fun hlt => by omega⟩
    · simp only [hge, ↓reduceIte, bind_ok]; open_res
      have hlt' : now.val < window.window_start.val + window.window_secs.val := by
        have h1 : ¬ (wend.val ≤ now.val) := by simpa [ge_iff_le] using hge
        omega
      rw [u64_saturating_add_val]
      exact ⟨hws_pos, rfl, rfl, fun hge'' => by omega, fun _ => ⟨rfl, rfl⟩⟩

/-- Postcondition for `plan_lock_tranche` capturing exact pool float conservation,
    8-window schedule initialization, flag independence, and daily cap compliance. -/
def LockTranchePost (m : CoreXMatch) (pool : CoreXPool)
    (daily_window : Option DailyTrancheWindow)
    (tranche_lamports : Std.U64) (claim_window_secs : Std.U32)
    (quote_timestamp : Std.U64) (quote_max_age_secs : Std.U32)
    (now : Std.I64) (is_operator : Bool) (plan : LockTranchePlan) : Prop :=
  m.status = XMatchStatusCore.Funded ∧
  0 ≤ m.fund_deadline.val ∧
  now.val ≤ m.fund_deadline.val ∧
  now.val < m.match_deadline.val ∧
  0 < tranche_lamports.val ∧
  tranche_lamports.val ≤ pool.max_tranche_lamports.val ∧
  2 * pool.skew_margin_secs.val < claim_window_secs.val ∧
  claim_window_secs.val ≤ pool.max_claim_window_secs.val ∧
  -- Updated match fields
  plan.xmatch.status = XMatchStatusCore.Locked ∧
  plan.xmatch.locked_at = now ∧
  plan.xmatch.claim_window_secs = claim_window_secs ∧
  plan.xmatch.claim_window_end.val = m.match_deadline.val + 8 * (claim_window_secs.val : ℤ) ∧
  plan.xmatch.stake_lamports = m.stake_lamports ∧
  plan.xmatch.fund_deadline = m.fund_deadline ∧
  plan.xmatch.match_deadline = m.match_deadline ∧
  plan.xmatch.best_step_count = m.best_step_count ∧
  plan.xmatch.best_outcome_kind = m.best_outcome_kind ∧
  plan.xmatch.local_equivocated = m.local_equivocated ∧
  plan.xmatch.counter_equivocated = m.counter_equivocated ∧
  -- Flag independence
  bitIsP1 plan.xmatch.flags = bitIsP1 m.flags ∧
  bitClaimExtended plan.xmatch.flags = bitClaimExtended m.flags ∧
  bitLateMirror plan.xmatch.flags = bitLateMirror m.flags ∧
  -- Exact pool float conservation (`free + locked` invariant!)
  plan.xmatch.tranche_lamports.val ≤ pool.free_lamports.val ∧
  plan.xmatch.tranche_lamports.val ≤ pool.max_tranche_lamports.val ∧
  plan.pool.free_lamports.val = pool.free_lamports.val - plan.xmatch.tranche_lamports.val ∧
  plan.pool.locked_lamports.val = pool.locked_lamports.val + plan.xmatch.tranche_lamports.val ∧
  plan.pool.free_lamports.val + plan.pool.locked_lamports.val =
    pool.free_lamports.val + pool.locked_lamports.val ∧
  plan.pool.max_tranche_lamports = pool.max_tranche_lamports ∧
  plan.pool.max_claim_window_secs = pool.max_claim_window_secs ∧
  plan.pool.skew_margin_secs = pool.skew_margin_secs ∧
  -- Non-operator strict mirror-window cutoff (`F - W`), quote, unclamped, and daily-cap guarantees
  (is_operator = false →
    now.val + (claim_window_secs.val : ℤ) ≤ m.fund_deadline.val ∧
    ((quote_timestamp.val : ℤ) + (quote_max_age_secs.val : ℤ)) ≥ max now.val 0 ∧
    (quote_timestamp.val : ℤ) + (quote_max_age_secs.val : ℤ) ≤ m.fund_deadline.val ∧
    plan.xmatch.tranche_lamports = tranche_lamports ∧
    plan.xmatch.flags = m.flags ∧
    (∀ w, daily_window = some w →
      ∃ w', plan.daily_window = some w' ∧
        w'.daily_tranche_cap = w.daily_tranche_cap ∧
        w'.window_secs = w.window_secs ∧
        w'.locked_in_window.val ≤ w'.daily_tranche_cap.val)) ∧
  -- Daily window structure (none ↔ none) + ISA-CHAIN-2 strict cap outside exclusive mirror window
  (daily_window = none → plan.daily_window = none) ∧
  (∀ w, daily_window = some w →
    ∃ w', plan.daily_window = some w' ∧
      w'.daily_tranche_cap = w.daily_tranche_cap ∧
      w'.window_secs = w.window_secs ∧
      (now.val + (claim_window_secs.val : ℤ) ≤ m.fund_deadline.val →
        w'.locked_in_window.val ≤ w'.daily_tranche_cap.val)) ∧
  -- ISA-CHAIN-2: Outside the exclusive mirror-lock window (`now + W ≤ F`), even operator locks are NEVER clamped
  (now.val + (claim_window_secs.val : ℤ) ≤ m.fund_deadline.val →
    plan.xmatch.tranche_lamports = tranche_lamports ∧ plan.xmatch.flags = m.flags)

/-- **Pool & Match Soundness of `plan_lock_tranche`:**
    Strictly conserves `pool.free_lamports + pool.locked_lamports`, initializes the
    unified 8-window `claim_window_end = D + 8 * W`, preserves all orthogonal flags,
    enforces non-operator exclusive mirror-window separation (`now + W ≤ fund_deadline`,
    where `2 * skew < W ≤ max_claim_window_secs`) + quote freshness, and enforces `ISA-CHAIN-2`
    (outside the exclusive mirror-lock grace window `now + W > fund_deadline`, even
    operator locks strictly enforce both `daily_tranche_cap` and `pool.free_lamports`). -/
theorem plan_lock_tranche_spec
    (m : CoreXMatch) (pool : CoreXPool)
    (daily_window : Option DailyTrancheWindow)
    (tranche_lamports : Std.U64) (claim_window_secs : Std.U32)
    (quote_timestamp : Std.U64) (quote_max_age_secs : Std.U32)
    (now : Std.I64) (is_operator : Bool) :
    plan_lock_tranche m pool daily_window tranche_lamports claim_window_secs
      quote_timestamp quote_max_age_secs now is_operator
      ⦃ resPost (LockTranchePost m pool daily_window tranche_lamports claim_window_secs
          quote_timestamp quote_max_age_secs now is_operator) ⦄ := by
  unfold plan_lock_tranche
  rw [can_lock_xtranche_spec]
  simp only [bind_ok]
  cases hst : m.status with
  | None | Locked | Claiming | Settled | ClaimSettled | RefundedNoCert | RefundedTimeout =>
    simp
  | Funded =>
    simp only [↓reduceIte]
    by_cases hfd0 : m.fund_deadline < 0#i64
    · simp [hfd0]
    · simp only [hfd0, ↓reduceIte, lift, bind_ok]
      have hfd_nn : 0 ≤ m.fund_deadline.val := by
        have h1 : ¬ (m.fund_deadline.val < 0) := by simpa using hfd0
        omega
      step_ok_or (u32_checked_mul_opt pool.skew_margin_secs 2#u32)
      intro v2u hv2u
      have h2u : (2#u32 : Std.U32).val = 2 := by decide
      rw [h2u] at hv2u
      by_cases hcw : claim_window_secs <= v2u
      · simp [hcw]
      · simp only [hcw, ↓reduceIte]
        have hcw_gt : 2 * pool.skew_margin_secs.val < claim_window_secs.val := by
          have h1 : ¬ (claim_window_secs.val ≤ v2u.val) := by simpa using hcw
          omega
        by_cases hcw_max : claim_window_secs > pool.max_claim_window_secs
        · simp [hcw_max]
        · simp only [hcw_max, ↓reduceIte]
          step_ok_or (i64_checked_add_opt now (UScalar.hcast .I64 claim_window_secs))
          intro vlim hvlim
          rw [u32_hcast_i64_val] at hvlim
          cases is_operator with
          | true =>
            simp only [↓reduceIte]
            by_cases hfd : now > m.fund_deadline
            · simp [hfd]
            · simp only [hfd, ↓reduceIte]
              have hnow_fd : now.val ≤ m.fund_deadline.val := by
                have h1 : ¬ (m.fund_deadline.val < now.val) := by simpa [gt_iff_lt] using hfd
                omega
              by_cases hmd : now >= m.match_deadline
              · simp [hmd]
              · simp only [hmd, ↓reduceIte]
                have hnow_md : now.val < m.match_deadline.val := by
                  have h1 : ¬ (m.match_deadline.val ≤ now.val) := by simpa [ge_iff_le] using hmd
                  omega
                by_cases ht0 : tranche_lamports = 0#u64
                · simp [ht0]
                · simp only [ht0, ↓reduceIte]
                  have ht_pos : 0 < tranche_lamports.val := by
                    by_contra h; exact ht0 (UScalar.eq_of_val_eq (by simp; omega))
                  by_cases htmax : tranche_lamports > pool.max_tranche_lamports
                  · simp [htmax]
                  · simp only [htmax, ↓reduceIte]
                    have ht_le_max : tranche_lamports.val ≤ pool.max_tranche_lamports.val := by
                      have h1 : ¬ (pool.max_tranche_lamports.val < tranche_lamports.val) := by
                        simpa [gt_iff_lt] using htmax
                      omega
                    by_cases hle_free : tranche_lamports <= pool.free_lamports
                    · simp only [hle_free, ↓reduceIte]
                      have ht_le_free : tranche_lamports.val ≤ pool.free_lamports.val := by
                        simpa using hle_free
                      cases hdw : daily_window with
                      | none =>
                        step_res (claim_window_end_spec m.match_deadline claim_window_secs pool.max_claim_window_secs)
                        intro cwe ⟨hcw_le, hcwe⟩
                        step_ok_or (u64_checked_sub_opt pool.free_lamports tranche_lamports)
                        intro nf ⟨_, hnf⟩
                        step_ok_or (u64_checked_add_opt pool.locked_lamports tranche_lamports)
                        intro nl hnl
                        open_res; unfold LockTranchePost; dsimp only
                        refine ⟨hst, hfd_nn, hnow_fd, hnow_md, ht_pos, ht_le_max, hcw_gt, hcw_le,
                          rfl, rfl, rfl, hcwe, rfl, rfl, rfl, rfl, rfl, rfl, rfl,
                          rfl, rfl, rfl, ht_le_free, ht_le_max, hnf, hnl, by omega,
                          rfl, rfl, rfl, fun h => Bool.noConfusion h, fun _ => rfl,
                          (fun _ hw => by cases hw), fun _ => ⟨rfl, rfl⟩⟩
                      | some w =>
                        by_cases hexcl : vlim > m.fund_deadline
                        · simp only [hexcl, ↓reduceIte]
                          have hexcl_gt : m.fund_deadline.val < now.val + (claim_window_secs.val : ℤ) := by
                            have h1 : m.fund_deadline.val < vlim.val := by simpa [gt_iff_lt] using hexcl
                            omega
                          step_res (plan_daily_tranche_rollover_operator_spec w tranche_lamports now)
                          intro w' hw'
                          step_res (claim_window_end_spec m.match_deadline claim_window_secs pool.max_claim_window_secs)
                          intro cwe ⟨hcw_le, hcwe⟩
                          step_ok_or (u64_checked_sub_opt pool.free_lamports tranche_lamports)
                          intro nf ⟨_, hnf⟩
                          step_ok_or (u64_checked_add_opt pool.locked_lamports tranche_lamports)
                          intro nl hnl
                          open_res; unfold LockTranchePost; dsimp only
                          refine ⟨hst, hfd_nn, hnow_fd, hnow_md, ht_pos, ht_le_max, hcw_gt, hcw_le,
                            rfl, rfl, rfl, hcwe, rfl, rfl, rfl, rfl, rfl, rfl, rfl,
                            rfl, rfl, rfl, ht_le_free, ht_le_max, hnf, hnl, by omega,
                            rfl, rfl, rfl, fun h => Bool.noConfusion h,
                            (fun h => by cases h),
                            (fun w0 hw0 => by
                              injection hw0 with heq; subst heq
                              exact ⟨w', rfl, hw'.2.1, hw'.2.2.1, fun hle => by omega⟩),
                            fun _ => ⟨rfl, rfl⟩⟩
                        · simp only [hexcl, ↓reduceIte]
                          step_res (plan_daily_tranche_rollover_spec w tranche_lamports now)
                          intro w' hw'
                          step_res (claim_window_end_spec m.match_deadline claim_window_secs pool.max_claim_window_secs)
                          intro cwe ⟨hcw_le, hcwe⟩
                          step_ok_or (u64_checked_sub_opt pool.free_lamports tranche_lamports)
                          intro nf ⟨_, hnf⟩
                          step_ok_or (u64_checked_add_opt pool.locked_lamports tranche_lamports)
                          intro nl hnl
                          open_res; unfold LockTranchePost; dsimp only
                          refine ⟨hst, hfd_nn, hnow_fd, hnow_md, ht_pos, ht_le_max, hcw_gt, hcw_le,
                            rfl, rfl, rfl, hcwe, rfl, rfl, rfl, rfl, rfl, rfl, rfl,
                            rfl, rfl, rfl, ht_le_free, ht_le_max, hnf, hnl, by omega,
                            rfl, rfl, rfl, fun h => Bool.noConfusion h,
                            (fun h => by cases h),
                            (fun w0 hw0 => by
                              injection hw0 with heq; subst heq
                              exact ⟨w', rfl, hw'.2.1, hw'.2.2.1, fun _ => hw'.2.2.2.1⟩),
                            fun _ => ⟨rfl, rfl⟩⟩
                    · simp only [hle_free, ↓reduceIte]
                      have hfree_lt : pool.free_lamports.val < tranche_lamports.val := by
                        have h1 : ¬ (tranche_lamports.val ≤ pool.free_lamports.val) := by
                          simpa using hle_free
                        omega
                      by_cases hcl : vlim > m.fund_deadline
                      · simp only [hcl, ↓reduceIte]
                        have hcl_gt : m.fund_deadline.val < now.val + (claim_window_secs.val : ℤ) := by
                          have h1 : m.fund_deadline.val < vlim.val := by simpa [gt_iff_lt] using hcl
                          omega
                        obtain ⟨f', hf'_eq, _, hf'_p1, hf'_ext, hf'_late⟩ :=
                          set_mirror_lock_clamped_flag_independence m.flags
                        rw [flag_is_p1_spec, flag_is_p1_spec] at hf'_p1
                        rw [flag_claim_extended_spec, flag_claim_extended_spec] at hf'_ext
                        rw [flag_is_late_mirror_claim_spec, flag_is_late_mirror_claim_spec] at hf'_late
                        cases hdw : daily_window with
                        | none =>
                          step_res (claim_window_end_spec m.match_deadline claim_window_secs pool.max_claim_window_secs)
                          intro cwe ⟨hcw_le, hcwe⟩
                          step_ok_or (u64_checked_sub_opt pool.free_lamports pool.free_lamports)
                          intro nf ⟨_, hnf⟩
                          step_ok_or (u64_checked_add_opt pool.locked_lamports pool.free_lamports)
                          intro nl hnl
                          rw [hf'_eq]
                          simp only [bind_ok]; open_res; unfold LockTranchePost; dsimp only
                          refine ⟨hst, hfd_nn, hnow_fd, hnow_md, ht_pos, ht_le_max, hcw_gt, hcw_le,
                            rfl, rfl, rfl, hcwe, rfl, rfl, rfl, rfl, rfl, rfl, rfl,
                            ok_inj hf'_p1, ok_inj hf'_ext, ok_inj hf'_late,
                            le_refl _, by omega, hnf, hnl, by omega,
                            rfl, rfl, rfl, fun h => Bool.noConfusion h, fun _ => rfl,
                            (fun _ hw => by cases hw), fun hle => by omega⟩
                        | some w =>
                          step_res (plan_daily_tranche_rollover_operator_spec w pool.free_lamports now)
                          intro w' hw'
                          step_res (claim_window_end_spec m.match_deadline claim_window_secs pool.max_claim_window_secs)
                          intro cwe ⟨hcw_le, hcwe⟩
                          step_ok_or (u64_checked_sub_opt pool.free_lamports pool.free_lamports)
                          intro nf ⟨_, hnf⟩
                          step_ok_or (u64_checked_add_opt pool.locked_lamports pool.free_lamports)
                          intro nl hnl
                          rw [hf'_eq]
                          simp only [bind_ok]; open_res; unfold LockTranchePost; dsimp only
                          refine ⟨hst, hfd_nn, hnow_fd, hnow_md, ht_pos, ht_le_max, hcw_gt, hcw_le,
                            rfl, rfl, rfl, hcwe, rfl, rfl, rfl, rfl, rfl, rfl, rfl,
                            ok_inj hf'_p1, ok_inj hf'_ext, ok_inj hf'_late,
                            le_refl _, by omega, hnf, hnl, by omega,
                            rfl, rfl, rfl, fun h => Bool.noConfusion h,
                            (fun h => by cases h),
                            (fun w0 hw0 => by
                              injection hw0 with heq; subst heq
                              exact ⟨w', rfl, hw'.2.1, hw'.2.2.1, fun hle => by omega⟩),
                            fun hle => by omega⟩
                      · simp [hcl]
          | false =>
            simp only [Bool.false_eq_true, ↓reduceIte]
            step_res (check_quote_freshness_spec quote_timestamp quote_max_age_secs now)
            intro _ hqf
            step_ok_or (u128_checked_add_opt (UScalar.cast .U128 quote_timestamp)
              (UScalar.cast .U128 quote_max_age_secs))
            intro qvu hqvu
            rw [u64_cast_u128_val, u32_cast_u128_val] at hqvu
            by_cases hfd : now > m.fund_deadline
            · simp [hfd]
            · simp only [hfd, ↓reduceIte]
              have hnow_fd : now.val ≤ m.fund_deadline.val := by
                have h1 : ¬ (m.fund_deadline.val < now.val) := by simpa [gt_iff_lt] using hfd
                omega
              by_cases hlim : vlim > m.fund_deadline
              · simp [hlim]
              · simp only [hlim, ↓reduceIte]
                have hlim_le : now.val + (claim_window_secs.val : ℤ) ≤ m.fund_deadline.val := by
                  have h1 : ¬ (m.fund_deadline.val < vlim.val) := by simpa [gt_iff_lt] using hlim
                  omega
                by_cases hqgt : qvu > IScalar.hcast .U128 m.fund_deadline
                · simp [hqgt]
                · simp only [hqgt, ↓reduceIte]
                  have hq_le : (quote_timestamp.val : ℤ) + (quote_max_age_secs.val : ℤ) ≤ m.fund_deadline.val := by
                    have h1 : ¬ ((IScalar.hcast .U128 m.fund_deadline).val < qvu.val) := by
                      simpa [gt_iff_lt] using hqgt
                    rw [i64_hcast_u128_val m.fund_deadline hfd_nn] at h1
                    omega
                  by_cases hmd : now >= m.match_deadline
                  · simp [hmd]
                  · simp only [hmd, ↓reduceIte]
                    have hnow_md : now.val < m.match_deadline.val := by
                      have h1 : ¬ (m.match_deadline.val ≤ now.val) := by simpa [ge_iff_le] using hmd
                      omega
                    by_cases ht0 : tranche_lamports = 0#u64
                    · simp [ht0]
                    · simp only [ht0, ↓reduceIte]
                      have ht_pos : 0 < tranche_lamports.val := by
                        by_contra h; exact ht0 (UScalar.eq_of_val_eq (by simp; omega))
                      by_cases htmax : tranche_lamports > pool.max_tranche_lamports
                      · simp [htmax]
                      · simp only [htmax, ↓reduceIte]
                        have ht_le_max : tranche_lamports.val ≤ pool.max_tranche_lamports.val := by
                          have h1 : ¬ (pool.max_tranche_lamports.val < tranche_lamports.val) := by
                            simpa [gt_iff_lt] using htmax
                          omega
                        by_cases hle_free : tranche_lamports <= pool.free_lamports
                        · simp only [hle_free, ↓reduceIte]
                          have ht_le_free : tranche_lamports.val ≤ pool.free_lamports.val := by
                            simpa using hle_free
                          cases hdw : daily_window with
                          | none =>
                            step_res (claim_window_end_spec m.match_deadline claim_window_secs pool.max_claim_window_secs)
                            intro cwe ⟨hcw_le, hcwe⟩
                            step_ok_or (u64_checked_sub_opt pool.free_lamports tranche_lamports)
                            intro nf ⟨_, hnf⟩
                            step_ok_or (u64_checked_add_opt pool.locked_lamports tranche_lamports)
                            intro nl hnl
                            open_res; unfold LockTranchePost; dsimp only
                            refine ⟨hst, hfd_nn, hnow_fd, hnow_md, ht_pos, ht_le_max, hcw_gt, hcw_le,
                              rfl, rfl, rfl, hcwe, rfl, rfl, rfl, rfl, rfl, rfl, rfl,
                              rfl, rfl, rfl, ht_le_free, ht_le_max, hnf, hnl, by omega,
                              rfl, rfl, rfl,
                              fun _ => ⟨hlim_le, hqf, hq_le, rfl, rfl, fun _ hw => by cases hw⟩,
                              fun _ => rfl, (fun _ hw => by cases hw), fun _ => ⟨rfl, rfl⟩⟩
                          | some w =>
                            step_res (plan_daily_tranche_rollover_spec w tranche_lamports now)
                            intro w' hw'
                            step_res (claim_window_end_spec m.match_deadline claim_window_secs pool.max_claim_window_secs)
                            intro cwe ⟨hcw_le, hcwe⟩
                            step_ok_or (u64_checked_sub_opt pool.free_lamports tranche_lamports)
                            intro nf ⟨_, hnf⟩
                            step_ok_or (u64_checked_add_opt pool.locked_lamports tranche_lamports)
                            intro nl hnl
                            open_res; unfold LockTranchePost; dsimp only
                            refine ⟨hst, hfd_nn, hnow_fd, hnow_md, ht_pos, ht_le_max, hcw_gt, hcw_le,
                              rfl, rfl, rfl, hcwe, rfl, rfl, rfl, rfl, rfl, rfl, rfl,
                              rfl, rfl, rfl, ht_le_free, ht_le_max, hnf, hnl, by omega,
                              rfl, rfl, rfl,
                              fun _ => ⟨hlim_le, hqf, hq_le, rfl, rfl,
                                fun w0 hw0 => by
                                  injection hw0 with heq; subst heq
                                  exact ⟨w', rfl, hw'.2.1, hw'.2.2.1, hw'.2.2.2.1⟩⟩,
                              (fun h => by cases h),
                              (fun w0 hw0 => by
                                injection hw0 with heq; subst heq
                                exact ⟨w', rfl, hw'.2.1, hw'.2.2.1, fun _ => hw'.2.2.2.1⟩),
                              fun _ => ⟨rfl, rfl⟩⟩
                        · simp [hle_free]

/-- **`ISA-CHAIN-2` Strict Daily-Cap & No-Clamp Guarantee Outside Exclusive Mirror Window:**
    Whenever `now + claim_window_secs ≤ m.fund_deadline` (outside the operator's
    exclusive mirror-lock grace window `(F - W, F]`), ANY successful `plan_lock_tranche` —
    **including** when `is_operator = true` — strictly enforces `tranche_lamports ≤ pool.free_lamports`
    (never clamps or sets `MIRROR_LOCK_CLAMPED_FLAG`) AND enforces the rolling daily tranche cap
    `w'.locked_in_window ≤ w'.daily_tranche_cap`. -/
theorem plan_lock_tranche_isa_chain_2_outside_mirror_window
    (m : CoreXMatch) (pool : CoreXPool) (daily_window : Option DailyTrancheWindow)
    (tranche_lamports : Std.U64) (claim_window_secs : Std.U32)
    (quote_timestamp : Std.U64) (quote_max_age_secs : Std.U32)
    (now : Std.I64) (is_operator : Bool) {plan : LockTranchePlan}
    (hlock : plan_lock_tranche m pool daily_window tranche_lamports claim_window_secs
      quote_timestamp quote_max_age_secs now is_operator = ok (core.result.Result.Ok plan))
    (hnot_excl : now.val + (claim_window_secs.val : ℤ) ≤ m.fund_deadline.val) :
    plan.xmatch.tranche_lamports = tranche_lamports ∧
    plan.xmatch.flags = m.flags ∧
    tranche_lamports.val ≤ pool.free_lamports.val ∧
    (∀ w, daily_window = some w →
      ∃ w', plan.daily_window = some w' ∧
        w'.daily_tranche_cap = w.daily_tranche_cap ∧
        w'.window_secs = w.window_secs ∧
        w'.locked_in_window.val ≤ w'.daily_tranche_cap.val) := by
  have hlp := ok_val_of_res_spec
    (plan_lock_tranche_spec m pool daily_window tranche_lamports claim_window_secs
      quote_timestamp quote_max_age_secs now is_operator) hlock
  rcases hlp with ⟨_, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _,
    htr_le, _, _, _, _, _, _, _, _, _, hdw_some, hnc⟩
  obtain ⟨htr_eq, hfl_eq⟩ := hnc hnot_excl
  refine ⟨htr_eq, hfl_eq, by rw [← htr_eq]; exact htr_le, ?_⟩
  intro w hw
  obtain ⟨w', hw'_eq, hcap, hws, hle⟩ := hdw_some w hw
  exact ⟨w', hw'_eq, hcap, hws, hle hnot_excl⟩

theorem plan_open_xclaim_spec
    (m : CoreXMatch) (pool : CoreXPool) (cp : CoreCheckpoint) (now : Std.I64) :
    plan_open_xclaim m pool cp now ⦃ resPost fun m' =>
      let o := deriveClaimPure cp.step_count cp.p1_guess cp.p2_guess cp.first_committer cp.matchup_type
      m.status = XMatchStatusCore.Locked ∧
      m.local_equivocated = false ∧
      cp.step_count.val ≤ 4 ∧
      now.val ≤ min (m.claim_window_end.val - (m.claim_window_secs.val : ℤ))
                    (m.match_deadline.val + 7 * (m.claim_window_secs.val : ℤ)) ∧
      m'.status = XMatchStatusCore.Claiming ∧
      m'.best_step_count = cp.step_count ∧
      m'.best_outcome_kind = outcomeCode o ∧
      outcome_from_u8 m'.best_outcome_kind = ok (some o) ∧
      bitIsP1 m'.flags = bitIsP1 m.flags ∧
      bitClaimExtended m'.flags = bitClaimExtended m.flags ∧
      bitMirrorClamped m'.flags = bitMirrorClamped m.flags ∧
      (bitLateMirror m.flags = true → bitLateMirror m'.flags = true) ∧
      -- Late-mirror open guarantees LoseAll (never WinAll!) and bounded open time:
      (bitLateMirror m.flags = false → bitLateMirror m'.flags = true →
        isLoseAllBool o (bitIsP1 m'.flags) = true ∧
        isWinAllBool o (bitIsP1 m'.flags) = false ∧
        now.val ≤ min (min (m.match_deadline.val + ((cp.step_count.val : ℤ) + 2) * (m.claim_window_secs.val : ℤ))
                           (m.match_deadline.val + 6 * (m.claim_window_secs.val : ℤ)))
                      (min (m.claim_window_end.val - (m.claim_window_secs.val : ℤ))
                           (m.match_deadline.val + 7 * (m.claim_window_secs.val : ℤ)))) ∧
      -- Immutable fields preserved
      m'.stake_lamports = m.stake_lamports ∧
      m'.tranche_lamports = m.tranche_lamports ∧
      m'.fund_deadline = m.fund_deadline ∧
      m'.match_deadline = m.match_deadline ∧
      m'.locked_at = m.locked_at ∧
      m'.claim_window_end = m.claim_window_end ∧
      m'.claim_window_secs = m.claim_window_secs ∧
      m'.local_equivocated = m.local_equivocated ∧
      m'.counter_equivocated = m.counter_equivocated ⦄ := by
  unfold plan_open_xclaim
  step_res (validate_open_xclaim_window_spec m pool cp.step_count now)
  intro is_late ⟨hst, hleq, hstep, hdisp, hnorm, hlate⟩
  rw [derive_claim_outcome_eq]
  simp only [bind_ok]
  set o := deriveClaimPure cp.step_count cp.p1_guess cp.p2_guess cp.first_committer cp.matchup_type
  have hcode : outcome_from_u8 (outcomeCode o) = ok (some o) :=
    (outcome_u8_bijection (outcomeCode o) o).mpr (outcome_to_u8_spec o)
  cases is_late with
  | false =>
    simp only [Bool.false_eq_true, ↓reduceIte, outcome_to_u8_spec, bind_ok]; open_res
    exact ⟨hst, hleq, hstep, hdisp, rfl, rfl, rfl, hcode,
      rfl, rfl, rfl, id, fun hf ht => absurd ht (by rw [hf]; decide),
      rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩
  | true =>
    simp only [↓reduceIte, flag_is_p1_spec, is_xleg_lose_all_spec, bind_ok]
    cases hlos : isLoseAllBool o (bitIsP1 m.flags) with
    | false => simp
    | true =>
      obtain ⟨f', hf'_eq, hf'_late, hf'_p1, hf'_ext, hf'_cl⟩ :=
        set_late_mirror_claim_flag_independence m.flags
      rw [flag_is_late_mirror_claim_spec] at hf'_late
      rw [flag_is_p1_spec, flag_is_p1_spec] at hf'_p1
      rw [flag_claim_extended_spec, flag_claim_extended_spec] at hf'_ext
      rw [flagIsMirrorLockClamped_eq, flagIsMirrorLockClamped_eq] at hf'_cl
      have hp1_eq : bitIsP1 f' = bitIsP1 m.flags := ok_inj hf'_p1
      have hnowin : isWinAllBool o (bitIsP1 f') = false := by
        rw [hp1_eq]
        have hdu := (win_all_lose_all_duality o (bitIsP1 m.flags)).2.2.1
        cases hw : isWinAllBool o (bitIsP1 m.flags) with
        | false => rfl
        | true => exact False.elim (hdu ⟨hw, hlos⟩)
      simp only [↓reduceIte, hf'_eq, outcome_to_u8_spec, bind_ok]; open_res
      exact ⟨hst, hleq, hstep, hdisp, rfl, rfl, rfl, hcode,
        hp1_eq, ok_inj hf'_ext, hf'_cl, fun _ => ok_inj hf'_late,
        fun _ _ => ⟨by rw [hp1_eq]; exact hlos, hnowin, (hlate rfl).2⟩,
        rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩

/-- **Pool & Match Soundness of `plan_supersede_xclaim` (`ISA-CHAIN-1`):**
    Captures all four supersede branches:
    - **In-window (`now ≤ D + (k+1)*W`, `ISA-CHAIN-1`):** clears `LATE_MIRROR_CLAIM_FLAG` and stores
      uncapped `raw` so prior permissionless late-mirror claims can NEVER poison an honest in-window `WinAll`.
    - **Past step window (`now > D + (k+1)*W`):** Branch A (`WinAll → non-WinAll` watchtower downgrade),
      Branch B (late-mirror `LoseAll` open), and Branch C (late-mirror rebuttal capped via
      `cap_late_mirror_outcome true`) ALL guarantee `isWinAllBool o' = false` (zero operator float drain). -/
theorem plan_supersede_xclaim_spec
    (m : CoreXMatch) (cp : CoreCheckpoint) (now : Std.I64) :
    plan_supersede_xclaim m cp now ⦃ resPost fun m' =>
      let raw := deriveClaimPure cp.step_count cp.p1_guess cp.p2_guess cp.first_committer cp.matchup_type
      m.status = XMatchStatusCore.Claiming ∧
      m.local_equivocated = false ∧
      m.best_step_count ≠ EQUIVOCATION_FINAL_STEP ∧
      m.best_step_count.val < cp.step_count.val ∧
      cp.step_count.val ≤ 4 ∧
      now.val ≤ min (m.claim_window_end.val - (m.claim_window_secs.val : ℤ))
                    (m.match_deadline.val + 7 * (m.claim_window_secs.val : ℤ)) ∧
      m'.status = XMatchStatusCore.Claiming ∧
      m'.best_step_count = cp.step_count ∧
      (∃ o', m'.best_outcome_kind = outcomeCode o' ∧
        outcome_from_u8 m'.best_outcome_kind = ok (some o') ∧
        (bitLateMirror m'.flags = true → isWinAllBool o' (bitIsP1 m'.flags) = false) ∧
        (now.val ≤ m.match_deadline.val + ((cp.step_count.val : ℤ) + 1) * (m.claim_window_secs.val : ℤ) →
          bitLateMirror m'.flags = false ∧ o' = raw) ∧
        (m.match_deadline.val + ((cp.step_count.val : ℤ) + 1) * (m.claim_window_secs.val : ℤ) < now.val →
          isWinAllBool o' (bitIsP1 m'.flags) = false ∧
          (bitLateMirror m.flags = true → bitLateMirror m'.flags = true))) ∧
      bitIsP1 m'.flags = bitIsP1 m.flags ∧
      bitClaimExtended m'.flags = bitClaimExtended m.flags ∧
      bitMirrorClamped m'.flags = bitMirrorClamped m.flags ∧
      m'.stake_lamports = m.stake_lamports ∧
      m'.tranche_lamports = m.tranche_lamports ∧
      m'.fund_deadline = m.fund_deadline ∧
      m'.match_deadline = m.match_deadline ∧
      m'.locked_at = m.locked_at ∧
      m'.claim_window_end = m.claim_window_end ∧
      m'.claim_window_secs = m.claim_window_secs ∧
      m'.local_equivocated = m.local_equivocated ∧
      m'.counter_equivocated = m.counter_equivocated ⦄ := by
  unfold plan_supersede_xclaim
  step_res (validate_supersede_window_spec m now)
  intro _ ⟨hst, hdisp⟩
  step_res (validate_supersede_step_spec m cp.step_count)
  intro _ ⟨hleq, hne_eq, hstep_lt, hstep_le⟩
  rw [flag_is_p1_spec, derive_claim_outcome_eq]
  simp only [bind_ok]
  set raw := deriveClaimPure cp.step_count cp.p1_guess cp.p2_guess cp.first_committer cp.matchup_type
  have hcode_raw : outcome_from_u8 (outcomeCode raw) = ok (some raw) :=
    (outcome_u8_bijection (outcomeCode raw) raw).mpr (outcome_to_u8_spec raw)
  step_res (step_claim_deadline_spec m.match_deadline m.claim_window_secs cp.step_count)
  intro sd ⟨_, hsd_val⟩
  have hprev_spec : outcome_from_u8 m.best_outcome_kind ⦃ optPost fun _ => True ⦄ := by
    by_cases hle : m.best_outcome_kind.val ≤ 8
    · rcases (outcome_to_from_u8 m.best_outcome_kind).1 hle with ⟨o, ho, _⟩; rw [ho]; simp
    · rw [(outcome_to_from_u8 m.best_outcome_kind).2 (by omega)]; simp
  step_m_ok_or hprev_spec
  intro prev_o _
  dsimp only
  by_cases hle_sd : now <= sd
  · simp only [hle_sd, ↓reduceIte]
    have hnow_le : now.val ≤ m.match_deadline.val + ((cp.step_count.val : ℤ) + 1) * (m.claim_window_secs.val : ℤ) := by
      have h1 : now.val ≤ sd.val := by simpa using hle_sd
      omega
    obtain ⟨f', hf'_eq, hf'_late, hf'_p1, hf'_ext, hf'_cl⟩ :=
      clear_late_mirror_claim_flag_independence m.flags
    rw [flag_is_late_mirror_claim_spec] at hf'_late
    rw [flag_is_p1_spec, flag_is_p1_spec] at hf'_p1
    rw [flag_claim_extended_spec, flag_claim_extended_spec] at hf'_ext
    rw [flagIsMirrorLockClamped_eq, flagIsMirrorLockClamped_eq] at hf'_cl
    have hlate_f : bitLateMirror f' = false := ok_inj hf'_late
    simp only [hf'_eq, outcome_to_u8_spec, bind_ok]; open_res
    exact ⟨hst, hleq, hne_eq, hstep_lt, hstep_le, hdisp, hst, rfl,
      ⟨raw, rfl, hcode_raw, (fun h => by rw [hlate_f] at h; cases h),
        fun _ => ⟨hlate_f, rfl⟩, fun hgt => by omega⟩,
      ok_inj hf'_p1, ok_inj hf'_ext, hf'_cl,
      rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩
  · simp only [hle_sd, ↓reduceIte]
    have hnow_gt : m.match_deadline.val + ((cp.step_count.val : ℤ) + 1) * (m.claim_window_secs.val : ℤ) < now.val := by
      have h1 : ¬ (now.val ≤ sd.val) := by simpa using hle_sd
      omega
    rw [is_xleg_win_all_spec]
    simp only [bind_ok]
    have hdg_step : ∀ (is_dg : Bool),
        (is_dg = true → isWinAllBool raw (bitIsP1 m.flags) = false) →
        (do
          let new_is_lose_all ← is_xleg_lose_all raw (bitIsP1 m.flags)
          if is_dg then
            let i ← outcome_to_u8 raw
            ok (core.result.Result.Ok
              { m with best_step_count := cp.step_count, best_outcome_kind := i })
          else if new_is_lose_all then
            let r4 ← effective_late_mirror_open_deadline m cp.step_count
            let cf4 ← core.result.Result.Insts.CoreOpsTry.branch r4
            match cf4 with
            | core.ops.control_flow.ControlFlow.Continue val2 =>
              if now > val2 then ok (core.result.Result.Err XChainCoreError.DeadlinePassed)
              else
                let i ← set_late_mirror_claim_flag m.flags
                let i1 ← outcome_to_u8 raw
                ok (core.result.Result.Ok
                  { m with flags := i, best_step_count := cp.step_count, best_outcome_kind := i1 })
            | core.ops.control_flow.ControlFlow.Break residual =>
              core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                CoreXMatch (core.convert.FromSame XChainCoreError) residual
          else
            let b1 ← flag_is_late_mirror_claim m.flags
            if b1 then
              let r4 ← effective_rebuttal_close_deadline m
              let cf4 ← core.result.Result.Insts.CoreOpsTry.branch r4
              match cf4 with
              | core.ops.control_flow.ControlFlow.Continue val2 =>
                if now > val2 then ok (core.result.Result.Err XChainCoreError.DeadlinePassed)
                else
                  let final_outcome ← cap_late_mirror_outcome true raw (bitIsP1 m.flags)
                  let i ← outcome_to_u8 final_outcome
                  ok (core.result.Result.Ok
                    { m with best_step_count := cp.step_count, best_outcome_kind := i })
              | core.ops.control_flow.ControlFlow.Break residual =>
                core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                  CoreXMatch (core.convert.FromSame XChainCoreError) residual
            else ok (core.result.Result.Err XChainCoreError.DeadlinePassed))
        ⦃ resPost fun m' =>
          m.status = XMatchStatusCore.Claiming ∧ m.local_equivocated = false ∧
          m.best_step_count ≠ EQUIVOCATION_FINAL_STEP ∧
          m.best_step_count.val < cp.step_count.val ∧ cp.step_count.val ≤ 4 ∧
          now.val ≤ min (m.claim_window_end.val - (m.claim_window_secs.val : ℤ))
                        (m.match_deadline.val + 7 * (m.claim_window_secs.val : ℤ)) ∧
          m'.status = XMatchStatusCore.Claiming ∧ m'.best_step_count = cp.step_count ∧
          (∃ o', m'.best_outcome_kind = outcomeCode o' ∧
            outcome_from_u8 m'.best_outcome_kind = ok (some o') ∧
            (bitLateMirror m'.flags = true → isWinAllBool o' (bitIsP1 m'.flags) = false) ∧
            (now.val ≤ m.match_deadline.val + ((cp.step_count.val : ℤ) + 1) * (m.claim_window_secs.val : ℤ) →
              bitLateMirror m'.flags = false ∧ o' = raw) ∧
            (m.match_deadline.val + ((cp.step_count.val : ℤ) + 1) * (m.claim_window_secs.val : ℤ) < now.val →
              isWinAllBool o' (bitIsP1 m'.flags) = false ∧
              (bitLateMirror m.flags = true → bitLateMirror m'.flags = true))) ∧
          bitIsP1 m'.flags = bitIsP1 m.flags ∧
          bitClaimExtended m'.flags = bitClaimExtended m.flags ∧
          bitMirrorClamped m'.flags = bitMirrorClamped m.flags ∧
          m'.stake_lamports = m.stake_lamports ∧ m'.tranche_lamports = m.tranche_lamports ∧
          m'.fund_deadline = m.fund_deadline ∧ m'.match_deadline = m.match_deadline ∧
          m'.locked_at = m.locked_at ∧ m'.claim_window_end = m.claim_window_end ∧
          m'.claim_window_secs = m.claim_window_secs ∧
          m'.local_equivocated = m.local_equivocated ∧
          m'.counter_equivocated = m.counter_equivocated ⦄ := by
      intro is_dg hdg_nw
      rw [is_xleg_lose_all_spec]
      simp only [bind_ok]
      cases is_dg with
      | true =>
        have hrnw := hdg_nw rfl
        simp only [↓reduceIte, outcome_to_u8_spec, bind_ok]; open_res
        exact ⟨hst, hleq, hne_eq, hstep_lt, hstep_le, hdisp, hst, rfl,
          ⟨raw, rfl, hcode_raw, fun _ => hrnw, fun hle => by omega, fun _ => ⟨hrnw, id⟩⟩,
          rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩
      | false =>
        simp only [Bool.false_eq_true, ↓reduceIte]
        cases hlos : isLoseAllBool raw (bitIsP1 m.flags) with
        | true =>
          simp only [↓reduceIte]
          step_res (effective_late_mirror_open_deadline_spec m cp.step_count)
          intro lo _
          by_cases hgt_lo : now > lo
          · simp [hgt_lo]
          · obtain ⟨f', hf'_eq, hf'_late, hf'_p1, hf'_ext, hf'_cl⟩ :=
              set_late_mirror_claim_flag_independence m.flags
            rw [flag_is_late_mirror_claim_spec] at hf'_late
            rw [flag_is_p1_spec, flag_is_p1_spec] at hf'_p1
            rw [flag_claim_extended_spec, flag_claim_extended_spec] at hf'_ext
            rw [flagIsMirrorLockClamped_eq, flagIsMirrorLockClamped_eq] at hf'_cl
            have hp1_eq : bitIsP1 f' = bitIsP1 m.flags := ok_inj hf'_p1
            have hnowin : isWinAllBool raw (bitIsP1 f') = false := by
              rw [hp1_eq]
              have hdu := (win_all_lose_all_duality raw (bitIsP1 m.flags)).2.2.1
              cases hw : isWinAllBool raw (bitIsP1 m.flags) with
              | false => rfl
              | true => exact False.elim (hdu ⟨hw, hlos⟩)
            simp only [hgt_lo, ↓reduceIte, hf'_eq, outcome_to_u8_spec, bind_ok]; open_res
            exact ⟨hst, hleq, hne_eq, hstep_lt, hstep_le, hdisp, hst, rfl,
              ⟨raw, rfl, hcode_raw, fun _ => hnowin, fun hle => by omega,
                fun _ => ⟨hnowin, fun _ => ok_inj hf'_late⟩⟩,
              hp1_eq, ok_inj hf'_ext, hf'_cl,
              rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩
        | false =>
          simp only [Bool.false_eq_true, ↓reduceIte, flag_is_late_mirror_claim_spec, bind_ok]
          cases hlm : bitLateMirror m.flags with
          | false => simp
          | true =>
            simp only [↓reduceIte]
            step_res (effective_rebuttal_close_deadline_spec m)
            intro reb _
            by_cases hgt_r : now > reb
            · simp [hgt_r]
            · set capped := capLateMirror true raw (bitIsP1 m.flags)
              have hcode_cap : outcome_from_u8 (outcomeCode capped) = ok (some capped) :=
                (outcome_u8_bijection (outcomeCode capped) capped).mpr (outcome_to_u8_spec capped)
              have hcap_nw : isWinAllBool capped (bitIsP1 m.flags) = false := by
                obtain ⟨o', ho'_eq, ho'_nw, _, _, _⟩ :=
                  cap_late_mirror_outcome_no_win_all raw (bitIsP1 m.flags)
                rw [cap_late_mirror_outcome_spec] at ho'_eq
                have heq : capped = o' := ok_inj ho'_eq
                rw [heq]; rw [is_xleg_win_all_spec] at ho'_nw; exact ok_inj ho'_nw
              simp only [hgt_r, ↓reduceIte, cap_late_mirror_outcome_spec, outcome_to_u8_spec, bind_ok]
              open_res
              exact ⟨hst, hleq, hne_eq, hstep_lt, hstep_le, hdisp, hst, rfl,
                ⟨capped, rfl, hcode_cap, fun _ => hcap_nw, fun hle => by omega,
                  fun _ => ⟨hcap_nw, fun _ => hlm⟩⟩,
                rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩
    cases isWinAllBool prev_o (bitIsP1 m.flags) with
    | false =>
      simp only [Bool.false_eq_true, ↓reduceIte, bind_ok]
      exact hdg_step false (fun h => Bool.noConfusion h)
    | true =>
      simp only [↓reduceIte, is_xleg_win_all_spec, bind_ok]
      refine hdg_step _ ?_
      intro h
      cases hw : isWinAllBool raw (bitIsP1 m.flags) with
      | false => rfl
      | true => rw [hw] at h; cases h

/-- Exact computation of `effective_late_mirror_open_deadline` at terminal step `k = 4`
    for any fresh 8-window match (`claim_window_end = D + 8 * W`). -/
theorem effective_late_mirror_open_deadline_step4_ok (m : CoreXMatch)
    (hlo : -(2 ^ 63 : ℤ) ≤ m.match_deadline.val)
    (hhi : m.match_deadline.val + 8 * (m.claim_window_secs.val : ℤ) ≤ 2 ^ 63 - 1)
    (hce : m.claim_window_end.val = m.match_deadline.val + 8 * (m.claim_window_secs.val : ℤ)) :
    ∃ d, effective_late_mirror_open_deadline m TERMINAL_STEP_COUNT =
        ok (core.result.Result.Ok d) ∧
      d.val = m.match_deadline.val + 6 * (m.claim_window_secs.val : ℤ) := by
  unfold effective_late_mirror_open_deadline late_mirror_open_deadline
  have hterm : (TERMINAL_STEP_COUNT : Std.U8).val = 4 := by unfold TERMINAL_STEP_COUNT; decide
  have hnotgt : ¬ (TERMINAL_STEP_COUNT > TERMINAL_STEP_COUNT) := by simp [gt_iff_lt]
  simp only [hnotgt, ↓reduceIte, lift, bind_ok]
  have h2 : (2#i64 : Std.I64).val = 2 := by decide
  obtain ⟨m2, hm2_eq, hm2_val⟩ := i64_checked_add_some
    (a := UScalar.hcast .I64 TERMINAL_STEP_COUNT) (b := 2#i64)
    (by rw [u8_hcast_i64_val, hterm, h2]; omega)
    (by rw [u8_hcast_i64_val, hterm, h2]; omega)
  rw [hm2_eq]
  dsimp only [core.option.Option.ok_or, core.result.Result.Insts.CoreOpsTry.branch]
  simp only [bind_ok]
  rw [u8_hcast_i64_val, hterm, h2] at hm2_val
  have hw := u32_val_lt m.claim_window_secs
  obtain ⟨sp, hsp_eq, hsp_val⟩ := i64_checked_mul_some (a := m2)
    (b := UScalar.hcast .I64 m.claim_window_secs)
    (by rw [hm2_val, u32_hcast_i64_val]; omega)
    (by rw [hm2_val, u32_hcast_i64_val]; omega)
  rw [hsp_eq]
  dsimp only [core.option.Option.ok_or, core.result.Result.Insts.CoreOpsTry.branch]
  simp only [bind_ok]
  rw [hm2_val, u32_hcast_i64_val] at hsp_val
  obtain ⟨s2, hs2_eq, hs2_val⟩ := i64_checked_add_some (a := m.match_deadline) (b := sp)
    (by omega) (by omega)
  rw [hs2_eq]
  dsimp only [core.option.Option.ok_or, core.result.Result.Insts.CoreOpsTry.branch]
  simp only [bind_ok]
  obtain ⟨reb, hreb_eq, hreb_val⟩ := late_mirror_rebuttal_deadline_ok m.match_deadline m.claim_window_secs
    (by omega) (by omega)
  rw [hreb_eq]
  simp only [bind_ok]
  have hs2_le : s2 <= reb := by simp; omega
  simp only [hs2_le, ↓reduceIte, bind_ok]
  obtain ⟨ed, hed_eq, hed_val⟩ := effective_dispute_close_deadline_ok m
    (by omega) (by omega) (by omega) (by omega)
  rw [hed_eq]
  simp only [bind_ok]
  have hnotlt : ¬ (ed < s2) := by simp; omega
  exact ⟨s2, by simp [hnotlt], by omega⟩

/-- **Constructive Rebuttal Liveness & `ISA-CHAIN-1` Anti-Poisoning for Late-Mirror Claims:**
    Whenever a fresh 8-window match is in `Claiming` with `bitLateMirror m.flags = true`
    and un-equivocated (`local_equivocated = false`, `best_step_count < cp.step_count ≤ 4`),
    for ANY timestamp `now ≤ D + 6 * W` and ANY honest rebuttal checkpoint (either improving
    out of `LoseAll` or reaching terminal step `4`), `plan_supersede_xclaim m cp now` SUCCEEDS:
    - **In-window (`now ≤ D + (k+1)*W`, `ISA-CHAIN-1`):** clears `LATE_MIRROR_CLAIM_FLAG` and
      recovers uncapped `raw` (so an honest winner recovers full `WinAll` despite poisoning!);
    - **Past-window (`D + (k+1)*W < now ≤ D + 6*W`):** keeps `LATE_MIRROR_CLAIM_FLAG = true`
      and guarantees `isWinAllBool o' = false` (zero operator float drain!). -/
theorem plan_supersede_xclaim_late_rebuttal_ok
    (m : CoreXMatch) (cp : CoreCheckpoint) (now : Std.I64)
    (hst : m.status = XMatchStatusCore.Claiming)
    (hleq : m.local_equivocated = false)
    (hlm : bitLateMirror m.flags = true)
    (hprev : m.best_outcome_kind.val ≤ 8)
    (hlt : m.best_step_count.val < cp.step_count.val)
    (hstep : cp.step_count.val ≤ 4)
    (hce : m.claim_window_end.val = m.match_deadline.val + 8 * (m.claim_window_secs.val : ℤ))
    (hlo : -(2 ^ 63 : ℤ) ≤ m.match_deadline.val)
    (hhi : m.match_deadline.val + 8 * (m.claim_window_secs.val : ℤ) ≤ 2 ^ 63 - 1)
    (hnow : now.val ≤ m.match_deadline.val + 6 * (m.claim_window_secs.val : ℤ))
    (hrebut :
      isLoseAllBool
        (deriveClaimPure cp.step_count cp.p1_guess cp.p2_guess cp.first_committer cp.matchup_type)
        (bitIsP1 m.flags) = false ∨
      cp.step_count = TERMINAL_STEP_COUNT) :
    let raw := deriveClaimPure cp.step_count cp.p1_guess cp.p2_guess cp.first_committer cp.matchup_type
    ∃ m', plan_supersede_xclaim m cp now = ok (core.result.Result.Ok m') ∧
      m'.status = XMatchStatusCore.Claiming ∧
      m'.best_step_count = cp.step_count ∧
      ∃ o', outcome_from_u8 m'.best_outcome_kind = ok (some o') ∧
        (bitLateMirror m'.flags = true → isWinAllBool o' (bitIsP1 m'.flags) = false) ∧
        (now.val ≤ m.match_deadline.val + ((cp.step_count.val : ℤ) + 1) * (m.claim_window_secs.val : ℤ) →
          bitLateMirror m'.flags = false ∧ o' = raw) ∧
        (m.match_deadline.val + ((cp.step_count.val : ℤ) + 1) * (m.claim_window_secs.val : ℤ) < now.val →
          bitLateMirror m'.flags = true ∧ isWinAllBool o' (bitIsP1 m'.flags) = false) := by
  have hdisp_ok := validate_supersede_window_ok m now hst
    (by omega) (by omega) (by omega) (by omega) (by omega)
  have hstep_ok := validate_supersede_step_ok m cp.step_count hleq hlt hstep
  have hsd_lo : -(2 ^ 63 : ℤ) ≤ m.match_deadline.val + ((cp.step_count.val : ℤ) + 1) * m.claim_window_secs.val := by
    have : (0 : ℤ) ≤ ((cp.step_count.val : ℤ) + 1) * m.claim_window_secs.val := by nlinarith
    omega
  have hsd_hi : m.match_deadline.val + ((cp.step_count.val : ℤ) + 1) * m.claim_window_secs.val ≤ 2 ^ 63 - 1 := by
    have : ((cp.step_count.val : ℤ) + 1) * m.claim_window_secs.val ≤ 8 * m.claim_window_secs.val := by
      have hk : (cp.step_count.val : ℤ) + 1 ≤ 8 := by omega
      exact Int.mul_le_mul_of_nonneg_right hk (by omega)
    omega
  obtain ⟨sd, hsd_eq, hsd_val⟩ := step_claim_deadline_ok m.match_deadline m.claim_window_secs
    cp.step_count hstep hsd_lo hsd_hi
  obtain ⟨prev_o, hprev_eq, _⟩ := (outcome_to_from_u8 m.best_outcome_kind).1 hprev
  unfold plan_supersede_xclaim
  rw [hdisp_ok, hstep_ok]
  simp only [core.result.Result.Insts.CoreOpsTry.branch, bind_ok,
    flag_is_p1_spec, derive_claim_outcome_eq, hsd_eq, hprev_eq, core.option.Option.ok_or]
  set raw := deriveClaimPure cp.step_count cp.p1_guess cp.p2_guess cp.first_committer cp.matchup_type
  have hcode_raw : outcome_from_u8 (outcomeCode raw) = ok (some raw) :=
    (outcome_u8_bijection (outcomeCode raw) raw).mpr (outcome_to_u8_spec raw)
  by_cases hle_sd : now <= sd
  · have hnow_le : now.val ≤ m.match_deadline.val + ((cp.step_count.val : ℤ) + 1) * (m.claim_window_secs.val : ℤ) := by
      have h1 : now.val ≤ sd.val := by simpa using hle_sd
      omega
    obtain ⟨f', hf'_eq, hf'_late, _, _, _⟩ := clear_late_mirror_claim_flag_independence m.flags
    rw [flag_is_late_mirror_claim_spec] at hf'_late
    have hlate_f : bitLateMirror f' = false := ok_inj hf'_late
    simp only [hle_sd, ↓reduceIte, hf'_eq, outcome_to_u8_spec, bind_ok]
    exact ⟨_, rfl, hst, rfl, raw, hcode_raw,
      (fun h => by rw [hlate_f] at h; cases h),
      fun _ => ⟨hlate_f, rfl⟩, fun hgt => by omega⟩
  · have hnow_gt : m.match_deadline.val + ((cp.step_count.val : ℤ) + 1) * (m.claim_window_secs.val : ℤ) < now.val := by
      have h1 : ¬ (now.val ≤ sd.val) := by simpa using hle_sd
      omega
    simp only [hle_sd, ↓reduceIte, is_xleg_win_all_spec, is_xleg_lose_all_spec, bind_ok]
    have hpast : ∀ (is_dg : Bool),
        (is_dg = true → isWinAllBool raw (bitIsP1 m.flags) = false) →
        ∃ m',
          (do
            if is_dg then
              let i ← outcome_to_u8 raw
              ok (core.result.Result.Ok
                { m with best_step_count := cp.step_count, best_outcome_kind := i })
            else if isLoseAllBool raw (bitIsP1 m.flags) then
              let r4 ← effective_late_mirror_open_deadline m cp.step_count
              let cf4 ← core.result.Result.Insts.CoreOpsTry.branch r4
              match cf4 with
              | core.ops.control_flow.ControlFlow.Continue val2 =>
                if now > val2 then ok (core.result.Result.Err XChainCoreError.DeadlinePassed)
                else
                  let i ← set_late_mirror_claim_flag m.flags
                  let i1 ← outcome_to_u8 raw
                  ok (core.result.Result.Ok
                    { m with flags := i, best_step_count := cp.step_count, best_outcome_kind := i1 })
              | core.ops.control_flow.ControlFlow.Break residual =>
                core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                  CoreXMatch (core.convert.FromSame XChainCoreError) residual
            else
              let b1 ← flag_is_late_mirror_claim m.flags
              if b1 then
                let r4 ← effective_rebuttal_close_deadline m
                let cf4 ← core.result.Result.Insts.CoreOpsTry.branch r4
                match cf4 with
                | core.ops.control_flow.ControlFlow.Continue val2 =>
                  if now > val2 then ok (core.result.Result.Err XChainCoreError.DeadlinePassed)
                  else
                    let final_outcome ← cap_late_mirror_outcome true raw (bitIsP1 m.flags)
                    let i ← outcome_to_u8 final_outcome
                    ok (core.result.Result.Ok
                      { m with best_step_count := cp.step_count, best_outcome_kind := i })
                | core.ops.control_flow.ControlFlow.Break residual =>
                  core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                    CoreXMatch (core.convert.FromSame XChainCoreError) residual
              else ok (core.result.Result.Err XChainCoreError.DeadlinePassed)) =
            ok (core.result.Result.Ok m') ∧
          m'.status = XMatchStatusCore.Claiming ∧
          m'.best_step_count = cp.step_count ∧
          ∃ o', outcome_from_u8 m'.best_outcome_kind = ok (some o') ∧
            (bitLateMirror m'.flags = true → isWinAllBool o' (bitIsP1 m'.flags) = false) ∧
            (now.val ≤ m.match_deadline.val + ((cp.step_count.val : ℤ) + 1) * (m.claim_window_secs.val : ℤ) →
              bitLateMirror m'.flags = false ∧ o' = raw) ∧
            (m.match_deadline.val + ((cp.step_count.val : ℤ) + 1) * (m.claim_window_secs.val : ℤ) < now.val →
              bitLateMirror m'.flags = true ∧ isWinAllBool o' (bitIsP1 m'.flags) = false) := by
      intro is_dg hdg_nw
      cases is_dg with
      | true =>
        have hrnw := hdg_nw rfl
        simp only [↓reduceIte, outcome_to_u8_spec, bind_ok]
        exact ⟨_, rfl, hst, rfl, raw, hcode_raw, fun _ => hrnw, fun hle => by omega,
          fun _ => ⟨hlm, hrnw⟩⟩
      | false =>
        simp only [Bool.false_eq_true, ↓reduceIte]
        cases hlos : isLoseAllBool raw (bitIsP1 m.flags) with
        | false =>
          simp only [Bool.false_eq_true, ↓reduceIte, flag_is_late_mirror_claim_spec, hlm, bind_ok]
          obtain ⟨reb, hreb_eq, hreb_val⟩ := effective_rebuttal_close_deadline_ok m hlo hhi hce
          rw [hreb_eq]
          dsimp only [core.result.Result.Insts.CoreOpsTry.branch]
          simp only [bind_ok]
          have hnotgt_r : ¬ (now > reb) := by
            intro h
            have h1 : reb.val < now.val := by simpa [gt_iff_lt] using h
            omega
          set capped := capLateMirror true raw (bitIsP1 m.flags)
          have hcode_cap : outcome_from_u8 (outcomeCode capped) = ok (some capped) :=
            (outcome_u8_bijection (outcomeCode capped) capped).mpr (outcome_to_u8_spec capped)
          have hcap_nw : isWinAllBool capped (bitIsP1 m.flags) = false := by
            obtain ⟨o', ho'_eq, ho'_nw, _, _, _⟩ :=
              cap_late_mirror_outcome_no_win_all raw (bitIsP1 m.flags)
            rw [cap_late_mirror_outcome_spec] at ho'_eq
            have heq : capped = o' := ok_inj ho'_eq
            rw [heq]; rw [is_xleg_win_all_spec] at ho'_nw; exact ok_inj ho'_nw
          simp only [hnotgt_r, ↓reduceIte, cap_late_mirror_outcome_spec, outcome_to_u8_spec, bind_ok]
          exact ⟨_, rfl, hst, rfl, capped, hcode_cap, fun _ => hcap_nw, fun hle => by omega,
            fun _ => ⟨hlm, hcap_nw⟩⟩
        | true =>
          rcases hrebut with hnotlos | hstep4
          · exact absurd hlos (by rw [hnotlos]; decide)
          · simp only [↓reduceIte]
            rw [hstep4]
            obtain ⟨lo, hlo_eq, hlo_val⟩ := effective_late_mirror_open_deadline_step4_ok m hlo hhi hce
            rw [hlo_eq]
            dsimp only [core.result.Result.Insts.CoreOpsTry.branch]
            simp only [bind_ok]
            have hnotgt_lo : ¬ (now > lo) := by
              intro h
              have h1 : lo.val < now.val := by simpa [gt_iff_lt] using h
              omega
            obtain ⟨f', hf'_eq, hf'_late, hf'_p1, _, _⟩ :=
              set_late_mirror_claim_flag_independence m.flags
            rw [flag_is_late_mirror_claim_spec] at hf'_late
            rw [flag_is_p1_spec, flag_is_p1_spec] at hf'_p1
            have hp1_eq : bitIsP1 f' = bitIsP1 m.flags := ok_inj hf'_p1
            have hrnw : isWinAllBool raw (bitIsP1 f') = false := by
              rw [hp1_eq]
              have hdu := (win_all_lose_all_duality raw (bitIsP1 m.flags)).2.2.1
              cases hw : isWinAllBool raw (bitIsP1 m.flags) with
              | false => rfl
              | true => exact False.elim (hdu ⟨hw, hlos⟩)
            simp only [hnotgt_lo, ↓reduceIte, hf'_eq, outcome_to_u8_spec, bind_ok]
            exact ⟨_, rfl, hst, rfl, raw, hcode_raw, fun _ => hrnw,
              fun hle => by rw [← hstep4] at hle; omega,
              fun _ => ⟨ok_inj hf'_late, hrnw⟩⟩
    cases isWinAllBool prev_o (bitIsP1 m.flags) with
    | false =>
      simp only [Bool.false_eq_true, ↓reduceIte, bind_ok]
      exact hpast false (fun h => Bool.noConfusion h)
    | true =>
      simp only [↓reduceIte, bind_ok]
      refine hpast _ ?_
      intro h
      cases hw : isWinAllBool raw (bitIsP1 m.flags) with
      | false => rfl
      | true => rw [hw] at h; cases h

/-- **Pool & Match Soundness of `plan_counter_equivocation` (`ISA-CHAIN-1`):**
    Clears `LATE_MIRROR_CLAIM_FLAG` and stores uncapped `equivocation_outcome` so prior
    late-mirror poisoning can NEVER strip equivocation slash profit (`WinAll`) from an honest player. -/
theorem plan_counter_equivocation_spec
    (m : CoreXMatch) (step_a step_b : Std.U8) (digests_distinct : Bool) (now : Std.I64) :
    plan_counter_equivocation m step_a step_b digests_distinct now ⦃ resPost fun m' =>
      let raw := equivOutcome (bitIsP1 m.flags) m.local_equivocated true
      isActiveLockedStatus m.status = true ∧
      m.counter_equivocated = false ∧
      now.val ≤ min (m.claim_window_end.val - (m.claim_window_secs.val : ℤ))
                    (m.match_deadline.val + 7 * (m.claim_window_secs.val : ℤ)) ∧
      step_a.val ≤ 4 ∧ step_a = step_b ∧ digests_distinct = true ∧
      m'.status = XMatchStatusCore.Claiming ∧
      m'.counter_equivocated = true ∧
      m'.local_equivocated = m.local_equivocated ∧
      m'.best_step_count = EQUIVOCATION_FINAL_STEP ∧
      m'.best_outcome_kind = outcomeCode raw ∧
      outcome_from_u8 m'.best_outcome_kind = ok (some raw) ∧
      m'.flags = m.flags &&& (~~~ LATE_MIRROR_CLAIM_FLAG) ∧
      bitLateMirror m'.flags = false ∧
      bitIsP1 m'.flags = bitIsP1 m.flags ∧
      bitClaimExtended m'.flags = bitClaimExtended m.flags ∧
      bitMirrorClamped m'.flags = bitMirrorClamped m.flags ∧
      (m.local_equivocated = false → isWinAllBool raw (bitIsP1 m'.flags) = true) ∧
      m'.stake_lamports = m.stake_lamports ∧
      m'.tranche_lamports = m.tranche_lamports ∧
      m'.fund_deadline = m.fund_deadline ∧
      m'.match_deadline = m.match_deadline ∧
      m'.locked_at = m.locked_at ∧
      m'.claim_window_end = m.claim_window_end ∧
      m'.claim_window_secs = m.claim_window_secs ⦄ := by
  unfold plan_counter_equivocation
  rw [can_submit_counter_equivocation_spec]
  simp only [bind_ok]
  cases hact : isActiveLockedStatus m.status with
  | false => simp
  | true =>
    cases hceq : m.counter_equivocated with
    | true => simp
    | false =>
      simp only [Bool.not_false, Bool.and_self, ↓reduceIte]
      step_res (effective_dispute_close_deadline_spec m)
      intro ed hed
      by_cases hgt_ed : now > ed
      · simp [hgt_ed]
      · simp only [hgt_ed, ↓reduceIte]
        have hle_ed : now.val ≤ ed.val := by
          have h1 : ¬ (ed.val < now.val) := by simpa [gt_iff_lt] using hgt_ed
          omega
        by_cases hsa : step_a > TERMINAL_STEP_COUNT
        · simp [hsa]
        · simp only [hsa, ↓reduceIte]
          have hterm : (TERMINAL_STEP_COUNT : Std.U8).val = 4 := by
            unfold TERMINAL_STEP_COUNT; decide
          have hsa_le : step_a.val ≤ 4 := by
            have h1 : ¬ (4 < step_a.val) := by simpa [gt_iff_lt, hterm] using hsa
            omega
          by_cases hne : step_a != step_b
          · simp [hne]
          · simp only [hne, Bool.false_eq_true, ↓reduceIte]
            have hab : step_a = step_b := by
              have hf : (step_a != step_b) = false := by cases h : (step_a != step_b) <;> simp_all
              exact beq_iff_eq.mp (by simpa [bne] using hf)
            cases hdd : digests_distinct with
            | false => simp
            | true =>
              obtain ⟨f', hf'_eq, hf'_late, hf'_p1, hf'_ext, hf'_cl⟩ :=
                clear_late_mirror_claim_flag_independence m.flags
              have hf'_val : f' = m.flags &&& (~~~ LATE_MIRROR_CLAIM_FLAG) := by
                rw [clear_late_mirror_claim_flag_spec] at hf'_eq
                exact (ok_inj hf'_eq).symm
              rw [flag_is_late_mirror_claim_spec] at hf'_late
              rw [flag_is_p1_spec, flag_is_p1_spec] at hf'_p1
              rw [flag_claim_extended_spec, flag_claim_extended_spec] at hf'_ext
              rw [flagIsMirrorLockClamped_eq, flagIsMirrorLockClamped_eq] at hf'_cl
              have hp1_eq : bitIsP1 f' = bitIsP1 m.flags := ok_inj hf'_p1
              simp only [↓reduceIte, flag_is_p1_spec,
                (equivocation_outcome_spec (bitIsP1 m.flags) m.local_equivocated true).1,
                hf'_eq, outcome_to_u8_spec, bind_ok]; open_res
              set raw := equivOutcome (bitIsP1 m.flags) m.local_equivocated true
              have hcode : outcome_from_u8 (outcomeCode raw) = ok (some raw) :=
                (outcome_u8_bijection (outcomeCode raw) raw).mpr (outcome_to_u8_spec raw)
              have hwin : m.local_equivocated = false → isWinAllBool raw (bitIsP1 f') = true := by
                intro hnl
                rw [hp1_eq]
                unfold raw equivOutcome
                rw [hnl]
                cases bitIsP1 m.flags <;> rfl
              exact ⟨trivial, trivial, by omega, hsa_le, hab, trivial, rfl, rfl, rfl, rfl, rfl, hcode,
                hf'_val, ok_inj hf'_late, hp1_eq, ok_inj hf'_ext, hf'_cl, hwin,
                rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩

theorem plan_local_equivocation_spec
    (m : CoreXMatch) (step_a step_b : Std.U8) (digests_distinct : Bool) :
    plan_local_equivocation m step_a step_b digests_distinct ⦃ resPost fun m' =>
      let verdict := equivOutcome (bitIsP1 m.flags) true m.counter_equivocated
      isActiveLockedStatus m.status = true ∧
      m.local_equivocated = false ∧
      step_a.val ≤ 4 ∧ step_a = step_b ∧ digests_distinct = true ∧
      m'.status = XMatchStatusCore.Claiming ∧
      m'.local_equivocated = true ∧
      m'.counter_equivocated = m.counter_equivocated ∧
      m'.best_step_count = EQUIVOCATION_FINAL_STEP ∧
      m'.best_outcome_kind = outcomeCode verdict ∧
      outcome_from_u8 m'.best_outcome_kind = ok (some verdict) ∧
      -- Local equivocation NEVER produces WinAll (and equals capLateMirror for any late flag!)
      isWinAllBool verdict (bitIsP1 m'.flags) = false ∧
      capLateMirror (bitLateMirror m'.flags) verdict (bitIsP1 m'.flags) = verdict ∧
      m'.flags = m.flags ∧
      m'.stake_lamports = m.stake_lamports ∧
      m'.tranche_lamports = m.tranche_lamports ∧
      m'.fund_deadline = m.fund_deadline ∧
      m'.match_deadline = m.match_deadline ∧
      m'.locked_at = m.locked_at ∧
      m'.claim_window_end = m.claim_window_end ∧
      m'.claim_window_secs = m.claim_window_secs ⦄ := by
  unfold plan_local_equivocation
  rw [can_prove_local_equivocation_spec]
  simp only [bind_ok]
  cases hact : isActiveLockedStatus m.status with
  | false => simp
  | true =>
    cases hleq : m.local_equivocated with
    | true => simp
    | false =>
      simp only [Bool.not_false, Bool.and_self, ↓reduceIte]
      by_cases hsa : step_a > TERMINAL_STEP_COUNT
      · simp [hsa]
      · simp only [hsa, ↓reduceIte]
        have hterm : (TERMINAL_STEP_COUNT : Std.U8).val = 4 := by
          unfold TERMINAL_STEP_COUNT; decide
        have hsa_le : step_a.val ≤ 4 := by
          have h1 : ¬ (4 < step_a.val) := by simpa [gt_iff_lt, hterm] using hsa
          omega
        by_cases hne : step_a != step_b
        · simp [hne]
        · simp only [hne, Bool.false_eq_true, ↓reduceIte]
          have hab : step_a = step_b := by
            have hf : (step_a != step_b) = false := by cases h : (step_a != step_b) <;> simp_all
            exact beq_iff_eq.mp (by simpa [bne] using hf)
          cases hdd : digests_distinct with
          | false => simp
          | true =>
            simp only [↓reduceIte, flag_is_p1_spec,
              (equivocation_outcome_spec (bitIsP1 m.flags) true m.counter_equivocated).1,
              outcome_to_u8_spec, bind_ok]; open_res
            set verdict := equivOutcome (bitIsP1 m.flags) true m.counter_equivocated
            have hcode : outcome_from_u8 (outcomeCode verdict) = ok (some verdict) :=
              (outcome_u8_bijection (outcomeCode verdict) verdict).mpr (outcome_to_u8_spec verdict)
            have hnw : isWinAllBool verdict (bitIsP1 m.flags) = false := by
              unfold verdict equivOutcome
              cases bitIsP1 m.flags <;> cases m.counter_equivocated <;> rfl
            have hcap_id : capLateMirror (bitLateMirror m.flags) verdict (bitIsP1 m.flags) = verdict := by
              simp [capLateMirror, hnw]
            exact ⟨trivial, trivial, hsa_le, hab, trivial, rfl, rfl, rfl, rfl, rfl, hcode, hnw, hcap_id,
              rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩

/-- **Order-Independence (Commutativity) of Local and Counter Equivocation Proofs:**
    For any active match (`Locked | Claiming`, neither party yet equivocated), applying
    `plan_local_equivocation` then `plan_counter_equivocation` produces the EXACT SAME
    `CoreXMatch` (`TimeoutBothForfeit`, `best_step_count = 255`, both flags `true`) as
    applying `plan_counter_equivocation` then `plan_local_equivocation`! -/
theorem equivocation_order_independence
    (m m_lc m_cl m1 m2 : CoreXMatch)
    (sa1 sb1 sa2 sb2 : Std.U8) (dd1 dd2 : Bool) (now : Std.I64)
    (hl1 : plan_local_equivocation m sa1 sb1 dd1 = ok (core.result.Result.Ok m1))
    (hc2 : plan_counter_equivocation m1 sa2 sb2 dd2 now = ok (core.result.Result.Ok m_lc))
    (hc1 : plan_counter_equivocation m sa2 sb2 dd2 now = ok (core.result.Result.Ok m2))
    (hl2 : plan_local_equivocation m2 sa1 sb1 dd1 = ok (core.result.Result.Ok m_cl)) :
    m_lc = m_cl ∧
    m_lc.best_outcome_kind = outcomeCode XOutcomeCore.TimeoutBothForfeit ∧
    m_lc.best_step_count = EQUIVOCATION_FINAL_STEP ∧
    m_lc.local_equivocated = true ∧
    m_lc.counter_equivocated = true := by
  rcases ok_val_of_res_spec (plan_local_equivocation_spec m sa1 sb1 dd1) hl1 with
    ⟨_, _, _, _, _, _, h_l1_le, h_l1_ce, _, _, _, _, _, h_l1_f, h_l1_s, h_l1_t,
     h_l1_fd, h_l1_md, h_l1_la, h_l1_cwe, h_l1_cws⟩
  rcases ok_val_of_res_spec (plan_counter_equivocation_spec m1 sa2 sb2 dd2 now) hc2 with
    ⟨_, _, _, _, _, _, h_c2_st, h_c2_ce, h_c2_le, h_c2_bs, h_c2_bo, _, h_c2_f, _, _, _, _, _,
     h_c2_s, h_c2_t, h_c2_fd, h_c2_md, h_c2_la, h_c2_cwe, h_c2_cws⟩
  rcases ok_val_of_res_spec (plan_counter_equivocation_spec m sa2 sb2 dd2 now) hc1 with
    ⟨_, _, _, _, _, _, _, h_c1_ce, h_c1_le, _, _, _, h_c1_f, _, _, _, _, _,
     h_c1_s, h_c1_t, h_c1_fd, h_c1_md, h_c1_la, h_c1_cwe, h_c1_cws⟩
  rcases ok_val_of_res_spec (plan_local_equivocation_spec m2 sa1 sb1 dd1) hl2 with
    ⟨_, _, _, _, _, h_l2_st, h_l2_le, h_l2_ce, h_l2_bs, h_l2_bo, _, _, _, h_l2_f, h_l2_s, h_l2_t,
     h_l2_fd, h_l2_md, h_l2_la, h_l2_cwe, h_l2_cws⟩
  have hlc_o : m_lc.best_outcome_kind = outcomeCode XOutcomeCore.TimeoutBothForfeit := by
    rw [h_c2_bo, h_l1_le]
    simp [equivOutcome]
  have hcl_o : m_cl.best_outcome_kind = outcomeCode XOutcomeCore.TimeoutBothForfeit := by
    rw [h_l2_bo, h_c1_ce]
    simp [equivOutcome]
  have heq : m_lc = m_cl := by
    cases m_lc; cases m_cl
    dsimp only at *
    congr 1
    · rw [h_c2_f, h_l1_f, h_l2_f, h_c1_f]
    · rw [h_c2_s, h_l1_s, h_l2_s, h_c1_s]
    · rw [h_c2_t, h_l1_t, h_l2_t, h_c1_t]
    · rw [h_c2_fd, h_l1_fd, h_l2_fd, h_c1_fd]
    · rw [h_c2_md, h_l1_md, h_l2_md, h_c1_md]
    · rw [h_c2_la, h_l1_la, h_l2_la, h_c1_la]
    · rw [h_c2_cwe, h_l1_cwe, h_l2_cwe, h_c1_cwe]
    · rw [h_c2_cws, h_l1_cws, h_l2_cws, h_c1_cws]
    · rw [h_c2_bs, h_l2_bs]
    · rw [hlc_o, hcl_o]
    · rw [h_c2_le, h_l1_le, h_l2_le]
    · rw [h_c2_ce, h_l2_ce, h_c1_ce]
    · rw [h_c2_st, h_l2_st]
  exact ⟨heq, hlc_o, h_c2_bs, by rw [h_c2_le, h_l1_le], h_c2_ce⟩

/-- Exact settlement accounting postcondition shared by `plan_execute_settlement`,
    `plan_settle_xmatch`, and `plan_settle_xclaim`. -/
def SettlementPost (next_match : CoreXMatch) (pool : CoreXPool) (outcome : XOutcomeCore)
    (pool_lamports pool_rent_floor xmatch_lamports xmatch_rent_floor : Std.U64)
    (plan : SettleXMatchPlan) : Prop :=
  plan.xmatch = next_match ∧
  plan.outcome = outcome ∧
  next_match.tranche_lamports.val ≤ pool.locked_lamports.val ∧
  plan.pool.locked_lamports.val = pool.locked_lamports.val - next_match.tranche_lamports.val ∧
  plan.pool.free_lamports.val =
    pool.free_lamports.val + plan.split.tranche_released.val + plan.split.to_pool_reimburse.val ∧
  plan.pool.max_tranche_lamports = pool.max_tranche_lamports ∧
  plan.pool.max_claim_window_secs = pool.max_claim_window_secs ∧
  plan.pool.skew_margin_secs = pool.skew_margin_secs ∧
  plan.tranche_consumed.val = next_match.tranche_lamports.val - plan.split.tranche_released.val ∧
  plan.split.tranche_released.val ≤ next_match.tranche_lamports.val ∧
  plan.from_match_to_player.val = plan.split.to_player.val - plan.tranche_consumed.val ∧
  plan.from_match_total.val = next_match.stake_lamports.val ∧
  plan.effective_to_treasury.val + plan.effective_to_prize.val =
    plan.split.to_treasury.val + plan.split.to_prize.val ∧
  -- Exact global lamport conservation across pool + match + external payouts!
  plan.pool.free_lamports.val + plan.pool.locked_lamports.val +
    plan.split.to_player.val + plan.effective_to_treasury.val + plan.effective_to_prize.val =
    pool.free_lamports.val + pool.locked_lamports.val + next_match.stake_lamports.val ∧
  -- Exact external outflow bound (`≤ stake + tranche`):
  plan.split.to_player.val + plan.effective_to_treasury.val + plan.effective_to_prize.val ≤
    next_match.stake_lamports.val + next_match.tranche_lamports.val ∧
  -- Non-WinAll zero float drain:
  (isWinAllBool outcome (bitIsP1 next_match.flags) = false →
    plan.tranche_consumed.val = 0 ∧
    plan.split.tranche_released.val = next_match.tranche_lamports.val ∧
    pool.free_lamports.val + next_match.tranche_lamports.val ≤ plan.pool.free_lamports.val) ∧
  -- Rent floor preservation:
  pool_rent_floor.val ≤ pool_lamports.val - plan.tranche_consumed.val ∧
  xmatch_rent_floor.val ≤ xmatch_lamports.val - next_match.stake_lamports.val

theorem plan_execute_settlement_spec
    (next_match : CoreXMatch) (pool : CoreXPool) (outcome : XOutcomeCore)
    (treasury_split_bps : Std.U16) (tournament_finalized : Bool)
    (pool_lamports pool_rent_floor xmatch_lamports xmatch_rent_floor : Std.U64) :
    plan_execute_settlement next_match pool outcome treasury_split_bps tournament_finalized
      pool_lamports pool_rent_floor xmatch_lamports xmatch_rent_floor
      ⦃ resPost (SettlementPost next_match pool outcome
          pool_lamports pool_rent_floor xmatch_lamports xmatch_rent_floor) ⦄ := by
  unfold plan_execute_settlement
  rw [flag_is_p1_spec]
  simp only [bind_ok]
  step_res (compute_xleg_payoff_spec outcome (bitIsP1 next_match.flags)
    next_match.stake_lamports next_match.tranche_lamports treasury_split_bps)
  intro split hs
  simp only [lift, bind_ok]
  step_ok_or (u64_checked_sub_opt pool.locked_lamports next_match.tranche_lamports)
  intro nl ⟨hnl_le, hnl⟩
  step_ok_or (u64_checked_add_opt split.tranche_released split.to_pool_reimburse)
  intro b2f hb2f
  step_ok_or (u64_checked_add_opt pool.free_lamports b2f)
  intro nf hnf
  step_res (route_xleg_prize_for_tournament_spec split.to_treasury split.to_prize tournament_finalized)
  intro ⟨et, ep⟩ hroute
  step_ok_or (u64_checked_sub_opt next_match.tranche_lamports split.tranche_released)
  intro tc ⟨htc_le, htc⟩
  step_ok_or (u64_checked_sub_opt split.to_player tc)
  intro fmp ⟨hfmp_le, hfmp⟩
  step_ok_or (u64_checked_add_opt et split.to_pool_reimburse)
  intro fm1 hfm1
  step_ok_or (u64_checked_add_opt fm1 ep)
  intro fm2 hfm2
  step_ok_or (u64_checked_add_opt fm2 fmp)
  intro fmt hfmt
  by_cases hne : fmt != next_match.stake_lamports
  · simp [hne]
  · simp only [hne, Bool.false_eq_true, ↓reduceIte]
    have hfmt_eq : fmt.val = next_match.stake_lamports.val := by
      have hf : (fmt != next_match.stake_lamports) = false := by
        cases h : (fmt != next_match.stake_lamports) <;> simp_all
      have heq : fmt = next_match.stake_lamports := beq_iff_eq.mp (by simpa [bne] using hf)
      rw [heq]
    by_cases hpr : core.num.U64.saturating_sub pool_lamports tc < pool_rent_floor
    · simp [hpr]
    · simp only [hpr, ↓reduceIte]
      have hpr_ok : pool_rent_floor.val ≤ pool_lamports.val - tc.val := by
        have h1 : ¬ ((core.num.U64.saturating_sub pool_lamports tc).val < pool_rent_floor.val) := by
          simpa using hpr
        rw [u64_saturating_sub_val] at h1; omega
      by_cases hmr : core.num.U64.saturating_sub xmatch_lamports fmt < xmatch_rent_floor
      · simp [hmr]
      · simp only [hmr, ↓reduceIte, outcome_local_won_spec, bind_ok]; open_res
        unfold SettlementPost; dsimp only
        have hmr_ok : xmatch_rent_floor.val ≤ xmatch_lamports.val - next_match.stake_lamports.val := by
          have h1 : ¬ ((core.num.U64.saturating_sub xmatch_lamports fmt).val < xmatch_rent_floor.val) := by
            simpa using hmr
          rw [u64_saturating_sub_val] at h1; omega
        refine ⟨rfl, rfl, hnl_le, hnl, by omega, rfl, rfl, rfl, htc, htc_le, hfmp, hfmt_eq,
          hroute.1, by omega, by omega, ?_, hpr_ok, hmr_ok⟩
        intro hnw
        have hrel := (hs.2.2.2.2.2.2.1 hnw).1
        exact ⟨by omega, hrel, by omega⟩

/-- **Non-Terminal Post-Rebuttal `OutcomeCert` Downgrade Specification (`plan_downgrade_xclaim_with_cert`):**
    Closes Attack 1C' (`Settled(KeepStake)` at `D + 6*W` vs. `counter_equivocation` at `≤ D + 7*W`)
    by allowing a verified 3-of-3 non-`WinAll`, non-`LoseAll` `OutcomeCert` to downgrade
    `Claiming(WinAll) → Claiming(o)` deadline-free without terminating the leg early (so
    `plan_local_equivocation` remains open, `best_step_count` is bumped to `≥ 4` blocking any
    checkpoint re-promotion, and `best_step_count = 255` is preserved when equivocated). -/
theorem plan_downgrade_xclaim_with_cert_spec
    (m : CoreXMatch) (outcome_kind step_count : Std.U8) :
    plan_downgrade_xclaim_with_cert m outcome_kind step_count
      ⦃ resPost fun m' =>
        m.status = XMatchStatusCore.Claiming ∧
        m.local_equivocated = false ∧
        (∃ o prev_o,
          outcome_from_u8 outcome_kind = ok (some o) ∧
          (step_count.val = 4 ∨ isTimeoutBool o = true) ∧
          outcome_from_u8 m.best_outcome_kind = ok (some prev_o) ∧
          isWinAllBool prev_o (bitIsP1 m.flags) = true ∧
          isLoseAllBool o (bitIsP1 m.flags) = false ∧
          isWinAllBool o (bitIsP1 m.flags) = false ∧
          m'.best_outcome_kind = outcomeCode o ∧
          outcome_from_u8 m'.best_outcome_kind = ok (some o)) ∧
        m'.status = XMatchStatusCore.Claiming ∧
        (m.best_step_count.val < 4 → m'.best_step_count = TERMINAL_STEP_COUNT) ∧
        (4 ≤ m.best_step_count.val → m'.best_step_count = m.best_step_count) ∧
        4 ≤ m'.best_step_count.val ∧
        m'.flags = m.flags ∧
        m'.stake_lamports = m.stake_lamports ∧
        m'.tranche_lamports = m.tranche_lamports ∧
        m'.fund_deadline = m.fund_deadline ∧
        m'.match_deadline = m.match_deadline ∧
        m'.locked_at = m.locked_at ∧
        m'.claim_window_end = m.claim_window_end ∧
        m'.claim_window_secs = m.claim_window_secs ∧
        m'.local_equivocated = false ∧
        m'.counter_equivocated = m.counter_equivocated ⦄ := by
  unfold plan_downgrade_xclaim_with_cert
  cases hst : m.status with
  | None | Funded | Locked | Settled | ClaimSettled | RefundedNoCert | RefundedTimeout =>
    simp [bind_ok, uncurry]
  | Claiming =>
    simp only [bind_ok, uncurry, ↓reduceIte]
    cases hleq : m.local_equivocated with
    | true => simp
    | false =>
      simp only [Bool.false_eq_true, ↓reduceIte]
      step_res (validate_terminal_outcome_spec outcome_kind step_count)
      intro o ⟨ho, hst_ok⟩
      rw [flag_is_p1_spec]
      simp only [bind_ok, is_xleg_lose_all_spec]
      cases hlos : isLoseAllBool o (bitIsP1 m.flags) with
      | true => simp
      | false =>
        simp only [Bool.false_eq_true, ↓reduceIte, is_xleg_win_all_spec, bind_ok]
        cases hwin : isWinAllBool o (bitIsP1 m.flags) with
        | true => simp
        | false =>
          simp only [Bool.false_eq_true, ↓reduceIte]
          have hbo_spec : outcome_from_u8 m.best_outcome_kind
              ⦃ optPost fun prev_o => outcome_from_u8 m.best_outcome_kind = ok (some prev_o) ⦄ := by
            by_cases hle : m.best_outcome_kind.val ≤ 8
            · rcases (outcome_to_from_u8 m.best_outcome_kind).1 hle with ⟨po, hpo, _⟩
              rw [hpo]; simp
            · rw [(outcome_to_from_u8 m.best_outcome_kind).2 (by omega)]; simp
          step_m_ok_or hbo_spec
          intro prev_o hprev_o
          dsimp only
          cases hpw : isWinAllBool prev_o (bitIsP1 m.flags) with
          | false => simp
          | true =>
            simp only [↓reduceIte, outcome_to_u8_spec, bind_ok]
            have hcode_o : outcome_from_u8 (outcomeCode o) = ok (some o) :=
              (outcome_u8_bijection (outcomeCode o) o).mpr (outcome_to_u8_spec o)
            have hterm4 : (TERMINAL_STEP_COUNT : Std.U8).val = 4 := by
              unfold TERMINAL_STEP_COUNT; decide
            by_cases hlt : m.best_step_count < TERMINAL_STEP_COUNT
            · simp only [hlt, ↓reduceIte]; open_res
              have hlt4 : m.best_step_count.val < 4 := by
                have h1 : m.best_step_count.val < TERMINAL_STEP_COUNT.val := by simpa using hlt
                omega
              exact ⟨trivial, trivial, ⟨o, prev_o, ho, hst_ok, hprev_o, hpw, hlos, hwin, rfl, hcode_o⟩,
                rfl, fun _ => rfl, fun hge => by omega, by omega,
                rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩
            · simp only [hlt, ↓reduceIte]; open_res
              have hge4 : 4 ≤ m.best_step_count.val := by
                have h1 : ¬ (m.best_step_count.val < TERMINAL_STEP_COUNT.val) := by simpa using hlt
                omega
              exact ⟨trivial, trivial, ⟨o, prev_o, ho, hst_ok, hprev_o, hpw, hlos, hwin, rfl, hcode_o⟩,
                rfl, fun hlt4 => by omega, fun _ => rfl, hge4,
                rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩

/-- Constructive `plan_downgrade_xclaim_with_cert` execution (deadline-free on any un-equivocated
    `Claiming(WinAll)` match given a valid 3-of-3 non-`WinAll`, non-`LoseAll` `OutcomeCert`). -/
theorem plan_downgrade_xclaim_with_cert_ok
    (m : CoreXMatch) (o prev_o : XOutcomeCore) (step_count : Std.U8)
    (hst : m.status = XMatchStatusCore.Claiming)
    (hleq : m.local_equivocated = false)
    (hstep_ok : step_count = TERMINAL_STEP_COUNT ∨ isTimeoutBool o = true)
    (hprev : outcome_from_u8 m.best_outcome_kind = ok (some prev_o))
    (hpw : isWinAllBool prev_o (bitIsP1 m.flags) = true)
    (hnl : isLoseAllBool o (bitIsP1 m.flags) = false)
    (hnw : isWinAllBool o (bitIsP1 m.flags) = false) :
    ∃ m', plan_downgrade_xclaim_with_cert m (outcomeCode o) step_count =
      ok (core.result.Result.Ok m') ∧
      m'.status = XMatchStatusCore.Claiming ∧
      m'.best_outcome_kind = outcomeCode o ∧
      outcome_from_u8 m'.best_outcome_kind = ok (some o) ∧
      4 ≤ m'.best_step_count.val ∧
      m'.local_equivocated = false ∧
      m'.counter_equivocated = m.counter_equivocated ∧
      m'.flags = m.flags := by
  have hcode : outcome_from_u8 (outcomeCode o) = ok (some o) :=
    (outcome_u8_bijection (outcomeCode o) o).mpr (outcome_to_u8_spec o)
  have hval_ok : validate_terminal_outcome (outcomeCode o) step_count = ok (core.result.Result.Ok o) := by
    unfold validate_terminal_outcome
    rw [hcode]
    simp only [core.option.Option.ok_or, core.result.Result.Insts.CoreOpsTry.branch, bind_ok]
    rcases hstep_ok with rfl | ht
    · simp [bne_self_eq_false]
    · by_cases hne : step_count != TERMINAL_STEP_COUNT
      · simp [hne, is_timeout_outcome_spec, ht]
      · simp [hne]
  have hterm4 : (TERMINAL_STEP_COUNT : Std.U8).val = 4 := by
    unfold TERMINAL_STEP_COUNT; decide
  unfold plan_downgrade_xclaim_with_cert
  rw [hst, hleq]
  simp only [bind_ok, uncurry, ↓reduceIte, Bool.false_eq_true, hval_ok,
    core.result.Result.Insts.CoreOpsTry.branch, flag_is_p1_spec,
    is_xleg_lose_all_spec, hnl, is_xleg_win_all_spec, hnw, hprev,
    core.option.Option.ok_or, hpw, outcome_to_u8_spec]
  by_cases hlt : m.best_step_count < TERMINAL_STEP_COUNT
  · simp only [hlt, ↓reduceIte]
    exact ⟨_, rfl, rfl, rfl, hcode, by dsimp only; omega, rfl, rfl, rfl⟩
  · simp only [hlt, ↓reduceIte]
    have hge4 : 4 ≤ m.best_step_count.val := by
      have h1 : ¬ (m.best_step_count.val < TERMINAL_STEP_COUNT.val) := by simpa using hlt
      omega
    exact ⟨_, rfl, rfl, rfl, hcode, hge4, rfl, rfl, rfl⟩

theorem plan_settle_xmatch_spec
    (m : CoreXMatch) (pool : CoreXPool) (outcome_kind step_count : Std.U8)
    (now : Std.I64) (treasury_split_bps : Std.U16) (tournament_finalized : Bool)
    (pool_lamports pool_rent_floor xmatch_lamports xmatch_rent_floor : Std.U64) :
    plan_settle_xmatch m pool outcome_kind step_count now treasury_split_bps tournament_finalized
      pool_lamports pool_rent_floor xmatch_lamports xmatch_rent_floor
      ⦃ resPost fun plan =>
        isActiveLockedStatus m.status = true ∧
        outcome_from_u8 outcome_kind = ok (some plan.outcome) ∧
        (m.local_equivocated = true → m.status = XMatchStatusCore.Claiming →
          isLoseAllBool plan.outcome (bitIsP1 m.flags) = true) ∧
        (isLoseAllBool plan.outcome (bitIsP1 m.flags) = false →
          now.val ≤ min (min (m.claim_window_end.val - (m.claim_window_secs.val : ℤ))
                             (m.match_deadline.val + 7 * (m.claim_window_secs.val : ℤ))
                          - (m.claim_window_secs.val : ℤ))
                        (m.match_deadline.val + 6 * (m.claim_window_secs.val : ℤ))) ∧
        SettlementPost { m with status := XMatchStatusCore.Settled } pool plan.outcome
          pool_lamports pool_rent_floor xmatch_lamports xmatch_rent_floor plan ⦄ := by
  unfold plan_settle_xmatch
  cases hst : m.status with
  | None | Funded | Settled | ClaimSettled | RefundedNoCert | RefundedTimeout =>
    simp [bind_ok, uncurry]
  | Locked =>
    simp only [bind_ok, uncurry, ↓reduceIte]
    step_res (validate_terminal_outcome_spec outcome_kind step_count)
    intro o ⟨ho, _⟩
    rw [flag_is_p1_spec, can_settle_xmatch_spec]
    simp only [bind_ok, ↓reduceIte, is_xleg_lose_all_spec]
    cases hlos : isLoseAllBool o (bitIsP1 m.flags) with
    | true =>
      simp only [↓reduceIte]
      refine WP.spec_mono (plan_execute_settlement_spec _ _ _ _ _ _ _ _ _) (resPost_mono ?_)
      intro plan hsp
      rw [hsp.2.1]
      exact ⟨by simp [isActiveLockedStatus], ho, (fun _ hcl => by cases hcl),
        (fun hf => absurd hlos (by rw [hf]; decide)), hsp⟩
    | false =>
      simp only [Bool.false_eq_true, ↓reduceIte]
      step_res (effective_rebuttal_close_deadline_spec _)
      intro ed hed
      dsimp only at hed
      by_cases hgt : now > ed
      · simp [hgt]
      · simp only [hgt, ↓reduceIte]
        have hle : now.val ≤ ed.val := by
          have h1 : ¬ (ed.val < now.val) := by simpa [gt_iff_lt] using hgt
          omega
        refine WP.spec_mono (plan_execute_settlement_spec _ _ _ _ _ _ _ _ _) (resPost_mono ?_)
        intro plan hsp
        rw [hsp.2.1]
        exact ⟨by simp [isActiveLockedStatus], ho,
          (fun _ hcl => by cases hcl), (fun _ => by omega), hsp⟩
  | Claiming =>
    simp only [bind_ok, uncurry, ↓reduceIte]
    step_res (validate_terminal_outcome_spec outcome_kind step_count)
    intro o ⟨ho, _⟩
    rw [flag_is_p1_spec, can_settle_xmatch_spec]
    simp only [bind_ok]
    by_cases hleq : m.local_equivocated = true
    · simp only [hleq, Bool.not_true, Bool.false_eq_true, ↓reduceIte, is_xleg_lose_all_spec, bind_ok]
      cases hlos : isLoseAllBool o (bitIsP1 m.flags) with
      | false => simp
      | true =>
        simp only [↓reduceIte]
        refine WP.spec_mono (plan_execute_settlement_spec _ _ _ _ _ _ _ _ _) (resPost_mono ?_)
        intro plan hsp
        rw [hsp.2.1]
        exact ⟨by simp [isActiveLockedStatus], ho, (fun _ _ => hlos),
          (fun hf => absurd hlos (by rw [hf]; decide)), hsp⟩
    · have hleqf : m.local_equivocated = false := by
        cases h : m.local_equivocated <;> simp_all
      simp only [hleqf, Bool.not_false, ↓reduceIte, is_xleg_lose_all_spec, bind_ok]
      cases hlos : isLoseAllBool o (bitIsP1 m.flags) with
      | true =>
        simp only [↓reduceIte]
        refine WP.spec_mono (plan_execute_settlement_spec _ _ _ _ _ _ _ _ _) (resPost_mono ?_)
        intro plan hsp
        rw [hsp.2.1]
        exact ⟨by simp [isActiveLockedStatus], ho, (fun h _ => by cases h),
          (fun hf => absurd hlos (by rw [hf]; decide)), hsp⟩
      | false =>
        simp only [Bool.false_eq_true, ↓reduceIte]
        step_res (effective_rebuttal_close_deadline_spec _)
        intro ed hed
        dsimp only at hed
        by_cases hgt : now > ed
        · simp [hgt]
        · simp only [hgt, ↓reduceIte]
          have hle : now.val ≤ ed.val := by
            have h1 : ¬ (ed.val < now.val) := by simpa [gt_iff_lt] using hgt
            omega
          refine WP.spec_mono (plan_execute_settlement_spec _ _ _ _ _ _ _ _ _) (resPost_mono ?_)
          intro plan hsp
          rw [hsp.2.1]
          exact ⟨by simp [isActiveLockedStatus], ho,
            (fun h _ => by cases h), (fun _ => by omega), hsp⟩

theorem plan_settle_xclaim_spec
    (m : CoreXMatch) (pool : CoreXPool) (now : Std.I64)
    (treasury_split_bps : Std.U16) (tournament_finalized : Bool)
    (pool_lamports pool_rent_floor xmatch_lamports xmatch_rent_floor : Std.U64) :
    plan_settle_xclaim m pool now treasury_split_bps tournament_finalized
      pool_lamports pool_rent_floor xmatch_lamports xmatch_rent_floor
      ⦃ resPost fun plan =>
        m.status = XMatchStatusCore.Claiming ∧
        outcome_from_u8 m.best_outcome_kind = ok (some plan.outcome) ∧
        ((m.local_equivocated = true ∧ m.counter_equivocated = false) ∨
          m.claim_window_end.val < now.val) ∧
        SettlementPost { m with status := XMatchStatusCore.ClaimSettled } pool plan.outcome
          pool_lamports pool_rent_floor xmatch_lamports xmatch_rent_floor plan ⦄ := by
  unfold plan_settle_xclaim
  cases hst : m.status with
  | None | Funded | Locked | Settled | ClaimSettled | RefundedNoCert | RefundedTimeout =>
    simp [bind_ok]
  | Claiming =>
    simp only [bind_ok, ↓reduceIte]
    have hbo_spec : outcome_from_u8 m.best_outcome_kind
        ⦃ optPost fun o => outcome_from_u8 m.best_outcome_kind = ok (some o) ⦄ := by
      by_cases hle : m.best_outcome_kind.val ≤ 8
      · rcases (outcome_to_from_u8 m.best_outcome_kind).1 hle with ⟨o, ho, _⟩; rw [ho]; simp
      · rw [(outcome_to_from_u8 m.best_outcome_kind).2 (by omega)]; simp
    cases hleq : m.local_equivocated <;> cases hceq : m.counter_equivocated
    · -- false, false
      simp only [Bool.false_eq_true, ↓reduceIte, bind_ok]
      by_cases hle : now <= m.claim_window_end
      · simp [hle]
      · simp only [hle, ↓reduceIte]
        have hgt : m.claim_window_end.val < now.val := by
          have h1 : ¬ (now.val ≤ m.claim_window_end.val) := by simpa using hle
          omega
        step_m_ok_or hbo_spec
        intro o ho
        refine WP.spec_mono (plan_execute_settlement_spec _ _ _ _ _ _ _ _ _) (resPost_mono ?_)
        intro plan hsp
        rw [hsp.2.1]
        exact ⟨trivial, ho, Or.inr hgt, hsp⟩
    · -- false, true
      simp only [Bool.false_eq_true, ↓reduceIte, bind_ok]
      by_cases hle : now <= m.claim_window_end
      · simp [hle]
      · simp only [hle, ↓reduceIte]
        have hgt : m.claim_window_end.val < now.val := by
          have h1 : ¬ (now.val ≤ m.claim_window_end.val) := by simpa using hle
          omega
        step_m_ok_or hbo_spec
        intro o ho
        refine WP.spec_mono (plan_execute_settlement_spec _ _ _ _ _ _ _ _ _) (resPost_mono ?_)
        intro plan hsp
        rw [hsp.2.1]
        exact ⟨trivial, ho, Or.inr hgt, hsp⟩
    · -- true, false (immediate local slash!)
      simp only [↓reduceIte, bind_ok]
      step_m_ok_or hbo_spec
      intro o ho
      refine WP.spec_mono (plan_execute_settlement_spec _ _ _ _ _ _ _ _ _) (resPost_mono ?_)
      intro plan hsp
      rw [hsp.2.1]
      exact ⟨trivial, ho, Or.inl ⟨trivial, trivial⟩, hsp⟩
    · -- true, true
      simp only [↓reduceIte, bind_ok]
      by_cases hle : now <= m.claim_window_end
      · simp [hle]
      · simp only [hle, ↓reduceIte]
        have hgt : m.claim_window_end.val < now.val := by
          have h1 : ¬ (now.val ≤ m.claim_window_end.val) := by simpa using hle
          omega
        step_m_ok_or hbo_spec
        intro o ho
        refine WP.spec_mono (plan_execute_settlement_spec _ _ _ _ _ _ _ _ _) (resPost_mono ?_)
        intro plan hsp
        rw [hsp.2.1]
        exact ⟨trivial, ho, Or.inr hgt, hsp⟩

/-- Un-equivocated `plan_settle_xclaim` is strictly BLOCKED (`Err DeadlineNotReached`)
    at every timestamp `now ≤ m.claim_window_end`. -/
theorem plan_settle_xclaim_blocked_before_window
    (m : CoreXMatch) (pool : CoreXPool) (now : Std.I64)
    (treasury_split_bps : Std.U16) (tournament_finalized : Bool)
    (pool_lamports pool_rent_floor xmatch_lamports xmatch_rent_floor : Std.U64)
    (hst : m.status = XMatchStatusCore.Claiming)
    (hno_imm : ¬ (m.local_equivocated = true ∧ m.counter_equivocated = false))
    (hnow : now.val ≤ m.claim_window_end.val) :
    plan_settle_xclaim m pool now treasury_split_bps tournament_finalized
      pool_lamports pool_rent_floor xmatch_lamports xmatch_rent_floor =
    ok (core.result.Result.Err XChainCoreError.DeadlineNotReached) := by
  unfold plan_settle_xclaim
  rw [hst]
  have hle : now <= m.claim_window_end := by simpa using hnow
  cases hleq : m.local_equivocated <;> cases hceq : m.counter_equivocated
  · simp [hle]
  · simp [hle]
  · exact False.elim (hno_imm ⟨hleq, hceq⟩)
  · simp [hle]

theorem plan_refund_xmatch_spec
    (m : CoreXMatch) (pool : CoreXPool) (kind : RefundKindCore) (now : Std.I64)
    (pool_lamports pool_rent_floor xmatch_lamports xmatch_rent_floor : Std.U64) :
    plan_refund_xmatch m pool kind now pool_lamports pool_rent_floor
      xmatch_lamports xmatch_rent_floor
      ⦃ resPost fun plan =>
        plan.to_player = m.stake_lamports ∧
        xmatch_rent_floor.val ≤ xmatch_lamports.val - m.stake_lamports.val ∧
        (kind = RefundKindCore.NoCert →
          m.status = XMatchStatusCore.Funded ∧
          m.fund_deadline.val + 2 * (pool.skew_margin_secs.val : ℤ) < now.val ∧
          plan.xmatch = { m with status := XMatchStatusCore.RefundedNoCert } ∧
          plan.pool = pool ∧
          plan.tranche_released = 0#u64) ∧
        (kind = RefundKindCore.Timeout →
          m.status = XMatchStatusCore.Locked ∧
          max (m.match_deadline.val + 8 * (pool.max_claim_window_secs.val : ℤ) +
                2 * (pool.skew_margin_secs.val : ℤ))
              (m.claim_window_end.val + 2 * (pool.skew_margin_secs.val : ℤ)) < now.val ∧
          plan.xmatch = { m with status := XMatchStatusCore.RefundedTimeout } ∧
          plan.tranche_released = m.tranche_lamports ∧
          m.tranche_lamports.val ≤ pool.locked_lamports.val ∧
          plan.pool.locked_lamports.val = pool.locked_lamports.val - m.tranche_lamports.val ∧
          plan.pool.free_lamports.val = pool.free_lamports.val + m.tranche_lamports.val ∧
          plan.pool.free_lamports.val + plan.pool.locked_lamports.val =
            pool.free_lamports.val + pool.locked_lamports.val ∧
          plan.pool.max_tranche_lamports = pool.max_tranche_lamports ∧
          plan.pool.max_claim_window_secs = pool.max_claim_window_secs ∧
          plan.pool.skew_margin_secs = pool.skew_margin_secs) ⦄ := by
  unfold plan_refund_xmatch
  cases kind with
  | NoCert =>
    cases hst : m.status with
    | None | Locked | Claiming | Settled | ClaimSettled | RefundedNoCert | RefundedTimeout =>
      simp [bind_ok]
    | Funded =>
      simp only [bind_ok, ↓reduceIte, lift]
      step_ok_or (i128_checked_mul_opt 2#i128 (UScalar.hcast .I128 pool.skew_margin_secs))
      intro v2s hv2s
      have h2 : (2#i128 : Std.I128).val = 2 := by decide
      rw [h2, u32_hcast_i128_val] at hv2s
      step_ok_or (i128_checked_add_opt (IScalar.cast .I128 m.fund_deadline) v2s)
      intro vopen hvopen
      rw [i64_cast_i128_val] at hvopen
      by_cases hle : IScalar.cast .I128 now <= vopen
      · simp [hle]
      · simp only [hle, ↓reduceIte]
        have hgt : m.fund_deadline.val + 2 * (pool.skew_margin_secs.val : ℤ) < now.val := by
          have h1 : ¬ ((IScalar.cast .I128 now).val ≤ vopen.val) := by simpa using hle
          rw [i64_cast_i128_val] at h1; omega
        by_cases hmr : core.num.U64.saturating_sub xmatch_lamports m.stake_lamports < xmatch_rent_floor
        · simp [hmr]
        · simp only [hmr, ↓reduceIte]; open_res
          have hmr_ok : xmatch_rent_floor.val ≤ xmatch_lamports.val - m.stake_lamports.val := by
            have h1 : ¬ ((core.num.U64.saturating_sub xmatch_lamports m.stake_lamports).val < xmatch_rent_floor.val) := by
              simpa using hmr
            rw [u64_saturating_sub_val] at h1; omega
          exact ⟨rfl, hmr_ok, fun _ => ⟨trivial, hgt, rfl, rfl, rfl⟩,
            fun h => RefundKindCore.noConfusion h⟩
  | Timeout =>
    cases hst : m.status with
    | None | Funded | Claiming | Settled | ClaimSettled | RefundedNoCert | RefundedTimeout =>
      simp [bind_ok]
    | Locked =>
      simp only [bind_ok, ↓reduceIte]
      obtain ⟨ropen, hropen_eq, hropen_val⟩ := compute_refund_timeout_opens_at_spec
        m.match_deadline pool.max_claim_window_secs pool.skew_margin_secs m.claim_window_end
      rw [hropen_eq]
      simp only [core.result.Result.Insts.CoreOpsTry.branch, bind_ok, lift]
      by_cases hle : IScalar.cast .I128 now <= ropen
      · simp [hle]
      · simp only [hle, ↓reduceIte]
        have hgt : ropen.val < now.val := by
          have h1 : ¬ ((IScalar.cast .I128 now).val ≤ ropen.val) := by simpa using hle
          rw [i64_cast_i128_val] at h1; omega
        by_cases hpr : pool_lamports < pool_rent_floor
        · simp [hpr]
        · simp only [hpr, ↓reduceIte]
          by_cases hmr : core.num.U64.saturating_sub xmatch_lamports m.stake_lamports < xmatch_rent_floor
          · simp [hmr]
          · simp only [hmr, ↓reduceIte]
            have hmr_ok : xmatch_rent_floor.val ≤ xmatch_lamports.val - m.stake_lamports.val := by
              have h1 : ¬ ((core.num.U64.saturating_sub xmatch_lamports m.stake_lamports).val < xmatch_rent_floor.val) := by
                simpa using hmr
              rw [u64_saturating_sub_val] at h1; omega
            step_ok_or (u64_checked_sub_opt pool.locked_lamports m.tranche_lamports)
            intro nl ⟨hnl_le, hnl⟩
            step_ok_or (u64_checked_add_opt pool.free_lamports m.tranche_lamports)
            intro nf hnf
            open_res
            exact ⟨rfl, hmr_ok, fun h => RefundKindCore.noConfusion h,
              fun _ => ⟨trivial, by omega, rfl, rfl, hnl_le, hnl, hnf, by omega, rfl, rfl, rfl⟩⟩

/-! ============================================================================
    SECTION 7: TIER 2 — MULTI-STEP INDUCTIVE SOLVENCY, DISPUTE-GAME SOUNDNESS,
    CONCURRENT MULTI-MATCH POOL SOLVENCY & TWO-LEG CLOCK-SKEW SYNCHRONIZATION
    ============================================================================ -/

/-! ### 7A. Single-Match Full-Lifecycle Inductive Transition System (`XchainStep`) -/

def matchActiveTranche (m : CoreXMatch) : ℕ :=
  if isActiveLockedStatus m.status then m.tranche_lamports.val else 0

def matchActiveStake (m : CoreXMatch) : ℕ :=
  match m.status with
  | .Funded | .Locked | .Claiming => m.stake_lamports.val
  | _ => 0

/-- Strict progress metric on `Claiming → Claiming` dispute transitions (`≤ 6`). -/
def disputeRank (m : CoreXMatch) : ℕ :=
  (if m.best_step_count.val ≤ 4 then m.best_step_count.val else 4) +
  (if m.local_equivocated then 1 else 0) +
  (if m.counter_equivocated then 1 else 0)

theorem disputeRank_le_6 (m : CoreXMatch) : disputeRank m ≤ 6 := by
  unfold disputeRank
  split_ifs <;> omega

theorem outcome_code_le_8 (code : Std.U8) (o : XOutcomeCore)
    (h : outcome_from_u8 code = ok (some o)) : code.val ≤ 8 := by
  by_contra hgt
  have hnone := (outcome_to_from_u8 code).2 (by omega)
  rw [h] at hnone
  cases ok_inj hnone

/-- Protocol state with exact ghost ledger for conservation & double-settlement proofs. -/
structure XchainState where
  pool : CoreXPool
  xmatch : Option CoreXMatch
  daily_window : Option DailyTrancheWindow
  operator_used_daily : Bool
  total_deposited : ℕ
  total_withdrawn : ℕ
  stake_deposited : ℕ
  locked_tranche_peak : ℕ
  total_player_out : ℕ
  total_treasury_out : ℕ
  total_prize_out : ℕ
  settlement_count : ℕ

/-- Initial state produced by `plan_initialize_xpool`. -/
inductive XchainInit : XchainState → Prop where
  | mk (max_tranche : Std.U64) (max_cw skew : Std.U32) (pool : CoreXPool)
      (dw : Option DailyTrancheWindow)
      (hinit : plan_initialize_xpool max_tranche max_cw skew = ok (core.result.Result.Ok pool))
      (hdw : ∀ w, dw = some w → w.locked_in_window.val ≤ w.daily_tranche_cap.val) :
      XchainInit {
        pool := pool
        xmatch := none
        daily_window := dw
        operator_used_daily := false
        total_deposited := 0
        total_withdrawn := 0
        stake_deposited := 0
        locked_tranche_peak := 0
        total_player_out := 0
        total_treasury_out := 0
        total_prize_out := 0
        settlement_count := 0
      }

/-- Single-step transition system exercising ALL 12 extracted `xchain_core` state transitions:
    `deposit`, `withdraw`, `create_xmatch`, `daily_rollover`, `lock_tranche`, `open_xclaim`,
    `supersede_xclaim`, `counter_equivocation`, `local_equivocation`, `settle_xmatch`,
    `settle_xclaim`, and `refund_xmatch`. -/
inductive XchainStep : XchainState → XchainState → Prop where
  | deposit (s : XchainState) (amount : Std.U64) (p' : CoreXPool)
      (h : plan_pool_deposit s.pool amount = ok (core.result.Result.Ok p')) :
      XchainStep s { s with
        pool := p'
        total_deposited := s.total_deposited + amount.val }
  | withdraw (s : XchainState) (amount pool_lamports pool_rent_floor : Std.U64) (p' : CoreXPool)
      (h : plan_pool_withdraw s.pool amount pool_lamports pool_rent_floor =
            ok (core.result.Result.Ok p')) :
      XchainStep s { s with
        pool := p'
        total_withdrawn := s.total_withdrawn + amount.val }
  | create_xmatch (s : XchainState) (player_is_p1 : Bool) (stake : Std.U64)
      (fund_dl match_dl now : Std.I64) (m' : CoreXMatch)
      (hnone : s.xmatch = none)
      (h : plan_create_xmatch player_is_p1 stake fund_dl match_dl now =
            ok (core.result.Result.Ok m')) :
      XchainStep s { s with
        xmatch := some m'
        stake_deposited := s.stake_deposited + stake.val }
  | daily_rollover (s : XchainState) (w w' : DailyTrancheWindow)
      (tranche : Std.U64) (now : Std.I64)
      (hw : s.daily_window = some w)
      (h : plan_daily_tranche_rollover w tranche now = ok (core.result.Result.Ok w')) :
      XchainStep s { s with daily_window := some w' }
  | lock_tranche (s : XchainState) (m : CoreXMatch)
      (tranche : Std.U64) (cw : Std.U32) (qts : Std.U64) (qage : Std.U32)
      (now : Std.I64) (is_op : Bool) (plan : LockTranchePlan)
      (hm : s.xmatch = some m)
      (h : plan_lock_tranche m s.pool s.daily_window tranche cw qts qage now is_op =
            ok (core.result.Result.Ok plan)) :
      XchainStep s { s with
        pool := plan.pool
        xmatch := some plan.xmatch
        daily_window := plan.daily_window
        -- ISA-CHAIN-2: only operator locks INSIDE the exclusive mirror window (`F - W, F]`) can bypass daily cap!
        operator_used_daily := s.operator_used_daily ||
          (is_op && decide (m.fund_deadline.val < now.val + (cw.val : ℤ)))
        locked_tranche_peak := s.locked_tranche_peak + plan.xmatch.tranche_lamports.val }
  | open_xclaim (s : XchainState) (m m' : CoreXMatch) (cp : CoreCheckpoint) (now : Std.I64)
      (hm : s.xmatch = some m)
      (h : plan_open_xclaim m s.pool cp now = ok (core.result.Result.Ok m')) :
      XchainStep s { s with xmatch := some m' }
  | supersede_xclaim (s : XchainState) (m m' : CoreXMatch) (cp : CoreCheckpoint) (now : Std.I64)
      (hm : s.xmatch = some m)
      (h : plan_supersede_xclaim m cp now = ok (core.result.Result.Ok m')) :
      XchainStep s { s with xmatch := some m' }
  | counter_equivocation (s : XchainState) (m m' : CoreXMatch)
      (sa sb : Std.U8) (dd : Bool) (now : Std.I64)
      (hm : s.xmatch = some m)
      (h : plan_counter_equivocation m sa sb dd now = ok (core.result.Result.Ok m')) :
      XchainStep s { s with xmatch := some m' }
  | local_equivocation (s : XchainState) (m m' : CoreXMatch)
      (sa sb : Std.U8) (dd : Bool)
      (hm : s.xmatch = some m)
      (h : plan_local_equivocation m sa sb dd = ok (core.result.Result.Ok m')) :
      XchainStep s { s with xmatch := some m' }
  | settle_xmatch (s : XchainState) (m : CoreXMatch)
      (okind sc : Std.U8) (now : Std.I64) (tbps : Std.U16) (tfin : Bool)
      (pl pr xl xr : Std.U64) (plan : SettleXMatchPlan)
      (hm : s.xmatch = some m)
      (h : plan_settle_xmatch m s.pool okind sc now tbps tfin pl pr xl xr =
            ok (core.result.Result.Ok plan)) :
      XchainStep s { s with
        pool := plan.pool
        xmatch := some plan.xmatch
        total_player_out := s.total_player_out + plan.split.to_player.val
        total_treasury_out := s.total_treasury_out + plan.effective_to_treasury.val
        total_prize_out := s.total_prize_out + plan.effective_to_prize.val
        settlement_count := s.settlement_count + 1 }
  | settle_xclaim (s : XchainState) (m : CoreXMatch)
      (now : Std.I64) (tbps : Std.U16) (tfin : Bool)
      (pl pr xl xr : Std.U64) (plan : SettleXMatchPlan)
      (hm : s.xmatch = some m)
      (h : plan_settle_xclaim m s.pool now tbps tfin pl pr xl xr =
            ok (core.result.Result.Ok plan)) :
      XchainStep s { s with
        pool := plan.pool
        xmatch := some plan.xmatch
        total_player_out := s.total_player_out + plan.split.to_player.val
        total_treasury_out := s.total_treasury_out + plan.effective_to_treasury.val
        total_prize_out := s.total_prize_out + plan.effective_to_prize.val
        settlement_count := s.settlement_count + 1 }
  | refund_xmatch (s : XchainState) (m : CoreXMatch)
      (kind : RefundKindCore) (now : Std.I64)
      (pl pr xl xr : Std.U64) (plan : RefundXMatchPlan)
      (hm : s.xmatch = some m)
      (h : plan_refund_xmatch m s.pool kind now pl pr xl xr =
            ok (core.result.Result.Ok plan)) :
      XchainStep s { s with
        pool := plan.pool
        xmatch := some plan.xmatch
        total_player_out := s.total_player_out + plan.to_player.val
        settlement_count := s.settlement_count + 1 }

/-- Multi-step reachability from `XchainInit` under `XchainStep`. -/
inductive XchainReachable : XchainState → Prop where
  | init {s} : XchainInit s → XchainReachable s
  | step {s s'} : XchainReachable s → XchainStep s s' → XchainReachable s'

/-- Full inductive invariant for the single-match cross-chain pool & dispute game. -/
structure XchainInv (s : XchainState) : Prop where
  pool_max_tranche_pos : 0 < s.pool.max_tranche_lamports.val
  pool_skew_pos : 0 < s.pool.skew_margin_secs.val
  pool_window_gt_2skew : 2 * s.pool.skew_margin_secs.val < s.pool.max_claim_window_secs.val
  locked_exact : s.pool.locked_lamports.val = (s.xmatch.map matchActiveTranche).getD 0
  lamport_conservation :
    s.pool.free_lamports.val + s.pool.locked_lamports.val +
      (s.xmatch.map matchActiveStake).getD 0 + s.total_withdrawn +
      s.total_player_out + s.total_treasury_out + s.total_prize_out =
    s.total_deposited + s.stake_deposited
  none_accounting : s.xmatch = none →
    s.stake_deposited = 0 ∧ s.locked_tranche_peak = 0 ∧
    s.total_player_out = 0 ∧ s.total_treasury_out = 0 ∧ s.total_prize_out = 0 ∧
    s.settlement_count = 0
  some_base : ∀ m, s.xmatch = some m →
    m.status ≠ XMatchStatusCore.None ∧
    s.stake_deposited = m.stake_lamports.val ∧
    0 < m.stake_lamports.val
  funded_inv : ∀ m, s.xmatch = some m → m.status = XMatchStatusCore.Funded →
    m.tranche_lamports.val = 0 ∧
    m.local_equivocated = false ∧ m.counter_equivocated = false ∧
    bitLateMirror m.flags = false ∧
    s.locked_tranche_peak = 0 ∧ s.settlement_count = 0 ∧
    s.total_player_out = 0 ∧ s.total_treasury_out = 0 ∧ s.total_prize_out = 0
  locked_inv : ∀ m, s.xmatch = some m → m.status = XMatchStatusCore.Locked →
    s.locked_tranche_peak = m.tranche_lamports.val ∧
    m.tranche_lamports.val ≤ s.pool.max_tranche_lamports.val ∧
    2 * s.pool.skew_margin_secs.val < m.claim_window_secs.val ∧
    m.claim_window_secs.val ≤ s.pool.max_claim_window_secs.val ∧
    m.claim_window_end.val = m.match_deadline.val + 8 * (m.claim_window_secs.val : ℤ) ∧
    m.local_equivocated = false ∧ m.counter_equivocated = false ∧
    bitLateMirror m.flags = false ∧
    s.settlement_count = 0 ∧
    s.total_player_out = 0 ∧ s.total_treasury_out = 0 ∧ s.total_prize_out = 0
  claiming_inv : ∀ m, s.xmatch = some m → m.status = XMatchStatusCore.Claiming →
    s.locked_tranche_peak = m.tranche_lamports.val ∧
    m.tranche_lamports.val ≤ s.pool.max_tranche_lamports.val ∧
    2 * s.pool.skew_margin_secs.val < m.claim_window_secs.val ∧
    m.claim_window_secs.val ≤ s.pool.max_claim_window_secs.val ∧
    m.claim_window_end.val = m.match_deadline.val + 8 * (m.claim_window_secs.val : ℤ) ∧
    s.settlement_count = 0 ∧
    s.total_player_out = 0 ∧ s.total_treasury_out = 0 ∧ s.total_prize_out = 0 ∧
    (∃ o, outcome_from_u8 m.best_outcome_kind = ok (some o) ∧
      (bitLateMirror m.flags = true → isWinAllBool o (bitIsP1 m.flags) = false)) ∧
    ((m.local_equivocated = true ∨ m.counter_equivocated = true) →
      m.best_step_count = EQUIVOCATION_FINAL_STEP ∧
      m.best_outcome_kind = outcomeCode
        (equivOutcome (bitIsP1 m.flags) m.local_equivocated m.counter_equivocated) ∧
      (m.counter_equivocated = true → bitLateMirror m.flags = false)) ∧
    (m.local_equivocated = false → m.counter_equivocated = false →
      m.best_step_count.val ≤ 4)
  terminal_inv : ∀ m, s.xmatch = some m → isTerminalStatus m.status = true →
    s.settlement_count = 1 ∧
    s.locked_tranche_peak = m.tranche_lamports.val ∧
    s.total_player_out + s.total_treasury_out + s.total_prize_out ≤
      s.stake_deposited + s.locked_tranche_peak
  daily_cap_inv : s.operator_used_daily = false →
    ∀ w, s.daily_window = some w → w.locked_in_window.val ≤ w.daily_tranche_cap.val

theorem xchainInit_inv {s : XchainState} (hinit : XchainInit s) : XchainInv s := by
  cases hinit with
  | mk max_tranche max_cw skew pool dw hp hdw =>
    obtain ⟨hfree, hlock, _, _, _, hmt, hsk, h2s⟩ :=
      ok_val_of_res_spec (plan_initialize_xpool_spec max_tranche max_cw skew) hp
    refine ⟨hmt, hsk, h2s, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
    · simp [hlock]
    · simp [hfree, hlock]
    · intro _; exact ⟨rfl, rfl, rfl, rfl, rfl, rfl⟩
    · intro _ h; cases h
    · intro _ h; cases h
    · intro _ h; cases h
    · intro _ h; cases h
    · intro _ h; cases h
    · intro _ w hw; exact hdw w hw

theorem xchainStep_inv {s s' : XchainState} (hinv : XchainInv s) (hstep : XchainStep s s') :
    XchainInv s' := by
  cases hstep with
  | deposit amount p' hp =>
    obtain ⟨_, hfree, hlock, hmt, hmcw, hsk⟩ :=
      ok_val_of_res_spec (plan_pool_deposit_spec s.pool amount) hp
    refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
    · rw [hmt]; exact hinv.pool_max_tranche_pos
    · rw [hsk]; exact hinv.pool_skew_pos
    · rw [hsk, hmcw]; exact hinv.pool_window_gt_2skew
    · rw [hlock]; exact hinv.locked_exact
    · dsimp only; rw [hfree, hlock]; have := hinv.lamport_conservation; omega
    · exact hinv.none_accounting
    · exact hinv.some_base
    · exact hinv.funded_inv
    · intro m hm hst; rw [hmt, hsk, hmcw]; exact hinv.locked_inv m hm hst
    · intro m hm hst; rw [hmt, hsk, hmcw]; exact hinv.claiming_inv m hm hst
    · exact hinv.terminal_inv
    · exact hinv.daily_cap_inv
  | withdraw amount pl pr p' hp =>
    obtain ⟨hle, _, hfree, hlock, hmt, hmcw, hsk⟩ :=
      ok_val_of_res_spec (plan_pool_withdraw_spec s.pool amount pl pr) hp
    refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
    · rw [hmt]; exact hinv.pool_max_tranche_pos
    · rw [hsk]; exact hinv.pool_skew_pos
    · rw [hsk, hmcw]; exact hinv.pool_window_gt_2skew
    · rw [hlock]; exact hinv.locked_exact
    · dsimp only; rw [hfree, hlock]; have := hinv.lamport_conservation; omega
    · exact hinv.none_accounting
    · exact hinv.some_base
    · exact hinv.funded_inv
    · intro m hm hst; rw [hmt, hsk, hmcw]; exact hinv.locked_inv m hm hst
    · intro m hm hst; rw [hmt, hsk, hmcw]; exact hinv.claiming_inv m hm hst
    · exact hinv.terminal_inv
    · exact hinv.daily_cap_inv
  | create_xmatch p1 stake fd md now m' hnone hm' =>
    obtain ⟨hs_pos, hstake, htr, _, _, _, _, _, _, _, _, hlm, _, hle, hce, hst⟩ :=
      ok_val_of_res_spec (plan_create_xmatch_spec p1 stake fd md now) hm'
    obtain ⟨hsd, hlp, hpo, hto, hpro, hsc⟩ := hinv.none_accounting hnone
    have hlock0 : s.pool.locked_lamports.val = 0 := by
      have h := hinv.locked_exact; rw [hnone] at h; simpa using h
    have hcons := hinv.lamport_conservation; rw [hnone] at hcons; simp only [Option.map_none, Option.getD_none] at hcons
    refine ⟨hinv.pool_max_tranche_pos, hinv.pool_skew_pos, hinv.pool_window_gt_2skew,
      ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, hinv.daily_cap_inv⟩
    · dsimp only; simp [matchActiveTranche, isActiveLockedStatus, hst, hlock0]
    · dsimp only; simp [matchActiveStake, hst, hstake]; omega
    · intro h; cases h
    · intro m hm; injection hm with heq; subst heq
      exact ⟨(by rw [hst]; intro h; cases h), by dsimp only; rw [hstake]; omega, hs_pos⟩
    · intro m hm _; injection hm with heq; subst heq
      exact ⟨by simp [htr], hle, hce, hlm, hlp, hsc, hpo, hto, hpro⟩
    · intro m hm hl; injection hm with heq; subst heq; rw [hst] at hl; cases hl
    · intro m hm hc; injection hm with heq; subst heq; rw [hst] at hc; cases hc
    · intro m hm ht; injection hm with heq; subst heq; rw [hst] at ht; simp [isTerminalStatus] at ht
  | daily_rollover w w' tr now hw hroll =>
    obtain ⟨_, _, _, hle, _, _⟩ :=
      ok_val_of_res_spec (plan_daily_tranche_rollover_spec w tr now) hroll
    refine ⟨hinv.pool_max_tranche_pos, hinv.pool_skew_pos, hinv.pool_window_gt_2skew,
      hinv.locked_exact, hinv.lamport_conservation, hinv.none_accounting, hinv.some_base,
      hinv.funded_inv, hinv.locked_inv, hinv.claiming_inv, hinv.terminal_inv, ?_⟩
    intro _ w0 hw0
    injection hw0 with heq; subst heq
    exact hle
  | lock_tranche m tr cw qts qage now is_op plan hm hlock =>
    have hlp_spec := ok_val_of_res_spec
      (plan_lock_tranche_spec m s.pool s.daily_window tr cw qts qage now is_op) hlock
    rcases hlp_spec with ⟨hst_m, _, _, _, _, _, hcw_gt, hcw_le, hst', _, hcws', hcwe',
      hstake', _, hmd', _, _, hle', hce', _, _, hlm', _, htr_le_max, _, hpool_lock,
      hpool_cons, hmt, hmcw, hsk, hnonop, hdw_none, hdw_some, _⟩
    obtain ⟨_, hsd, hs_pos⟩ := hinv.some_base m hm
    obtain ⟨_, hle_m, hce_m, hlm_m, hpeak0, hsc0, hpo0, hto0, hpro0⟩ := hinv.funded_inv m hm hst_m
    have hlock0 : s.pool.locked_lamports.val = 0 := by
      have h := hinv.locked_exact; rw [hm] at h; simpa [matchActiveTranche, isActiveLockedStatus, hst_m] using h
    have hcons := hinv.lamport_conservation; rw [hm] at hcons
    simp only [Option.map_some, Option.getD_some] at hcons
    refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
    · rw [hmt]; exact hinv.pool_max_tranche_pos
    · rw [hsk]; exact hinv.pool_skew_pos
    · rw [hsk, hmcw]; exact hinv.pool_window_gt_2skew
    · dsimp only; simp [matchActiveTranche, isActiveLockedStatus, hst', hpool_lock, hlock0]
    · dsimp only
      have has1 : matchActiveStake m = m.stake_lamports.val := by simp [matchActiveStake, hst_m]
      have has2 : matchActiveStake plan.xmatch = m.stake_lamports.val := by
        simp [matchActiveStake, hst', hstake']
      simp only [Option.map_some, Option.getD_some, has2]
      rw [has1] at hcons
      omega
    · intro h; cases h
    · intro m0 hm0; injection hm0 with heq; subst heq
      exact ⟨(by rw [hst']; intro h; cases h), by rw [hstake']; exact hsd, by rw [hstake']; exact hs_pos⟩
    · intro m0 hm0 hf; injection hm0 with heq; subst heq; rw [hst'] at hf; cases hf
    · intro m0 hm0 _; injection hm0 with heq; subst heq
      refine ⟨by dsimp only; omega, by rw [hmt]; exact htr_le_max,
        by rw [hsk, hcws']; exact hcw_gt, by rw [hmcw, hcws']; exact hcw_le,
        by rw [hmd', hcws']; exact hcwe',
        by rw [hle', hle_m], by rw [hce', hce_m], by rw [hlm', hlm_m],
        hsc0, hpo0, hto0, hpro0⟩
    · intro m0 hm0 hc; injection hm0 with heq; subst heq; rw [hst'] at hc; cases hc
    · intro m0 hm0 ht; injection hm0 with heq; subst heq; rw [hst'] at ht; simp [isTerminalStatus] at ht
    · intro hop w0 hw0
      have hnot_excl : now.val + (cw.val : ℤ) ≤ m.fund_deadline.val := by
        cases h1 : is_op with
        | false => exact (hnonop h1).1
        | true =>
          dsimp only at hop
          rw [h1, Bool.true_and] at hop
          have hdf : decide (m.fund_deadline.val < now.val + (cw.val : ℤ)) = false := by
            cases hd : decide (m.fund_deadline.val < now.val + (cw.val : ℤ)) <;>
              simp_all
          have hnotlt : ¬ (m.fund_deadline.val < now.val + (cw.val : ℤ)) :=
            of_decide_eq_false hdf
          omega
      cases hdw_s : s.daily_window with
      | none => rw [hdw_none hdw_s] at hw0; cases hw0
      | some ws =>
        obtain ⟨w', hw'_eq, _, _, hw'_cap⟩ := hdw_some ws hdw_s
        rw [hw'_eq] at hw0; injection hw0 with heq; subst heq
        exact hw'_cap hnot_excl
  | open_xclaim m m' cp now hm hopen =>
    obtain ⟨hst_m, _, hstep_le, _, hst', hbs', hbo', hcode', hp1', _, _, _, hlate_new,
      hstake', htr', _, hmd', _, hcwe', hcws', hle', hce'⟩ :=
      ok_val_of_res_spec (plan_open_xclaim_spec m s.pool cp now) hopen
    obtain ⟨_, hsd, hs_pos⟩ := hinv.some_base m hm
    obtain ⟨hpeak, htr_le, hcw_gt, hcw_le, hcwe_m, hle_m, hce_m, hlm_m, hsc0, hpo0, hto0, hpro0⟩ :=
      hinv.locked_inv m hm hst_m
    have hlock_m := hinv.locked_exact; rw [hm] at hlock_m
    have hcons := hinv.lamport_conservation; rw [hm] at hcons
    refine ⟨hinv.pool_max_tranche_pos, hinv.pool_skew_pos, hinv.pool_window_gt_2skew,
      ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, hinv.daily_cap_inv⟩
    · dsimp only; simp [matchActiveTranche, isActiveLockedStatus, hst', htr']
      simpa [matchActiveTranche, isActiveLockedStatus, hst_m] using hlock_m
    · dsimp only; simp only [Option.map_some, Option.getD_some] at hcons ⊢
      have h1 : matchActiveStake m = m.stake_lamports.val := by simp [matchActiveStake, hst_m]
      have h2 : matchActiveStake m' = m.stake_lamports.val := by simp [matchActiveStake, hst', hstake']
      rw [h1] at hcons; rw [h2]; exact hcons
    · intro h; cases h
    · intro m0 hm0; injection hm0 with heq; subst heq
      exact ⟨(by rw [hst']; intro h; cases h), by rw [hstake']; exact hsd, by rw [hstake']; exact hs_pos⟩
    · intro m0 hm0 hf; injection hm0 with heq; subst heq; rw [hst'] at hf; cases hf
    · intro m0 hm0 hl; injection hm0 with heq; subst heq; rw [hst'] at hl; cases hl
    · intro m0 hm0 _; injection hm0 with heq; subst heq
      refine ⟨by rw [htr']; exact hpeak, by rw [htr']; exact htr_le,
        by rw [hcws']; exact hcw_gt, by rw [hcws']; exact hcw_le,
        by rw [hcwe', hmd', hcws']; exact hcwe_m, hsc0, hpo0, hto0, hpro0,
        ?_, ?_, ?_⟩
      · refine ⟨deriveClaimPure cp.step_count cp.p1_guess cp.p2_guess cp.first_committer cp.matchup_type,
          hcode', fun hlm' => (hlate_new hlm_m hlm').2.1⟩
      · intro heq; rcases heq with hl | hc
        · rw [hle', hle_m] at hl; cases hl
        · rw [hce', hce_m] at hc; cases hc
      · intro _ _; rw [hbs']; exact hstep_le
    · intro m0 hm0 ht; injection hm0 with heq; subst heq; rw [hst'] at ht; simp [isTerminalStatus] at ht
  | supersede_xclaim m m' cp now hm hsup =>
    obtain ⟨hst_m, hleq_m, hne_eq, _, hstep_le, _, hst', hbs',
      ⟨o', _, hcode', hcap_nw, _, _⟩, _, _, _,
      hstake', htr', _, hmd', _, hcwe', hcws', hle', hce'⟩ :=
      ok_val_of_res_spec (plan_supersede_xclaim_spec m cp now) hsup
    obtain ⟨_, hsd, hs_pos⟩ := hinv.some_base m hm
    obtain ⟨hpeak, htr_le, hcw_gt, hcw_le, hcwe_m, hsc0, hpo0, hto0, hpro0, _, heq_dom, _⟩ :=
      hinv.claiming_inv m hm hst_m
    have hce_m : m.counter_equivocated = false := by
      cases hc : m.counter_equivocated with
      | false => rfl
      | true => exact False.elim (hne_eq (heq_dom (Or.inr hc)).1)
    have hlock_m := hinv.locked_exact; rw [hm] at hlock_m
    have hcons := hinv.lamport_conservation; rw [hm] at hcons
    refine ⟨hinv.pool_max_tranche_pos, hinv.pool_skew_pos, hinv.pool_window_gt_2skew,
      ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, hinv.daily_cap_inv⟩
    · dsimp only; simp [matchActiveTranche, isActiveLockedStatus, hst', htr']
      simpa [matchActiveTranche, isActiveLockedStatus, hst_m] using hlock_m
    · dsimp only; simp only [Option.map_some, Option.getD_some] at hcons ⊢
      have h1 : matchActiveStake m = m.stake_lamports.val := by simp [matchActiveStake, hst_m]
      have h2 : matchActiveStake m' = m.stake_lamports.val := by simp [matchActiveStake, hst', hstake']
      rw [h1] at hcons; rw [h2]; exact hcons
    · intro h; cases h
    · intro m0 hm0; injection hm0 with heq; subst heq
      exact ⟨(by rw [hst']; intro h; cases h), by rw [hstake']; exact hsd, by rw [hstake']; exact hs_pos⟩
    · intro m0 hm0 hf; injection hm0 with heq; subst heq; rw [hst'] at hf; cases hf
    · intro m0 hm0 hl; injection hm0 with heq; subst heq; rw [hst'] at hl; cases hl
    · intro m0 hm0 _; injection hm0 with heq; subst heq
      refine ⟨by rw [htr']; exact hpeak, by rw [htr']; exact htr_le,
        by rw [hcws']; exact hcw_gt, by rw [hcws']; exact hcw_le,
        by rw [hcwe', hmd', hcws']; exact hcwe_m, hsc0, hpo0, hto0, hpro0,
        ⟨o', hcode', hcap_nw⟩, ?_, ?_⟩
      · intro heq; rcases heq with hl | hc
        · rw [hle', hleq_m] at hl; cases hl
        · rw [hce', hce_m] at hc; cases hc
      · intro _ _; rw [hbs']; exact hstep_le
    · intro m0 hm0 ht; injection hm0 with heq; subst heq; rw [hst'] at ht; simp [isTerminalStatus] at ht
  | counter_equivocation m m' sa sb dd now hm hce =>
    obtain ⟨hact, _, _, _, _, _, hst', hce', hle', hbs', hbo', hcode', _, hlm_f', hp1', _, _, _,
      hstake', htr', _, hmd', _, hcwe', hcws'⟩ :=
      ok_val_of_res_spec (plan_counter_equivocation_spec m sa sb dd now) hce
    obtain ⟨_, hsd, hs_pos⟩ := hinv.some_base m hm
    have hlc : s.locked_tranche_peak = m.tranche_lamports.val ∧
        m.tranche_lamports.val ≤ s.pool.max_tranche_lamports.val ∧
        2 * s.pool.skew_margin_secs.val < m.claim_window_secs.val ∧
        m.claim_window_secs.val ≤ s.pool.max_claim_window_secs.val ∧
        m.claim_window_end.val = m.match_deadline.val + 8 * (m.claim_window_secs.val : ℤ) ∧
        s.settlement_count = 0 ∧ s.total_player_out = 0 ∧
        s.total_treasury_out = 0 ∧ s.total_prize_out = 0 ∧
        matchActiveStake m = m.stake_lamports.val := by
      cases hst_m : m.status with
      | Locked =>
        obtain ⟨a, b, c, d, e, _, _, _, f, g, h, i⟩ := hinv.locked_inv m hm hst_m
        exact ⟨a, b, c, d, e, f, g, h, i, by simp [matchActiveStake, hst_m]⟩
      | Claiming =>
        obtain ⟨a, b, c, d, e, f, g, h, i, _, _, _⟩ := hinv.claiming_inv m hm hst_m
        exact ⟨a, b, c, d, e, f, g, h, i, by simp [matchActiveStake, hst_m]⟩
      | None | Funded | Settled | ClaimSettled | RefundedNoCert | RefundedTimeout =>
        simp [isActiveLockedStatus, hst_m] at hact
    obtain ⟨hpeak, htr_le, hcw_gt, hcw_le, hcwe_m, hsc0, hpo0, hto0, hpro0, has_m⟩ := hlc
    have hlock_m := hinv.locked_exact; rw [hm] at hlock_m
    have hcons := hinv.lamport_conservation; rw [hm] at hcons
    refine ⟨hinv.pool_max_tranche_pos, hinv.pool_skew_pos, hinv.pool_window_gt_2skew,
      ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, hinv.daily_cap_inv⟩
    · dsimp only; simp [matchActiveTranche, isActiveLockedStatus, hst', htr']
      simpa [matchActiveTranche, hact] using hlock_m
    · dsimp only; simp only [Option.map_some, Option.getD_some] at hcons ⊢
      have h2 : matchActiveStake m' = m.stake_lamports.val := by simp [matchActiveStake, hst', hstake']
      rw [has_m] at hcons; rw [h2]; exact hcons
    · intro h; cases h
    · intro m0 hm0; injection hm0 with heq; subst heq
      exact ⟨(by rw [hst']; intro h; cases h), by rw [hstake']; exact hsd, by rw [hstake']; exact hs_pos⟩
    · intro m0 hm0 hf; injection hm0 with heq; subst heq; rw [hst'] at hf; cases hf
    · intro m0 hm0 hl; injection hm0 with heq; subst heq; rw [hst'] at hl; cases hl
    · intro m0 hm0 _; injection hm0 with heq; subst heq
      refine ⟨by rw [htr']; exact hpeak, by rw [htr']; exact htr_le,
        by rw [hcws']; exact hcw_gt, by rw [hcws']; exact hcw_le,
        by rw [hcwe', hmd', hcws']; exact hcwe_m, hsc0, hpo0, hto0, hpro0,
        ⟨_, hcode', fun hlm => by rw [hlm_f'] at hlm; cases hlm⟩, ?_, ?_⟩
      · intro _
        refine ⟨hbs', ?_, fun _ => hlm_f'⟩
        rw [hbo', hp1', hle', hce']
      · intro _ hc; rw [hce'] at hc; cases hc
    · intro m0 hm0 ht; injection hm0 with heq; subst heq; rw [hst'] at ht; simp [isTerminalStatus] at ht
  | local_equivocation m m' sa sb dd hm hle =>
    obtain ⟨hact, _, _, _, _, hst', hle', hce', hbs', hbo', hcode', hnw', _, hf',
      hstake', htr', _, hmd', _, hcwe', hcws'⟩ :=
      ok_val_of_res_spec (plan_local_equivocation_spec m sa sb dd) hle
    obtain ⟨_, hsd, hs_pos⟩ := hinv.some_base m hm
    have hlc : s.locked_tranche_peak = m.tranche_lamports.val ∧
        m.tranche_lamports.val ≤ s.pool.max_tranche_lamports.val ∧
        2 * s.pool.skew_margin_secs.val < m.claim_window_secs.val ∧
        m.claim_window_secs.val ≤ s.pool.max_claim_window_secs.val ∧
        m.claim_window_end.val = m.match_deadline.val + 8 * (m.claim_window_secs.val : ℤ) ∧
        s.settlement_count = 0 ∧ s.total_player_out = 0 ∧
        s.total_treasury_out = 0 ∧ s.total_prize_out = 0 ∧
        matchActiveStake m = m.stake_lamports.val ∧
        (m.counter_equivocated = true → bitLateMirror m.flags = false) := by
      cases hst_m : m.status with
      | Locked =>
        obtain ⟨a, b, c, d, e, _, hce0, _, f, g, h, i⟩ := hinv.locked_inv m hm hst_m
        exact ⟨a, b, c, d, e, f, g, h, i, by simp [matchActiveStake, hst_m],
          fun hc => by rw [hce0] at hc; cases hc⟩
      | Claiming =>
        obtain ⟨a, b, c, d, e, f, g, h, i, _, heq_dom, _⟩ := hinv.claiming_inv m hm hst_m
        exact ⟨a, b, c, d, e, f, g, h, i, by simp [matchActiveStake, hst_m],
          fun hc => (heq_dom (Or.inr hc)).2.2 hc⟩
      | None | Funded | Settled | ClaimSettled | RefundedNoCert | RefundedTimeout =>
        simp [isActiveLockedStatus, hst_m] at hact
    obtain ⟨hpeak, htr_le, hcw_gt, hcw_le, hcwe_m, hsc0, hpo0, hto0, hpro0, has_m, hce_lm⟩ := hlc
    have hlock_m := hinv.locked_exact; rw [hm] at hlock_m
    have hcons := hinv.lamport_conservation; rw [hm] at hcons
    refine ⟨hinv.pool_max_tranche_pos, hinv.pool_skew_pos, hinv.pool_window_gt_2skew,
      ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, hinv.daily_cap_inv⟩
    · dsimp only; simp [matchActiveTranche, isActiveLockedStatus, hst', htr']
      simpa [matchActiveTranche, hact] using hlock_m
    · dsimp only; simp only [Option.map_some, Option.getD_some] at hcons ⊢
      have h2 : matchActiveStake m' = m.stake_lamports.val := by simp [matchActiveStake, hst', hstake']
      rw [has_m] at hcons; rw [h2]; exact hcons
    · intro h; cases h
    · intro m0 hm0; injection hm0 with heq; subst heq
      exact ⟨(by rw [hst']; intro h; cases h), by rw [hstake']; exact hsd, by rw [hstake']; exact hs_pos⟩
    · intro m0 hm0 hf; injection hm0 with heq; subst heq; rw [hst'] at hf; cases hf
    · intro m0 hm0 hl; injection hm0 with heq; subst heq; rw [hst'] at hl; cases hl
    · intro m0 hm0 _; injection hm0 with heq; subst heq
      refine ⟨by rw [htr']; exact hpeak, by rw [htr']; exact htr_le,
        by rw [hcws']; exact hcw_gt, by rw [hcws']; exact hcw_le,
        by rw [hcwe', hmd', hcws']; exact hcwe_m, hsc0, hpo0, hto0, hpro0,
        ⟨_, hcode', fun _ => hnw'⟩, ?_, ?_⟩
      · intro _
        refine ⟨hbs', ?_, fun hc => by rw [hf']; rw [hce'] at hc; exact hce_lm hc⟩
        rw [hbo', hf', hle', hce']
      · intro hl _; rw [hle'] at hl; cases hl
    · intro m0 hm0 ht; injection hm0 with heq; subst heq; rw [hst'] at ht; simp [isTerminalStatus] at ht
  | settle_xmatch m okind sc now tbps tfin pl pr xl xr plan hm hset =>
    obtain ⟨hact, _, _, _, hsp⟩ :=
      ok_val_of_res_spec (plan_settle_xmatch_spec m s.pool okind sc now tbps tfin pl pr xl xr) hset
    rcases hsp with ⟨hxm, _, _, hplock, _, hmt, hmcw, hsk, _, _, _, _, _, hpcons, hout, _, _, _⟩
    dsimp only at hplock hpcons hout
    obtain ⟨_, hsd, hs_pos⟩ := hinv.some_base m hm
    have hlc : s.locked_tranche_peak = m.tranche_lamports.val ∧
        s.settlement_count = 0 ∧ s.total_player_out = 0 ∧
        s.total_treasury_out = 0 ∧ s.total_prize_out = 0 ∧
        matchActiveStake m = m.stake_lamports.val := by
      cases hst_m : m.status with
      | Locked =>
        obtain ⟨a, _, _, _, _, _, _, _, f, g, h, i⟩ := hinv.locked_inv m hm hst_m
        exact ⟨a, f, g, h, i, by simp [matchActiveStake, hst_m]⟩
      | Claiming =>
        obtain ⟨a, _, _, _, _, f, g, h, i, _, _, _⟩ := hinv.claiming_inv m hm hst_m
        exact ⟨a, f, g, h, i, by simp [matchActiveStake, hst_m]⟩
      | None | Funded | Settled | ClaimSettled | RefundedNoCert | RefundedTimeout =>
        simp [isActiveLockedStatus, hst_m] at hact
    obtain ⟨hpeak, hsc0, hpo0, hto0, hpro0, has_m⟩ := hlc
    have hlock_m : s.pool.locked_lamports.val = m.tranche_lamports.val := by
      have h := hinv.locked_exact; rw [hm] at h; simpa [matchActiveTranche, hact] using h
    have hcons := hinv.lamport_conservation; rw [hm] at hcons
    simp only [Option.map_some, Option.getD_some, has_m] at hcons
    refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, hinv.daily_cap_inv⟩
    · rw [hmt]; exact hinv.pool_max_tranche_pos
    · rw [hsk]; exact hinv.pool_skew_pos
    · rw [hsk, hmcw]; exact hinv.pool_window_gt_2skew
    · dsimp only; rw [hxm]; simp [matchActiveTranche, isActiveLockedStatus]; omega
    · dsimp only; rw [hxm]; simp [matchActiveStake]; omega
    · intro h; cases h
    · intro m0 hm0; injection hm0 with heq; subst heq; rw [hxm]
      exact ⟨(by intro h; cases h), hsd, hs_pos⟩
    · intro m0 hm0 hf; injection hm0 with heq; subst heq; rw [hxm] at hf; cases hf
    · intro m0 hm0 hl; injection hm0 with heq; subst heq; rw [hxm] at hl; cases hl
    · intro m0 hm0 hc; injection hm0 with heq; subst heq; rw [hxm] at hc; cases hc
    · intro m0 hm0 _; injection hm0 with heq; subst heq; rw [hxm]
      exact ⟨by dsimp only; omega, hpeak, by dsimp only; omega⟩
  | settle_xclaim m now tbps tfin pl pr xl xr plan hm hset =>
    obtain ⟨hst_m, _, _, hsp⟩ :=
      ok_val_of_res_spec (plan_settle_xclaim_spec m s.pool now tbps tfin pl pr xl xr) hset
    rcases hsp with ⟨hxm, _, _, hplock, _, hmt, hmcw, hsk, _, _, _, _, _, hpcons, hout, _, _, _⟩
    dsimp only at hplock hpcons hout
    obtain ⟨_, hsd, hs_pos⟩ := hinv.some_base m hm
    obtain ⟨hpeak, _, _, _, _, hsc0, hpo0, hto0, hpro0, _, _, _⟩ := hinv.claiming_inv m hm hst_m
    have hlock_m : s.pool.locked_lamports.val = m.tranche_lamports.val := by
      have h := hinv.locked_exact; rw [hm] at h
      simpa [matchActiveTranche, isActiveLockedStatus, hst_m] using h
    have hcons := hinv.lamport_conservation; rw [hm] at hcons
    simp only [Option.map_some, Option.getD_some, matchActiveStake, hst_m] at hcons
    refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, hinv.daily_cap_inv⟩
    · rw [hmt]; exact hinv.pool_max_tranche_pos
    · rw [hsk]; exact hinv.pool_skew_pos
    · rw [hsk, hmcw]; exact hinv.pool_window_gt_2skew
    · dsimp only; rw [hxm]; simp [matchActiveTranche, isActiveLockedStatus]; omega
    · dsimp only; rw [hxm]; simp [matchActiveStake]; omega
    · intro h; cases h
    · intro m0 hm0; injection hm0 with heq; subst heq; rw [hxm]
      exact ⟨(by intro h; cases h), hsd, hs_pos⟩
    · intro m0 hm0 hf; injection hm0 with heq; subst heq; rw [hxm] at hf; cases hf
    · intro m0 hm0 hl; injection hm0 with heq; subst heq; rw [hxm] at hl; cases hl
    · intro m0 hm0 hc; injection hm0 with heq; subst heq; rw [hxm] at hc; cases hc
    · intro m0 hm0 _; injection hm0 with heq; subst heq; rw [hxm]
      exact ⟨by dsimp only; omega, hpeak, by dsimp only; omega⟩
  | refund_xmatch m kind now pl pr xl xr plan hm href =>
    obtain ⟨htp, _, hnocert, htimeout⟩ :=
      ok_val_of_res_spec (plan_refund_xmatch_spec m s.pool kind now pl pr xl xr) href
    obtain ⟨_, hsd, hs_pos⟩ := hinv.some_base m hm
    cases kind with
    | NoCert =>
      obtain ⟨hst_m, _, hxm, hpool, _⟩ := hnocert rfl
      obtain ⟨htr0, _, _, _, hpeak0, hsc0, hpo0, hto0, hpro0⟩ := hinv.funded_inv m hm hst_m
      have hlock0 : s.pool.locked_lamports.val = 0 := by
        have h := hinv.locked_exact; rw [hm] at h
        simpa [matchActiveTranche, isActiveLockedStatus, hst_m] using h
      have hcons := hinv.lamport_conservation; rw [hm] at hcons
      simp only [Option.map_some, Option.getD_some, matchActiveStake, hst_m] at hcons
      refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, hinv.daily_cap_inv⟩
      · rw [hpool]; exact hinv.pool_max_tranche_pos
      · rw [hpool]; exact hinv.pool_skew_pos
      · rw [hpool]; exact hinv.pool_window_gt_2skew
      · dsimp only; rw [hpool, hxm]; simp [matchActiveTranche, isActiveLockedStatus, hlock0]
      · dsimp only; rw [hpool, hxm, htp]; simp [matchActiveStake]; omega
      · intro h; cases h
      · intro m0 hm0; injection hm0 with heq; subst heq; rw [hxm]
        exact ⟨(by intro h; cases h), hsd, hs_pos⟩
      · intro m0 hm0 hf; injection hm0 with heq; subst heq; rw [hxm] at hf; cases hf
      · intro m0 hm0 hl; injection hm0 with heq; subst heq; rw [hxm] at hl; cases hl
      · intro m0 hm0 hc; injection hm0 with heq; subst heq; rw [hxm] at hc; cases hc
      · intro m0 hm0 _; injection hm0 with heq; subst heq; rw [hxm]
        exact ⟨by dsimp only; omega, by dsimp only; omega, by dsimp only; rw [htp]; omega⟩
    | Timeout =>
      obtain ⟨hst_m, _, hxm, _, _, hplock, _, hpcons, hmt, hmcw, hsk⟩ := htimeout rfl
      obtain ⟨hpeak, _, _, _, _, _, _, _, hsc0, hpo0, hto0, hpro0⟩ := hinv.locked_inv m hm hst_m
      have hlock_m : s.pool.locked_lamports.val = m.tranche_lamports.val := by
        have h := hinv.locked_exact; rw [hm] at h
        simpa [matchActiveTranche, isActiveLockedStatus, hst_m] using h
      have hcons := hinv.lamport_conservation; rw [hm] at hcons
      simp only [Option.map_some, Option.getD_some, matchActiveStake, hst_m] at hcons
      refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, hinv.daily_cap_inv⟩
      · rw [hmt]; exact hinv.pool_max_tranche_pos
      · rw [hsk]; exact hinv.pool_skew_pos
      · rw [hsk, hmcw]; exact hinv.pool_window_gt_2skew
      · dsimp only; rw [hxm]; simp [matchActiveTranche, isActiveLockedStatus]; omega
      · dsimp only; rw [hxm, htp]; simp [matchActiveStake]; omega
      · intro h; cases h
      · intro m0 hm0; injection hm0 with heq; subst heq; rw [hxm]
        exact ⟨(by intro h; cases h), hsd, hs_pos⟩
      · intro m0 hm0 hf; injection hm0 with heq; subst heq; rw [hxm] at hf; cases hf
      · intro m0 hm0 hl; injection hm0 with heq; subst heq; rw [hxm] at hl; cases hl
      · intro m0 hm0 hc; injection hm0 with heq; subst heq; rw [hxm] at hc; cases hc
      · intro m0 hm0 _; injection hm0 with heq; subst heq; rw [hxm]
        exact ⟨by dsimp only; omega, hpeak, by dsimp only; rw [htp]; omega⟩

theorem xchainReachable_inv {s : XchainState} (hr : XchainReachable s) : XchainInv s := by
  induction hr with
  | init hi => exact xchainInit_inv hi
  | step _ hs ih => exact xchainStep_inv ih hs

/-- **Tier 2 Crown Theorem 1 — Global Pool & Match Solvency, Exact Conservation,
    Zero Over-Payout, and Zero Double-Settlement:**
    Across ANY arbitrary-length sequence of `xchain_core` transitions:
    1. Pool locked lamports ALWAYS equals the exact active match tranche (`≤ free + locked`);
    2. Global lamport conservation holds with zero creation or destruction of funds;
    3. Total match external outflow NEVER exceeds `stake + locked_tranche`;
    4. Every match settles or refunds AT MOST ONCE (`settlement_count ≤ 1`). -/
theorem xchain_global_solvency {s : XchainState} (hr : XchainReachable s) :
    s.pool.locked_lamports.val = (s.xmatch.map matchActiveTranche).getD 0 ∧
    s.pool.locked_lamports.val ≤ s.pool.free_lamports.val + s.pool.locked_lamports.val ∧
    (s.pool.free_lamports.val + s.pool.locked_lamports.val +
      (s.xmatch.map matchActiveStake).getD 0 + s.total_withdrawn +
      s.total_player_out + s.total_treasury_out + s.total_prize_out =
      s.total_deposited + s.stake_deposited) ∧
    s.total_player_out + s.total_treasury_out + s.total_prize_out ≤
      s.stake_deposited + s.locked_tranche_peak ∧
    s.settlement_count ≤ 1 := by
  have hinv := xchainReachable_inv hr
  refine ⟨hinv.locked_exact, Nat.le_add_left _ _, hinv.lamport_conservation, ?_, ?_⟩
  · cases hm : s.xmatch with
    | none =>
      obtain ⟨_, _, hpo, hto, hpro, _⟩ := hinv.none_accounting hm
      omega
    | some m =>
      cases hst : m.status with
      | None => exact False.elim ((hinv.some_base m hm).1 hst)
      | Funded =>
        obtain ⟨_, _, _, _, _, _, hpo, hto, hpro⟩ := hinv.funded_inv m hm hst; omega
      | Locked =>
        obtain ⟨_, _, _, _, _, _, _, _, _, hpo, hto, hpro⟩ := hinv.locked_inv m hm hst; omega
      | Claiming =>
        obtain ⟨_, _, _, _, _, _, hpo, hto, hpro, _, _, _⟩ := hinv.claiming_inv m hm hst; omega
      | Settled | ClaimSettled | RefundedNoCert | RefundedTimeout =>
        exact (hinv.terminal_inv m hm (by simp [isTerminalStatus, hst])).2.2
  · cases hm : s.xmatch with
    | none =>
      obtain ⟨_, _, _, _, _, hsc⟩ := hinv.none_accounting hm; omega
    | some m =>
      cases hst : m.status with
      | None => exact False.elim ((hinv.some_base m hm).1 hst)
      | Funded =>
        obtain ⟨_, _, _, _, _, hsc, _, _, _⟩ := hinv.funded_inv m hm hst; omega
      | Locked =>
        obtain ⟨_, _, _, _, _, _, _, _, hsc, _, _, _⟩ := hinv.locked_inv m hm hst; omega
      | Claiming =>
        obtain ⟨_, _, _, _, _, hsc, _, _, _, _, _, _⟩ := hinv.claiming_inv m hm hst; omega
      | Settled | ClaimSettled | RefundedNoCert | RefundedTimeout =>
        have hsc := (hinv.terminal_inv m hm (by simp [isTerminalStatus, hst])).1; omega

/-- **Tier 2 Crown Theorem 2 — Terminal State Absorption (Zero Double-Settlement):**
    Once a match reaches any terminal state (`Settled`, `ClaimSettled`, `RefundedNoCert`,
    `RefundedTimeout`), NO match-mutating `xchain_core` transition can ever succeed, and
    the match & settlement count remain permanently frozen across all subsequent pool steps. -/
theorem xchain_terminal_absorbing {s s' : XchainState} {m : CoreXMatch}
    (hm : s.xmatch = some m) (hterm : isTerminalStatus m.status = true)
    (hstep : XchainStep s s') :
    s'.xmatch = some m ∧ s'.settlement_count = s.settlement_count := by
  have hnot_funded : m.status ≠ XMatchStatusCore.Funded := by
    cases h : m.status <;> simp [isTerminalStatus, h] at hterm <;> (intro hc; cases hc)
  have hnot_locked : m.status ≠ XMatchStatusCore.Locked := by
    cases h : m.status <;> simp [isTerminalStatus, h] at hterm <;> (intro hc; cases hc)
  have hnot_claiming : m.status ≠ XMatchStatusCore.Claiming := by
    cases h : m.status <;> simp [isTerminalStatus, h] at hterm <;> (intro hc; cases hc)
  have hnot_active : isActiveLockedStatus m.status = false := by
    cases h : m.status <;> simp [isTerminalStatus, h] at hterm <;> rfl
  cases hstep with
  | deposit | withdraw | daily_rollover => exact ⟨hm, rfl⟩
  | create_xmatch _ _ _ _ _ _ hnone _ => rw [hm] at hnone; cases hnone
  | lock_tranche m0 _ _ _ _ _ _ _ hm0 h =>
    rw [hm] at hm0; injection hm0 with heq; subst heq
    exact False.elim (hnot_funded (ok_val_of_res_spec (plan_lock_tranche_spec _ _ _ _ _ _ _ _ _) h).1)
  | open_xclaim m0 _ _ _ hm0 h =>
    rw [hm] at hm0; injection hm0 with heq; subst heq
    exact False.elim (hnot_locked (ok_val_of_res_spec (plan_open_xclaim_spec _ _ _ _) h).1)
  | supersede_xclaim m0 _ _ _ hm0 h =>
    rw [hm] at hm0; injection hm0 with heq; subst heq
    exact False.elim (hnot_claiming (ok_val_of_res_spec (plan_supersede_xclaim_spec _ _ _) h).1)
  | counter_equivocation m0 _ _ _ _ _ hm0 h =>
    rw [hm] at hm0; injection hm0 with heq; subst heq
    have hact := (ok_val_of_res_spec (plan_counter_equivocation_spec _ _ _ _ _) h).1
    rw [hnot_active] at hact; cases hact
  | local_equivocation m0 _ _ _ _ hm0 h =>
    rw [hm] at hm0; injection hm0 with heq; subst heq
    have hact := (ok_val_of_res_spec (plan_local_equivocation_spec _ _ _ _) h).1
    rw [hnot_active] at hact; cases hact
  | settle_xmatch m0 _ _ _ _ _ _ _ _ _ _ hm0 h =>
    rw [hm] at hm0; injection hm0 with heq; subst heq
    have hact := (ok_val_of_res_spec (plan_settle_xmatch_spec _ _ _ _ _ _ _ _ _ _ _) h).1
    rw [hnot_active] at hact; cases hact
  | settle_xclaim m0 _ _ _ _ _ _ _ _ hm0 h =>
    rw [hm] at hm0; injection hm0 with heq; subst heq
    exact False.elim (hnot_claiming (ok_val_of_res_spec (plan_settle_xclaim_spec _ _ _ _ _ _ _ _ _) h).1)
  | refund_xmatch m0 kind _ _ _ _ _ _ hm0 h =>
    rw [hm] at hm0; injection hm0 with heq; subst heq
    have hr := ok_val_of_res_spec (plan_refund_xmatch_spec _ _ _ _ _ _ _ _) h
    cases kind with
    | NoCert => exact False.elim (hnot_funded (hr.2.2.1 rfl).1)
    | Timeout => exact False.elim (hnot_locked (hr.2.2.2 rfl).1)

/-- **Tier 2 Crown Theorem 3 — Daily Tranche Cap Preservation Across Rollovers:**
    Along any reachable trace without operator override, `locked_in_window ≤ daily_tranche_cap`
    holds unconditionally across arbitrary rollovers and tranche locks. -/
theorem xchain_daily_cap_respected {s : XchainState} (hr : XchainReachable s)
    (hno_op : s.operator_used_daily = false) :
    ∀ w, s.daily_window = some w → w.locked_in_window.val ≤ w.daily_tranche_cap.val :=
  (xchainReachable_inv hr).daily_cap_inv hno_op

/-- **Tier 2 Crown Theorem 4 — Late-Mirror Zero-Float-Drain Guarantee:**
    In any reachable `Claiming` state with `bitLateMirror m.flags = true`:
    1. `m.best_outcome_kind` NEVER decodes to `WinAll`;
    2. ANY `plan_settle_xclaim` execution consumes ZERO pool tranche (`tranche_consumed = 0`),
       releases 100% of `m.tranche_lamports`, and leaves `pool.free_lamports` increased by at
       least `m.tranche_lamports`. -/
theorem xchain_late_mirror_zero_float_drain {s : XchainState} {m : CoreXMatch}
    (hr : XchainReachable s) (hm : s.xmatch = some m)
    (hst : m.status = XMatchStatusCore.Claiming) (hlm : bitLateMirror m.flags = true) :
    (∃ o, outcome_from_u8 m.best_outcome_kind = ok (some o) ∧
      isWinAllBool o (bitIsP1 m.flags) = false) ∧
    (∀ now tbps tfin pl pr xl xr plan,
      plan_settle_xclaim m s.pool now tbps tfin pl pr xl xr = ok (core.result.Result.Ok plan) →
      isWinAllBool plan.outcome (bitIsP1 m.flags) = false ∧
      plan.tranche_consumed.val = 0 ∧
      plan.split.tranche_released.val = m.tranche_lamports.val ∧
      s.pool.free_lamports.val + m.tranche_lamports.val ≤ plan.pool.free_lamports.val) := by
  have hinv := xchainReachable_inv hr
  obtain ⟨_, _, _, _, _, _, _, _, _, ⟨o, ho, hnw⟩, _, _⟩ := hinv.claiming_inv m hm hst
  refine ⟨⟨o, ho, hnw hlm⟩, ?_⟩
  intro now tbps tfin pl pr xl xr plan hset
  obtain ⟨_, hpo, _, hsp⟩ :=
    ok_val_of_res_spec (plan_settle_xclaim_spec m s.pool now tbps tfin pl pr xl xr) hset
  rw [ho] at hpo
  have heq : o = plan.outcome := Option.some.inj (ok_inj hpo)
  subst heq
  have hzd := hsp.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.1 (hnw hlm)
  exact ⟨hnw hlm, hzd.1, hzd.2.1, hzd.2.2⟩

/-- **Tier 2 Crown Theorem 5 — Late-Mirror Constructive Rebuttal & `ISA-CHAIN-1` Anti-Poisoning:**
    Whenever a reachable un-equivocated late-mirror claim (`k ≤ 3`) is active in `Claiming`:
    1. The rebuttal window `[t_open, D + 6 * W]` has strictly positive width `≥ W > 2 * skew > 0`
       for any late-mirror open time `t_open ≤ D + 5 * W`, and sits strictly `2 * W > 4 * skew > 0`
       before `claim_window_end = D + 8 * W`;
    2. `plan_settle_xclaim` is strictly BLOCKED (`Err DeadlineNotReached`) throughout `now ≤ D + 8 * W`;
    3. Throughout `now ≤ D + 6 * W`, ANY honest higher checkpoint (`best_step_count < cp.step_count ≤ 4`)
       that either improves out of `LoseAll` or reaches terminal step `4` SUCCEEDS via
       `plan_supersede_xclaim`, recovering uncapped `raw` (`bitLateMirror = false`) in-window
       (`now ≤ D + (k+1)*W`, `ISA-CHAIN-1`) and preserving the non-`WinAll` late-mirror cap
       (`bitLateMirror = true`, zero float drain) past `D + (k+1)*W`. -/
theorem xchain_late_mirror_rebuttal_liveness {s : XchainState} {m : CoreXMatch}
    (hr : XchainReachable s) (hm : s.xmatch = some m)
    (hst : m.status = XMatchStatusCore.Claiming)
    (hleq : m.local_equivocated = false)
    (hlm : bitLateMirror m.flags = true)
    (hlo : -(2 ^ 63 : ℤ) ≤ m.match_deadline.val)
    (hhi : m.match_deadline.val + 8 * (m.claim_window_secs.val : ℤ) ≤ 2 ^ 63 - 1) :
    -- 1. Strictly positive rebuttal window width & gap before settlement:
    (∀ t_open : ℤ, t_open ≤ m.match_deadline.val + 5 * (m.claim_window_secs.val : ℤ) →
      2 * (s.pool.skew_margin_secs.val : ℤ) <
        (m.match_deadline.val + 6 * (m.claim_window_secs.val : ℤ)) - t_open) ∧
    4 * (s.pool.skew_margin_secs.val : ℤ) <
      m.claim_window_end.val - (m.match_deadline.val + 6 * (m.claim_window_secs.val : ℤ)) ∧
    -- 2. Settlement strictly blocked throughout `now ≤ D + 8 * W`:
    (∀ now tbps tfin pl pr xl xr,
      now.val ≤ m.claim_window_end.val →
      plan_settle_xclaim m s.pool now tbps tfin pl pr xl xr =
        ok (core.result.Result.Err XChainCoreError.DeadlineNotReached)) ∧
    -- 3. Honest higher checkpoint rebuttal ALWAYS succeeds throughout `now ≤ D + 6 * W`:
    (∀ (cp : CoreCheckpoint) (now : Std.I64),
      let raw := deriveClaimPure cp.step_count cp.p1_guess cp.p2_guess cp.first_committer cp.matchup_type
      m.best_step_count.val < cp.step_count.val →
      cp.step_count.val ≤ 4 →
      now.val ≤ m.match_deadline.val + 6 * (m.claim_window_secs.val : ℤ) →
      (isLoseAllBool raw (bitIsP1 m.flags) = false ∨
       cp.step_count = TERMINAL_STEP_COUNT) →
      ∃ m', plan_supersede_xclaim m cp now = ok (core.result.Result.Ok m') ∧
        m'.status = XMatchStatusCore.Claiming ∧
        m'.best_step_count = cp.step_count ∧
        ∃ o', outcome_from_u8 m'.best_outcome_kind = ok (some o') ∧
          (bitLateMirror m'.flags = true → isWinAllBool o' (bitIsP1 m'.flags) = false) ∧
          (now.val ≤ m.match_deadline.val + ((cp.step_count.val : ℤ) + 1) * (m.claim_window_secs.val : ℤ) →
            bitLateMirror m'.flags = false ∧ o' = raw) ∧
          (m.match_deadline.val + ((cp.step_count.val : ℤ) + 1) * (m.claim_window_secs.val : ℤ) < now.val →
            bitLateMirror m'.flags = true ∧ isWinAllBool o' (bitIsP1 m'.flags) = false)) := by
  have hinv := xchainReachable_inv hr
  obtain ⟨_, _, hcw_gt, _, hcwe, _, _, _, _, ⟨o, ho, _⟩, _, _⟩ := hinv.claiming_inv m hm hst
  have hcode8 : m.best_outcome_kind.val ≤ 8 := outcome_code_le_8 m.best_outcome_kind o ho
  refine ⟨?_, ?_, ?_, ?_⟩
  · intro t_open ht; omega
  · omega
  · intro now tbps tfin pl pr xl xr hnow
    exact plan_settle_xclaim_blocked_before_window m s.pool now tbps tfin pl pr xl xr
      hst (by simp [hleq]) hnow
  · intro cp now
    dsimp only
    intro hlt hstep hnow hrebut
    exact plan_supersede_xclaim_late_rebuttal_ok m cp now hst hleq hlm hcode8
      hlt hstep hcwe hlo hhi hnow hrebut

/-- **Tier 2 Crown Theorem 6 — Equivocation Dominance (`ISA-CHAIN-1` Uncapped Slash):**
    Once either local or counter equivocation is proven in a reachable `Claiming` state:
    1. `best_step_count = EQUIVOCATION_FINAL_STEP` and `best_outcome_kind` is locked to the
       exact uncapped equivocation verdict (and `counter_equivocated → bitLateMirror = false`);
    2. NO non-equivocation claim transition (`plan_open_xclaim`, `plan_supersede_xclaim`)
       and NO refund (`plan_refund_xmatch`) can ever succeed;
    3. If `local_equivocated = true`, `plan_settle_xmatch` strictly rejects EVERY non-`LoseAll`
       outcome (only slashing / `LoseAll` can ever settle). -/
theorem xchain_equivocation_dominance {s : XchainState} {m : CoreXMatch}
    (hr : XchainReachable s) (hm : s.xmatch = some m)
    (heq : m.local_equivocated = true ∨ m.counter_equivocated = true) :
    (m.status = XMatchStatusCore.Claiming ∨ isTerminalStatus m.status = true) ∧
    (m.status = XMatchStatusCore.Claiming →
      m.best_step_count = EQUIVOCATION_FINAL_STEP ∧
      m.best_outcome_kind = outcomeCode
        (equivOutcome (bitIsP1 m.flags) m.local_equivocated m.counter_equivocated) ∧
      (m.counter_equivocated = true → bitLateMirror m.flags = false) ∧
      (∀ cp now m', plan_open_xclaim m s.pool cp now ≠ ok (core.result.Result.Ok m')) ∧
      (∀ cp now m', plan_supersede_xclaim m cp now ≠ ok (core.result.Result.Ok m')) ∧
      (∀ kind now pl pr xl xr plan,
        plan_refund_xmatch m s.pool kind now pl pr xl xr ≠ ok (core.result.Result.Ok plan)) ∧
      (m.local_equivocated = true →
        ∀ okind sc now tbps tfin pl pr xl xr plan,
          plan_settle_xmatch m s.pool okind sc now tbps tfin pl pr xl xr =
            ok (core.result.Result.Ok plan) →
          isLoseAllBool plan.outcome (bitIsP1 m.flags) = true)) := by
  have hinv := xchainReachable_inv hr
  have hst_disj : m.status = XMatchStatusCore.Claiming ∨ isTerminalStatus m.status = true := by
    cases hst : m.status with
    | None => exact False.elim ((hinv.some_base m hm).1 hst)
    | Funded =>
      obtain ⟨_, hl, hc, _, _, _, _, _, _⟩ := hinv.funded_inv m hm hst
      rcases heq with h | h <;> simp_all
    | Locked =>
      obtain ⟨_, _, _, _, _, hl, hc, _, _, _, _, _⟩ := hinv.locked_inv m hm hst
      rcases heq with h | h <;> simp_all
    | Claiming => exact Or.inl rfl
    | Settled | ClaimSettled | RefundedNoCert | RefundedTimeout =>
      exact Or.inr (by simp [isTerminalStatus])
  refine ⟨hst_disj, ?_⟩
  intro hcl
  obtain ⟨_, _, _, _, _, _, _, _, _, _, heq_dom, _⟩ := hinv.claiming_inv m hm hcl
  obtain ⟨hbs, hbo, hce_lm⟩ := heq_dom heq
  refine ⟨hbs, hbo, hce_lm, ?_, ?_, ?_, ?_⟩
  · intro cp now m' h
    have hst_l := (ok_val_of_res_spec (plan_open_xclaim_spec m s.pool cp now) h).1
    rw [hcl] at hst_l; cases hst_l
  · intro cp now m' h
    have hne := (ok_val_of_res_spec (plan_supersede_xclaim_spec m cp now) h).2.2.1
    exact hne hbs
  · intro kind now pl pr xl xr plan h
    have href := ok_val_of_res_spec (plan_refund_xmatch_spec m s.pool kind now pl pr xl xr) h
    cases kind with
    | NoCert => have hf := (href.2.2.1 rfl).1; rw [hcl] at hf; cases hf
    | Timeout => have hl := (href.2.2.2 rfl).1; rw [hcl] at hl; cases hl
  · intro hleq okind sc now tbps tfin pl pr xl xr plan hset
    exact (ok_val_of_res_spec (plan_settle_xmatch_spec m s.pool okind sc now tbps tfin pl pr xl xr) hset).2.2.1
      hleq hcl

/-- **Tier 2 Crown Theorem 7 — Strict Dispute-Rank Monotonicity & Bounded Termination:**
    Every `Claiming → Claiming` match transition (`supersede_xclaim`, `counter_equivocation`,
    `local_equivocation`) strictly increases `disputeRank m < disputeRank m' ≤ 6`, so the
    dispute phase terminates in at most 6 transitions. -/
theorem xchain_dispute_rank_strict_mono {s s' : XchainState} {m m' : CoreXMatch}
    (hm : s.xmatch = some m) (hm' : s'.xmatch = some m')
    (hcl : m.status = XMatchStatusCore.Claiming) (hcl' : m'.status = XMatchStatusCore.Claiming)
    (hstep : XchainStep s s')
    (hchanged : m' ≠ m) :
    disputeRank m < disputeRank m' ∧ disputeRank m' ≤ 6 := by
  have h255 : (EQUIVOCATION_FINAL_STEP : Std.U8).val = 255 := by
    unfold EQUIVOCATION_FINAL_STEP; decide
  cases hstep with
  | deposit | withdraw | daily_rollover =>
    rw [hm] at hm'; injection hm' with heq; exact False.elim (hchanged heq.symm)
  | create_xmatch _ _ _ _ _ _ hnone _ => rw [hm] at hnone; cases hnone
  | lock_tranche m0 _ _ _ _ _ _ _ hm0 h =>
    rw [hm] at hm0; injection hm0 with heq; subst heq
    have hf := (ok_val_of_res_spec (plan_lock_tranche_spec _ _ _ _ _ _ _ _ _) h).1
    rw [hcl] at hf; cases hf
  | open_xclaim m0 _ _ _ hm0 h =>
    rw [hm] at hm0; injection hm0 with heq; subst heq
    have hl := (ok_val_of_res_spec (plan_open_xclaim_spec _ _ _ _) h).1
    rw [hcl] at hl; cases hl
  | supersede_xclaim m0 m1 cp now hm0 h =>
    rw [hm] at hm0; injection hm0 with heq; subst heq
    injection hm' with heq'; subst heq'
    obtain ⟨_, _, _, hlt, hle, _, _, hbs', _, _, _, _, _, _, _, _, _, _, _, hle', hce'⟩ :=
      ok_val_of_res_spec (plan_supersede_xclaim_spec m cp now) h
    refine ⟨?_, disputeRank_le_6 m1⟩
    unfold disputeRank
    rw [hbs', hle', hce']
    split_ifs <;> omega
  | counter_equivocation m0 m1 sa sb dd now hm0 h =>
    rw [hm] at hm0; injection hm0 with heq; subst heq
    injection hm' with heq'; subst heq'
    obtain ⟨_, hce0, _, _, _, _, _, hce', hle', hbs', _, _, _, _, _, _, _, _, _, _, _, _, _, _, _⟩ :=
      ok_val_of_res_spec (plan_counter_equivocation_spec m sa sb dd now) h
    refine ⟨?_, disputeRank_le_6 m1⟩
    unfold disputeRank
    simp only [hbs', h255, hle', hce', hce0, Bool.false_eq_true, ↓reduceIte]
    split_ifs <;> omega
  | local_equivocation m0 m1 sa sb dd hm0 h =>
    rw [hm] at hm0; injection hm0 with heq; subst heq
    injection hm' with heq'; subst heq'
    obtain ⟨_, hle0, _, _, _, _, hle', hce', hbs', _, _, _, _, _, _, _, _, _, _, _, _⟩ :=
      ok_val_of_res_spec (plan_local_equivocation_spec m sa sb dd) h
    refine ⟨?_, disputeRank_le_6 m1⟩
    unfold disputeRank
    simp only [hbs', h255, hle', hce', hle0, Bool.false_eq_true, ↓reduceIte]
    split_ifs <;> omega
  | settle_xmatch m0 _ _ _ _ _ _ _ _ _ _ hm0 h =>
    injection hm' with heq'; subst heq'
    have hxm := (ok_val_of_res_spec (plan_settle_xmatch_spec _ _ _ _ _ _ _ _ _ _ _) h).2.2.2.2.1
    rw [hxm] at hcl'; cases hcl'
  | settle_xclaim m0 _ _ _ _ _ _ _ _ hm0 h =>
    injection hm' with heq'; subst heq'
    have hxm := (ok_val_of_res_spec (plan_settle_xclaim_spec _ _ _ _ _ _ _ _ _) h).2.2.2.1
    rw [hxm] at hcl'; cases hcl'
  | refund_xmatch m0 kind _ _ _ _ _ _ hm0 h =>
    injection hm' with heq'; subst heq'
    have hr := ok_val_of_res_spec (plan_refund_xmatch_spec _ _ _ _ _ _ _ _) h
    cases kind with
    | NoCert => have hxm := (hr.2.2.1 rfl).2.2.1; rw [hxm] at hcl'; cases hcl'
    | Timeout => have hxm := (hr.2.2.2 rfl).2.2.1; rw [hxm] at hcl'; cases hcl'

/-- Multi-step sequence of distinct `Claiming → Claiming` dispute transitions of length `n`. -/
inductive DisputeChain : ℕ → XchainState → XchainState → Prop where
  | zero (s : XchainState) (m : CoreXMatch)
      (hm : s.xmatch = some m) (hcl : m.status = XMatchStatusCore.Claiming) :
      DisputeChain 0 s s
  | cons {n : ℕ} {s s₁ s₂ : XchainState} {m m₁ : CoreXMatch}
      (hm : s.xmatch = some m) (hm₁ : s₁.xmatch = some m₁)
      (hcl : m.status = XMatchStatusCore.Claiming)
      (hcl₁ : m₁.status = XMatchStatusCore.Claiming)
      (hstep : XchainStep s s₁) (hchanged : m₁ ≠ m)
      (hrest : DisputeChain n s₁ s₂) :
      DisputeChain (n + 1) s s₂

theorem disputeChain_rank_bound {n : ℕ} {s s' : XchainState}
    (hc : DisputeChain n s s') :
    ∃ m m', s.xmatch = some m ∧ s'.xmatch = some m' ∧
      disputeRank m + n ≤ disputeRank m' ∧ disputeRank m' ≤ 6 := by
  induction hc with
  | zero s m hm _ => exact ⟨m, m, hm, hm, by omega, disputeRank_le_6 m⟩
  | cons hm hm₁ hcl hcl₁ hstep hchanged _ ih =>
    obtain ⟨m₁', m', hm₁', hm', hle, h6⟩ := ih
    rw [hm₁] at hm₁'; injection hm₁' with heq; subst heq
    have hmono := xchain_dispute_rank_strict_mono hm hm₁ hcl hcl₁ hstep hchanged
    exact ⟨_, m', hm, hm', by omega, h6⟩

/-- **Tier 2 Crown Theorem 7b — Bounded Dispute-Phase Termination (`≤ 6` Steps):**
    Any sequence of distinct `Claiming → Claiming` dispute transitions (`supersede_xclaim`,
    `counter_equivocation`, `local_equivocation`) has length at most `6`. -/
theorem xchain_dispute_phase_max_6_steps {n : ℕ} {s s' : XchainState}
    (hc : DisputeChain n s s') : n ≤ 6 := by
  obtain ⟨_, _, _, _, hle, h6⟩ := disputeChain_rank_bound hc
  omega

/-! ### 7B. Concurrent Multi-Match Pool Solvency (`MultiMatchStep`) -/

def sumActiveTranches : List (ℕ × CoreXMatch) → ℕ
  | [] => 0
  | (_, m) :: rest => matchActiveTranche m + sumActiveTranches rest

def sumActiveStakes : List (ℕ × CoreXMatch) → ℕ
  | [] => 0
  | (_, m) :: rest => matchActiveStake m + sumActiveStakes rest

theorem sumActiveTranches_append (l1 l2 : List (ℕ × CoreXMatch)) :
    sumActiveTranches (l1 ++ l2) = sumActiveTranches l1 + sumActiveTranches l2 := by
  induction l1 with
  | nil => simp [sumActiveTranches]
  | cons p rest ih =>
    rcases p with ⟨_, m⟩
    simp [sumActiveTranches, ih, Nat.add_assoc]

theorem sumActiveStakes_append (l1 l2 : List (ℕ × CoreXMatch)) :
    sumActiveStakes (l1 ++ l2) = sumActiveStakes l1 + sumActiveStakes l2 := by
  induction l1 with
  | nil => simp [sumActiveStakes]
  | cons p rest ih =>
    rcases p with ⟨_, m⟩
    simp [sumActiveStakes, ih, Nat.add_assoc]

theorem matchActiveTranche_le_sum {id : ℕ} {m : CoreXMatch} {ms : List (ℕ × CoreXMatch)}
    (hmem : (id, m) ∈ ms) :
    matchActiveTranche m ≤ sumActiveTranches ms := by
  induction ms with
  | nil => cases hmem
  | cons p rest ih =>
    rcases p with ⟨id0, m0⟩
    simp only [List.mem_cons] at hmem
    rcases hmem with heq | hmem'
    · injection heq with _ hm; subst hm; simp [sumActiveTranches]
    · have := ih hmem'; simp [sumActiveTranches]; omega

private theorem list_nodup_map_replace {pre post : List (ℕ × CoreXMatch)} {id : ℕ}
    {m m' : CoreXMatch} :
    ((pre ++ (id, m') :: post).map Prod.fst) = ((pre ++ (id, m) :: post).map Prod.fst) := by
  simp [List.map_append]

private theorem mem_replace_iff {pre post : List (ℕ × CoreXMatch)} {id id0 : ℕ}
    {m m' m0 : CoreXMatch}
    (hnodup : ((pre ++ (id, m) :: post).map Prod.fst).Nodup)
    (hmem : (id0, m0) ∈ pre ++ (id, m') :: post) :
    (id0 = id ∧ m0 = m') ∨ (id0 ≠ id ∧ (id0, m0) ∈ pre ++ (id, m) :: post) := by
  simp only [List.mem_append, List.mem_cons] at hmem
  rcases hmem with hpre | heq | hpost
  · right
    have hne : id0 ≠ id := by
      intro hid; subst hid
      have hin : id0 ∈ pre.map Prod.fst := List.mem_map.mpr ⟨(id0, m0), hpre, rfl⟩
      rw [List.map_append, List.map_cons, List.nodup_append] at hnodup
      exact hnodup.2.2 id0 hin id0 (List.mem_cons_self ..) rfl
    exact ⟨hne, List.mem_append.mpr (Or.inl hpre)⟩
  · injection heq with hid hm0
    exact Or.inl ⟨hid, hm0⟩
  · right
    have hne : id0 ≠ id := by
      intro hid; subst hid
      have hin : id0 ∈ post.map Prod.fst := List.mem_map.mpr ⟨(id0, m0), hpost, rfl⟩
      rw [List.map_append, List.map_cons, List.nodup_append] at hnodup
      exact (List.nodup_cons.mp hnodup.2.1).1 hin
    exact ⟨hne, List.mem_append.mpr (Or.inr (List.mem_cons_of_mem _ hpost))⟩

/-- Concurrent multi-match state sharing a single `CoreXPool` and `Option DailyTrancheWindow`. -/
structure MultiMatchState where
  pool : CoreXPool
  xmatches : List (ℕ × CoreXMatch)
  daily_window : Option DailyTrancheWindow
  operator_used_daily : Bool
  total_deposited : ℕ
  total_withdrawn : ℕ
  total_stakes_in : ℕ
  total_player_out : ℕ
  total_treasury_out : ℕ
  total_prize_out : ℕ
  settled_ids : List ℕ

inductive MultiMatchInit : MultiMatchState → Prop where
  | mk (max_tranche : Std.U64) (max_cw skew : Std.U32) (pool : CoreXPool)
      (dw : Option DailyTrancheWindow)
      (hinit : plan_initialize_xpool max_tranche max_cw skew = ok (core.result.Result.Ok pool))
      (hdw : ∀ w, dw = some w → w.locked_in_window.val ≤ w.daily_tranche_cap.val) :
      MultiMatchInit {
        pool := pool
        xmatches := []
        daily_window := dw
        operator_used_daily := false
        total_deposited := 0
        total_withdrawn := 0
        total_stakes_in := 0
        total_player_out := 0
        total_treasury_out := 0
        total_prize_out := 0
        settled_ids := []
      }

/-- Multi-match concurrent transition system exercising all 12 extracted `xchain_core`
    transitions across an unbounded number of matches sharing one `CoreXPool`. -/
inductive MultiMatchStep : MultiMatchState → MultiMatchState → Prop where
  | deposit (s : MultiMatchState) (amount : Std.U64) (p' : CoreXPool)
      (h : plan_pool_deposit s.pool amount = ok (core.result.Result.Ok p')) :
      MultiMatchStep s { s with
        pool := p'
        total_deposited := s.total_deposited + amount.val }
  | withdraw (s : MultiMatchState) (amount pl pr : Std.U64) (p' : CoreXPool)
      (h : plan_pool_withdraw s.pool amount pl pr = ok (core.result.Result.Ok p')) :
      MultiMatchStep s { s with
        pool := p'
        total_withdrawn := s.total_withdrawn + amount.val }
  | daily_rollover (s : MultiMatchState) (w w' : DailyTrancheWindow)
      (tr : Std.U64) (now : Std.I64)
      (hw : s.daily_window = some w)
      (h : plan_daily_tranche_rollover w tr now = ok (core.result.Result.Ok w')) :
      MultiMatchStep s { s with daily_window := some w' }
  | create_xmatch (s : MultiMatchState) (id : ℕ) (p1 : Bool) (stake : Std.U64)
      (fd md now : Std.I64) (m' : CoreXMatch)
      (hfresh : id ∉ s.xmatches.map Prod.fst)
      (h : plan_create_xmatch p1 stake fd md now = ok (core.result.Result.Ok m')) :
      MultiMatchStep s { s with
        xmatches := (id, m') :: s.xmatches
        total_stakes_in := s.total_stakes_in + stake.val }
  | lock_tranche (s : MultiMatchState) (pre post : List (ℕ × CoreXMatch))
      (id : ℕ) (m : CoreXMatch) (tr : Std.U64) (cw : Std.U32)
      (qts : Std.U64) (qage : Std.U32) (now : Std.I64) (is_op : Bool)
      (plan : LockTranchePlan)
      (hsplit : s.xmatches = pre ++ (id, m) :: post)
      (h : plan_lock_tranche m s.pool s.daily_window tr cw qts qage now is_op =
            ok (core.result.Result.Ok plan)) :
      MultiMatchStep s { s with
        pool := plan.pool
        xmatches := pre ++ (id, plan.xmatch) :: post
        daily_window := plan.daily_window
        operator_used_daily := s.operator_used_daily ||
          (is_op && decide (m.fund_deadline.val < now.val + (cw.val : ℤ))) }
  | open_xclaim (s : MultiMatchState) (pre post : List (ℕ × CoreXMatch))
      (id : ℕ) (m m' : CoreXMatch) (cp : CoreCheckpoint) (now : Std.I64)
      (hsplit : s.xmatches = pre ++ (id, m) :: post)
      (h : plan_open_xclaim m s.pool cp now = ok (core.result.Result.Ok m')) :
      MultiMatchStep s { s with xmatches := pre ++ (id, m') :: post }
  | supersede_xclaim (s : MultiMatchState) (pre post : List (ℕ × CoreXMatch))
      (id : ℕ) (m m' : CoreXMatch) (cp : CoreCheckpoint) (now : Std.I64)
      (hsplit : s.xmatches = pre ++ (id, m) :: post)
      (h : plan_supersede_xclaim m cp now = ok (core.result.Result.Ok m')) :
      MultiMatchStep s { s with xmatches := pre ++ (id, m') :: post }
  | counter_equivocation (s : MultiMatchState) (pre post : List (ℕ × CoreXMatch))
      (id : ℕ) (m m' : CoreXMatch) (sa sb : Std.U8) (dd : Bool) (now : Std.I64)
      (hsplit : s.xmatches = pre ++ (id, m) :: post)
      (h : plan_counter_equivocation m sa sb dd now = ok (core.result.Result.Ok m')) :
      MultiMatchStep s { s with xmatches := pre ++ (id, m') :: post }
  | local_equivocation (s : MultiMatchState) (pre post : List (ℕ × CoreXMatch))
      (id : ℕ) (m m' : CoreXMatch) (sa sb : Std.U8) (dd : Bool)
      (hsplit : s.xmatches = pre ++ (id, m) :: post)
      (h : plan_local_equivocation m sa sb dd = ok (core.result.Result.Ok m')) :
      MultiMatchStep s { s with xmatches := pre ++ (id, m') :: post }
  | settle_xmatch (s : MultiMatchState) (pre post : List (ℕ × CoreXMatch))
      (id : ℕ) (m : CoreXMatch) (okind sc : Std.U8) (now : Std.I64)
      (tbps : Std.U16) (tfin : Bool) (pl pr xl xr : Std.U64) (plan : SettleXMatchPlan)
      (hsplit : s.xmatches = pre ++ (id, m) :: post)
      (h : plan_settle_xmatch m s.pool okind sc now tbps tfin pl pr xl xr =
            ok (core.result.Result.Ok plan)) :
      MultiMatchStep s { s with
        pool := plan.pool
        xmatches := pre ++ (id, plan.xmatch) :: post
        total_player_out := s.total_player_out + plan.split.to_player.val
        total_treasury_out := s.total_treasury_out + plan.effective_to_treasury.val
        total_prize_out := s.total_prize_out + plan.effective_to_prize.val
        settled_ids := id :: s.settled_ids }
  | settle_xclaim (s : MultiMatchState) (pre post : List (ℕ × CoreXMatch))
      (id : ℕ) (m : CoreXMatch) (now : Std.I64)
      (tbps : Std.U16) (tfin : Bool) (pl pr xl xr : Std.U64) (plan : SettleXMatchPlan)
      (hsplit : s.xmatches = pre ++ (id, m) :: post)
      (h : plan_settle_xclaim m s.pool now tbps tfin pl pr xl xr =
            ok (core.result.Result.Ok plan)) :
      MultiMatchStep s { s with
        pool := plan.pool
        xmatches := pre ++ (id, plan.xmatch) :: post
        total_player_out := s.total_player_out + plan.split.to_player.val
        total_treasury_out := s.total_treasury_out + plan.effective_to_treasury.val
        total_prize_out := s.total_prize_out + plan.effective_to_prize.val
        settled_ids := id :: s.settled_ids }
  | refund_xmatch (s : MultiMatchState) (pre post : List (ℕ × CoreXMatch))
      (id : ℕ) (m : CoreXMatch) (kind : RefundKindCore) (now : Std.I64)
      (pl pr xl xr : Std.U64) (plan : RefundXMatchPlan)
      (hsplit : s.xmatches = pre ++ (id, m) :: post)
      (h : plan_refund_xmatch m s.pool kind now pl pr xl xr =
            ok (core.result.Result.Ok plan)) :
      MultiMatchStep s { s with
        pool := plan.pool
        xmatches := pre ++ (id, plan.xmatch) :: post
        total_player_out := s.total_player_out + plan.to_player.val
        settled_ids := id :: s.settled_ids }

inductive MultiMatchReachable : MultiMatchState → Prop where
  | init {s} : MultiMatchInit s → MultiMatchReachable s
  | step {s s'} : MultiMatchReachable s → MultiMatchStep s s' → MultiMatchReachable s'

structure MultiMatchInv (s : MultiMatchState) : Prop where
  pool_max_tranche_pos : 0 < s.pool.max_tranche_lamports.val
  pool_skew_pos : 0 < s.pool.skew_margin_secs.val
  pool_window_gt_2skew : 2 * s.pool.skew_margin_secs.val < s.pool.max_claim_window_secs.val
  ids_nodup : (s.xmatches.map Prod.fst).Nodup
  settled_nodup : s.settled_ids.Nodup
  settled_subset : ∀ id, id ∈ s.settled_ids → id ∈ s.xmatches.map Prod.fst
  settled_iff_terminal : ∀ id m, (id, m) ∈ s.xmatches →
    (id ∈ s.settled_ids ↔ isTerminalStatus m.status = true)
  locked_exact : s.pool.locked_lamports.val = sumActiveTranches s.xmatches
  lamport_conservation :
    s.pool.free_lamports.val + s.pool.locked_lamports.val +
      sumActiveStakes s.xmatches + s.total_withdrawn +
      s.total_player_out + s.total_treasury_out + s.total_prize_out =
    s.total_deposited + s.total_stakes_in
  daily_cap_inv : s.operator_used_daily = false →
    ∀ w, s.daily_window = some w → w.locked_in_window.val ≤ w.daily_tranche_cap.val

theorem multiMatchInit_inv {s : MultiMatchState} (hinit : MultiMatchInit s) : MultiMatchInv s := by
  cases hinit with
  | mk max_tranche max_cw skew pool dw hp hdw =>
    obtain ⟨hfree, hlock, _, _, _, hmt, hsk, h2s⟩ :=
      ok_val_of_res_spec (plan_initialize_xpool_spec max_tranche max_cw skew) hp
    refine ⟨hmt, hsk, h2s, List.nodup_nil, List.nodup_nil, ?_, ?_, ?_, ?_, ?_⟩
    · intro _ h; cases h
    · intro _ _ h; cases h
    · simp [hlock, sumActiveTranches]
    · simp [hfree, hlock, sumActiveStakes]
    · intro _ w hw; exact hdw w hw

theorem multiMatchStep_inv {s s' : MultiMatchState}
    (hinv : MultiMatchInv s) (hstep : MultiMatchStep s s') : MultiMatchInv s' := by
  cases hstep with
  | deposit amount p' hp =>
    obtain ⟨_, hfree, hlock, hmt, hmcw, hsk⟩ :=
      ok_val_of_res_spec (plan_pool_deposit_spec s.pool amount) hp
    refine ⟨by rw [hmt]; exact hinv.pool_max_tranche_pos,
      by rw [hsk]; exact hinv.pool_skew_pos,
      by rw [hsk, hmcw]; exact hinv.pool_window_gt_2skew,
      hinv.ids_nodup, hinv.settled_nodup, hinv.settled_subset, hinv.settled_iff_terminal,
      by rw [hlock]; exact hinv.locked_exact, ?_, hinv.daily_cap_inv⟩
    dsimp only; rw [hfree, hlock]; have := hinv.lamport_conservation; omega
  | withdraw amount pl pr p' hp =>
    obtain ⟨hle, _, hfree, hlock, hmt, hmcw, hsk⟩ :=
      ok_val_of_res_spec (plan_pool_withdraw_spec s.pool amount pl pr) hp
    refine ⟨by rw [hmt]; exact hinv.pool_max_tranche_pos,
      by rw [hsk]; exact hinv.pool_skew_pos,
      by rw [hsk, hmcw]; exact hinv.pool_window_gt_2skew,
      hinv.ids_nodup, hinv.settled_nodup, hinv.settled_subset, hinv.settled_iff_terminal,
      by rw [hlock]; exact hinv.locked_exact, ?_, hinv.daily_cap_inv⟩
    dsimp only; rw [hfree, hlock]; have := hinv.lamport_conservation; omega
  | daily_rollover w w' tr now hw hroll =>
    obtain ⟨_, _, _, hle, _, _⟩ :=
      ok_val_of_res_spec (plan_daily_tranche_rollover_spec w tr now) hroll
    refine ⟨hinv.pool_max_tranche_pos, hinv.pool_skew_pos, hinv.pool_window_gt_2skew,
      hinv.ids_nodup, hinv.settled_nodup, hinv.settled_subset, hinv.settled_iff_terminal,
      hinv.locked_exact, hinv.lamport_conservation, ?_⟩
    intro _ w0 hw0; injection hw0 with heq; subst heq; exact hle
  | create_xmatch id p1 stake fd md now m' hfresh hm' =>
    obtain ⟨_, hstake, _, _, _, _, _, _, _, _, _, _, _, _, _, hst⟩ :=
      ok_val_of_res_spec (plan_create_xmatch_spec p1 stake fd md now) hm'
    have hnot_set : id ∉ s.settled_ids := fun hin => hfresh (hinv.settled_subset id hin)
    refine ⟨hinv.pool_max_tranche_pos, hinv.pool_skew_pos, hinv.pool_window_gt_2skew,
      List.nodup_cons.mpr ⟨hfresh, hinv.ids_nodup⟩,
      hinv.settled_nodup, ?_, ?_, ?_, ?_, hinv.daily_cap_inv⟩
    · intro x hx; exact List.mem_cons_of_mem _ (hinv.settled_subset x hx)
    · intro id0 m0 hmem
      simp only [List.mem_cons] at hmem
      rcases hmem with heq | hmem'
      · injection heq with hid hm0; subst hid; subst hm0
        simp [isTerminalStatus, hst, hnot_set]
      · exact hinv.settled_iff_terminal id0 m0 hmem'
    · dsimp only; simp [sumActiveTranches, matchActiveTranche, isActiveLockedStatus, hst]
      exact hinv.locked_exact
    · dsimp only; simp [sumActiveStakes, matchActiveStake, hst, hstake]
      have := hinv.lamport_conservation; omega
  | lock_tranche pre post id m tr cw qts qage now is_op plan hsplit hlock =>
    have hlp := ok_val_of_res_spec
      (plan_lock_tranche_spec m s.pool s.daily_window tr cw qts qage now is_op) hlock
    rcases hlp with ⟨hst_m, _, _, _, _, _, _, _, hst', _, _, _, hstake', _, _, _, _, _, _, _, _, _,
      _, _, _, hpool_lock, hpool_cons, hmt, hmcw, hsk, hnonop, hdw_none, hdw_some, _⟩
    have hnodup_s := hinv.ids_nodup; rw [hsplit] at hnodup_s
    have hmem_m : (id, m) ∈ s.xmatches := by rw [hsplit]; simp
    have hnot_set : id ∉ s.settled_ids := by
      rw [hinv.settled_iff_terminal id m hmem_m]; simp [isTerminalStatus, hst_m]
    have hlock_s := hinv.locked_exact; rw [hsplit, sumActiveTranches_append] at hlock_s
    simp only [sumActiveTranches, matchActiveTranche, isActiveLockedStatus, hst_m,
      Bool.false_eq_true, ↓reduceIte, Nat.zero_add] at hlock_s
    have hcons := hinv.lamport_conservation; rw [hsplit, sumActiveStakes_append] at hcons
    simp only [sumActiveStakes, matchActiveStake, hst_m] at hcons
    refine ⟨by rw [hmt]; exact hinv.pool_max_tranche_pos,
      by rw [hsk]; exact hinv.pool_skew_pos,
      by rw [hsk, hmcw]; exact hinv.pool_window_gt_2skew,
      by dsimp only; rw [list_nodup_map_replace]; exact hnodup_s,
      hinv.settled_nodup, ?_, ?_, ?_, ?_, ?_⟩
    · intro x hx; dsimp only; rw [list_nodup_map_replace, ← hsplit]; exact hinv.settled_subset x hx
    · intro id0 m0 hmem
      rcases mem_replace_iff hnodup_s hmem with ⟨rfl, rfl⟩ | ⟨_, hmem_old⟩
      · simp [isTerminalStatus, hst', hnot_set]
      · rw [← hsplit] at hmem_old; exact hinv.settled_iff_terminal id0 m0 hmem_old
    · dsimp only; rw [sumActiveTranches_append]
      simp only [sumActiveTranches, matchActiveTranche, isActiveLockedStatus, hst', ↓reduceIte]
      omega
    · dsimp only; rw [sumActiveStakes_append]
      simp only [sumActiveStakes, matchActiveStake, hst', hstake']
      omega
    · intro hop w0 hw0
      have hnot_excl : now.val + (cw.val : ℤ) ≤ m.fund_deadline.val := by
        cases h1 : is_op with
        | false => exact (hnonop h1).1
        | true =>
          dsimp only at hop
          rw [h1, Bool.true_and] at hop
          have hdf : decide (m.fund_deadline.val < now.val + (cw.val : ℤ)) = false := by
            cases hd : decide (m.fund_deadline.val < now.val + (cw.val : ℤ)) <;>
              simp_all
          have hnotlt : ¬ (m.fund_deadline.val < now.val + (cw.val : ℤ)) :=
            of_decide_eq_false hdf
          omega
      cases hdw_s : s.daily_window with
      | none => rw [hdw_none hdw_s] at hw0; cases hw0
      | some ws =>
        obtain ⟨w', hw'_eq, _, _, hw'_cap⟩ := hdw_some ws hdw_s
        rw [hw'_eq] at hw0; injection hw0 with heq; subst heq; exact hw'_cap hnot_excl
  | open_xclaim pre post id m m' cp now hsplit hopen =>
    obtain ⟨hst_m, _, _, _, hst', _, _, _, _, _, _, _, _, hstake', htr', _, _, _, _, _, _, _⟩ :=
      ok_val_of_res_spec (plan_open_xclaim_spec m s.pool cp now) hopen
    have hnodup_s := hinv.ids_nodup; rw [hsplit] at hnodup_s
    have hmem_m : (id, m) ∈ s.xmatches := by rw [hsplit]; simp
    have hnot_set : id ∉ s.settled_ids := by
      rw [hinv.settled_iff_terminal id m hmem_m]; simp [isTerminalStatus, hst_m]
    have hlock_s := hinv.locked_exact; rw [hsplit, sumActiveTranches_append] at hlock_s
    simp only [sumActiveTranches, matchActiveTranche, isActiveLockedStatus, hst_m, ↓reduceIte] at hlock_s
    have hcons := hinv.lamport_conservation; rw [hsplit, sumActiveStakes_append] at hcons
    simp only [sumActiveStakes, matchActiveStake, hst_m] at hcons
    refine ⟨hinv.pool_max_tranche_pos, hinv.pool_skew_pos, hinv.pool_window_gt_2skew,
      by dsimp only; rw [list_nodup_map_replace]; exact hnodup_s,
      hinv.settled_nodup, ?_, ?_, ?_, ?_, hinv.daily_cap_inv⟩
    · intro x hx; dsimp only; rw [list_nodup_map_replace, ← hsplit]; exact hinv.settled_subset x hx
    · intro id0 m0 hmem
      rcases mem_replace_iff hnodup_s hmem with ⟨rfl, rfl⟩ | ⟨_, hmem_old⟩
      · simp [isTerminalStatus, hst', hnot_set]
      · rw [← hsplit] at hmem_old; exact hinv.settled_iff_terminal id0 m0 hmem_old
    · dsimp only; rw [sumActiveTranches_append]
      simp only [sumActiveTranches, matchActiveTranche, isActiveLockedStatus, hst', ↓reduceIte, htr']
      exact hlock_s
    · dsimp only; rw [sumActiveStakes_append]
      simp only [sumActiveStakes, matchActiveStake, hst', hstake']; exact hcons
  | supersede_xclaim pre post id m m' cp now hsplit hsup =>
    obtain ⟨hst_m, _, _, _, _, _, hst', _, _, _, _, _, hstake', htr', _, _, _, _, _, _, _⟩ :=
      ok_val_of_res_spec (plan_supersede_xclaim_spec m cp now) hsup
    have hnodup_s := hinv.ids_nodup; rw [hsplit] at hnodup_s
    have hmem_m : (id, m) ∈ s.xmatches := by rw [hsplit]; simp
    have hnot_set : id ∉ s.settled_ids := by
      rw [hinv.settled_iff_terminal id m hmem_m]; simp [isTerminalStatus, hst_m]
    have hlock_s := hinv.locked_exact; rw [hsplit, sumActiveTranches_append] at hlock_s
    simp only [sumActiveTranches, matchActiveTranche, isActiveLockedStatus, hst_m, ↓reduceIte] at hlock_s
    have hcons := hinv.lamport_conservation; rw [hsplit, sumActiveStakes_append] at hcons
    simp only [sumActiveStakes, matchActiveStake, hst_m] at hcons
    refine ⟨hinv.pool_max_tranche_pos, hinv.pool_skew_pos, hinv.pool_window_gt_2skew,
      by dsimp only; rw [list_nodup_map_replace]; exact hnodup_s,
      hinv.settled_nodup, ?_, ?_, ?_, ?_, hinv.daily_cap_inv⟩
    · intro x hx; dsimp only; rw [list_nodup_map_replace, ← hsplit]; exact hinv.settled_subset x hx
    · intro id0 m0 hmem
      rcases mem_replace_iff hnodup_s hmem with ⟨rfl, rfl⟩ | ⟨_, hmem_old⟩
      · simp [isTerminalStatus, hst', hnot_set]
      · rw [← hsplit] at hmem_old; exact hinv.settled_iff_terminal id0 m0 hmem_old
    · dsimp only; rw [sumActiveTranches_append]
      simp only [sumActiveTranches, matchActiveTranche, isActiveLockedStatus, hst', ↓reduceIte, htr']
      exact hlock_s
    · dsimp only; rw [sumActiveStakes_append]
      simp only [sumActiveStakes, matchActiveStake, hst', hstake']; exact hcons
  | counter_equivocation pre post id m m' sa sb dd now hsplit hce =>
    obtain ⟨hact, _, _, _, _, _, hst', _, _, _, _, _, _, _, _, _, _, _, hstake', htr', _, _, _, _, _⟩ :=
      ok_val_of_res_spec (plan_counter_equivocation_spec m sa sb dd now) hce
    have hnodup_s := hinv.ids_nodup; rw [hsplit] at hnodup_s
    have hmem_m : (id, m) ∈ s.xmatches := by rw [hsplit]; simp
    have hnterm : isTerminalStatus m.status = false := by
      cases h : m.status <;> simp [isActiveLockedStatus, h] at hact <;> rfl
    have hnot_set : id ∉ s.settled_ids := by
      rw [hinv.settled_iff_terminal id m hmem_m, hnterm]; decide
    have has_m : matchActiveStake m = m.stake_lamports.val := by
      cases h : m.status <;> simp [isActiveLockedStatus, h] at hact <;> simp [matchActiveStake, h]
    have hlock_s := hinv.locked_exact; rw [hsplit, sumActiveTranches_append] at hlock_s
    simp only [sumActiveTranches, matchActiveTranche, hact, ↓reduceIte] at hlock_s
    have hcons := hinv.lamport_conservation; rw [hsplit, sumActiveStakes_append] at hcons
    simp only [sumActiveStakes, has_m] at hcons
    refine ⟨hinv.pool_max_tranche_pos, hinv.pool_skew_pos, hinv.pool_window_gt_2skew,
      by dsimp only; rw [list_nodup_map_replace]; exact hnodup_s,
      hinv.settled_nodup, ?_, ?_, ?_, ?_, hinv.daily_cap_inv⟩
    · intro x hx; dsimp only; rw [list_nodup_map_replace, ← hsplit]; exact hinv.settled_subset x hx
    · intro id0 m0 hmem
      rcases mem_replace_iff hnodup_s hmem with ⟨rfl, rfl⟩ | ⟨_, hmem_old⟩
      · simp [isTerminalStatus, hst', hnot_set]
      · rw [← hsplit] at hmem_old; exact hinv.settled_iff_terminal id0 m0 hmem_old
    · dsimp only; rw [sumActiveTranches_append]
      simp only [sumActiveTranches, matchActiveTranche, isActiveLockedStatus, hst', ↓reduceIte, htr']
      exact hlock_s
    · dsimp only; rw [sumActiveStakes_append]
      simp only [sumActiveStakes, matchActiveStake, hst', hstake']; exact hcons
  | local_equivocation pre post id m m' sa sb dd hsplit hle =>
    obtain ⟨hact, _, _, _, _, hst', _, _, _, _, _, _, _, _, hstake', htr', _, _, _, _, _⟩ :=
      ok_val_of_res_spec (plan_local_equivocation_spec m sa sb dd) hle
    have hnodup_s := hinv.ids_nodup; rw [hsplit] at hnodup_s
    have hmem_m : (id, m) ∈ s.xmatches := by rw [hsplit]; simp
    have hnterm : isTerminalStatus m.status = false := by
      cases h : m.status <;> simp [isActiveLockedStatus, h] at hact <;> rfl
    have hnot_set : id ∉ s.settled_ids := by
      rw [hinv.settled_iff_terminal id m hmem_m, hnterm]; decide
    have has_m : matchActiveStake m = m.stake_lamports.val := by
      cases h : m.status <;> simp [isActiveLockedStatus, h] at hact <;> simp [matchActiveStake, h]
    have hlock_s := hinv.locked_exact; rw [hsplit, sumActiveTranches_append] at hlock_s
    simp only [sumActiveTranches, matchActiveTranche, hact, ↓reduceIte] at hlock_s
    have hcons := hinv.lamport_conservation; rw [hsplit, sumActiveStakes_append] at hcons
    simp only [sumActiveStakes, has_m] at hcons
    refine ⟨hinv.pool_max_tranche_pos, hinv.pool_skew_pos, hinv.pool_window_gt_2skew,
      by dsimp only; rw [list_nodup_map_replace]; exact hnodup_s,
      hinv.settled_nodup, ?_, ?_, ?_, ?_, hinv.daily_cap_inv⟩
    · intro x hx; dsimp only; rw [list_nodup_map_replace, ← hsplit]; exact hinv.settled_subset x hx
    · intro id0 m0 hmem
      rcases mem_replace_iff hnodup_s hmem with ⟨rfl, rfl⟩ | ⟨_, hmem_old⟩
      · simp [isTerminalStatus, hst', hnot_set]
      · rw [← hsplit] at hmem_old; exact hinv.settled_iff_terminal id0 m0 hmem_old
    · dsimp only; rw [sumActiveTranches_append]
      simp only [sumActiveTranches, matchActiveTranche, isActiveLockedStatus, hst', ↓reduceIte, htr']
      exact hlock_s
    · dsimp only; rw [sumActiveStakes_append]
      simp only [sumActiveStakes, matchActiveStake, hst', hstake']; exact hcons
  | settle_xmatch pre post id m okind sc now tbps tfin pl pr xl xr plan hsplit hset =>
    obtain ⟨hact, _, _, _, hsp⟩ :=
      ok_val_of_res_spec (plan_settle_xmatch_spec m s.pool okind sc now tbps tfin pl pr xl xr) hset
    rcases hsp with ⟨hxm, _, _, hplock, _, hmt, hmcw, hsk, _, _, _, _, _, hpcons, _, _, _, _⟩
    dsimp only at hplock hpcons
    have hnodup_s := hinv.ids_nodup; rw [hsplit] at hnodup_s
    have hmem_m : (id, m) ∈ s.xmatches := by rw [hsplit]; simp
    have hnterm : isTerminalStatus m.status = false := by
      cases h : m.status <;> simp [isActiveLockedStatus, h] at hact <;> rfl
    have hnot_set : id ∉ s.settled_ids := by
      rw [hinv.settled_iff_terminal id m hmem_m, hnterm]; decide
    have has_m : matchActiveStake m = m.stake_lamports.val := by
      cases h : m.status <;> simp [isActiveLockedStatus, h] at hact <;> simp [matchActiveStake, h]
    have hlock_s := hinv.locked_exact; rw [hsplit, sumActiveTranches_append] at hlock_s
    simp only [sumActiveTranches, matchActiveTranche, hact, ↓reduceIte] at hlock_s
    have hcons := hinv.lamport_conservation; rw [hsplit, sumActiveStakes_append] at hcons
    simp only [sumActiveStakes, has_m] at hcons
    refine ⟨by rw [hmt]; exact hinv.pool_max_tranche_pos,
      by rw [hsk]; exact hinv.pool_skew_pos,
      by rw [hsk, hmcw]; exact hinv.pool_window_gt_2skew,
      by dsimp only; rw [list_nodup_map_replace]; exact hnodup_s,
      List.nodup_cons.mpr ⟨hnot_set, hinv.settled_nodup⟩, ?_, ?_, ?_, ?_, hinv.daily_cap_inv⟩
    · intro x hx
      simp only [List.mem_cons] at hx
      rcases hx with rfl | hx'
      · dsimp only; simp [List.map_append]
      · dsimp only; rw [list_nodup_map_replace, ← hsplit]; exact hinv.settled_subset x hx'
    · intro id0 m0 hmem
      rcases mem_replace_iff hnodup_s hmem with ⟨rfl, rfl⟩ | ⟨hne, hmem_old⟩
      · rw [hxm]; simp [isTerminalStatus]
      · rw [← hsplit] at hmem_old
        simp only [List.mem_cons, hne, false_or]
        exact hinv.settled_iff_terminal id0 m0 hmem_old
    · dsimp only; rw [sumActiveTranches_append, hxm]
      simp only [sumActiveTranches, matchActiveTranche, isActiveLockedStatus,
        Bool.false_eq_true, ↓reduceIte, Nat.zero_add]
      omega
    · dsimp only; rw [sumActiveStakes_append, hxm]
      simp only [sumActiveStakes, matchActiveStake, Nat.zero_add]; omega
  | settle_xclaim pre post id m now tbps tfin pl pr xl xr plan hsplit hset =>
    obtain ⟨hst_m, _, _, hsp⟩ :=
      ok_val_of_res_spec (plan_settle_xclaim_spec m s.pool now tbps tfin pl pr xl xr) hset
    rcases hsp with ⟨hxm, _, _, hplock, _, hmt, hmcw, hsk, _, _, _, _, _, hpcons, _, _, _, _⟩
    dsimp only at hplock hpcons
    have hnodup_s := hinv.ids_nodup; rw [hsplit] at hnodup_s
    have hmem_m : (id, m) ∈ s.xmatches := by rw [hsplit]; simp
    have hnot_set : id ∉ s.settled_ids := by
      rw [hinv.settled_iff_terminal id m hmem_m]; simp [isTerminalStatus, hst_m]
    have hlock_s := hinv.locked_exact; rw [hsplit, sumActiveTranches_append] at hlock_s
    simp only [sumActiveTranches, matchActiveTranche, isActiveLockedStatus, hst_m, ↓reduceIte] at hlock_s
    have hcons := hinv.lamport_conservation; rw [hsplit, sumActiveStakes_append] at hcons
    simp only [sumActiveStakes, matchActiveStake, hst_m] at hcons
    refine ⟨by rw [hmt]; exact hinv.pool_max_tranche_pos,
      by rw [hsk]; exact hinv.pool_skew_pos,
      by rw [hsk, hmcw]; exact hinv.pool_window_gt_2skew,
      by dsimp only; rw [list_nodup_map_replace]; exact hnodup_s,
      List.nodup_cons.mpr ⟨hnot_set, hinv.settled_nodup⟩, ?_, ?_, ?_, ?_, hinv.daily_cap_inv⟩
    · intro x hx
      simp only [List.mem_cons] at hx
      rcases hx with rfl | hx'
      · dsimp only; simp [List.map_append]
      · dsimp only; rw [list_nodup_map_replace, ← hsplit]; exact hinv.settled_subset x hx'
    · intro id0 m0 hmem
      rcases mem_replace_iff hnodup_s hmem with ⟨rfl, rfl⟩ | ⟨hne, hmem_old⟩
      · rw [hxm]; simp [isTerminalStatus]
      · rw [← hsplit] at hmem_old
        simp only [List.mem_cons, hne, false_or]
        exact hinv.settled_iff_terminal id0 m0 hmem_old
    · dsimp only; rw [sumActiveTranches_append, hxm]
      simp only [sumActiveTranches, matchActiveTranche, isActiveLockedStatus,
        Bool.false_eq_true, ↓reduceIte, Nat.zero_add]
      omega
    · dsimp only; rw [sumActiveStakes_append, hxm]
      simp only [sumActiveStakes, matchActiveStake, Nat.zero_add]; omega
  | refund_xmatch pre post id m kind now pl pr xl xr plan hsplit href =>
    obtain ⟨htp, _, hnocert, htimeout⟩ :=
      ok_val_of_res_spec (plan_refund_xmatch_spec m s.pool kind now pl pr xl xr) href
    have hnodup_s := hinv.ids_nodup; rw [hsplit] at hnodup_s
    have hmem_m : (id, m) ∈ s.xmatches := by rw [hsplit]; simp
    cases kind with
    | NoCert =>
      obtain ⟨hst_m, _, hxm, hpool, _⟩ := hnocert rfl
      have hnot_set : id ∉ s.settled_ids := by
        rw [hinv.settled_iff_terminal id m hmem_m]; simp [isTerminalStatus, hst_m]
      have hlock_s := hinv.locked_exact; rw [hsplit, sumActiveTranches_append] at hlock_s
      simp only [sumActiveTranches, matchActiveTranche, isActiveLockedStatus, hst_m,
        Bool.false_eq_true, ↓reduceIte, Nat.zero_add] at hlock_s
      have hcons := hinv.lamport_conservation; rw [hsplit, sumActiveStakes_append] at hcons
      simp only [sumActiveStakes, matchActiveStake, hst_m] at hcons
      refine ⟨by rw [hpool]; exact hinv.pool_max_tranche_pos,
        by rw [hpool]; exact hinv.pool_skew_pos,
        by rw [hpool]; exact hinv.pool_window_gt_2skew,
        by dsimp only; rw [list_nodup_map_replace]; exact hnodup_s,
        List.nodup_cons.mpr ⟨hnot_set, hinv.settled_nodup⟩, ?_, ?_, ?_, ?_, hinv.daily_cap_inv⟩
      · intro x hx
        simp only [List.mem_cons] at hx
        rcases hx with rfl | hx'
        · dsimp only; simp [List.map_append]
        · dsimp only; rw [list_nodup_map_replace, ← hsplit]; exact hinv.settled_subset x hx'
      · intro id0 m0 hmem
        rcases mem_replace_iff hnodup_s hmem with ⟨rfl, rfl⟩ | ⟨hne, hmem_old⟩
        · rw [hxm]; simp [isTerminalStatus]
        · rw [← hsplit] at hmem_old
          simp only [List.mem_cons, hne, false_or]
          exact hinv.settled_iff_terminal id0 m0 hmem_old
      · dsimp only; rw [hpool, sumActiveTranches_append, hxm]
        simp only [sumActiveTranches, matchActiveTranche, isActiveLockedStatus,
          Bool.false_eq_true, ↓reduceIte, Nat.zero_add]; exact hlock_s
      · dsimp only; rw [hpool, sumActiveStakes_append, hxm, htp]
        simp only [sumActiveStakes, matchActiveStake, Nat.zero_add]; omega
    | Timeout =>
      obtain ⟨hst_m, _, hxm, _, _, hplock, _, hpcons, hmt, hmcw, hsk⟩ := htimeout rfl
      have hnot_set : id ∉ s.settled_ids := by
        rw [hinv.settled_iff_terminal id m hmem_m]; simp [isTerminalStatus, hst_m]
      have hlock_s := hinv.locked_exact; rw [hsplit, sumActiveTranches_append] at hlock_s
      simp only [sumActiveTranches, matchActiveTranche, isActiveLockedStatus, hst_m, ↓reduceIte] at hlock_s
      have hcons := hinv.lamport_conservation; rw [hsplit, sumActiveStakes_append] at hcons
      simp only [sumActiveStakes, matchActiveStake, hst_m] at hcons
      refine ⟨by rw [hmt]; exact hinv.pool_max_tranche_pos,
        by rw [hsk]; exact hinv.pool_skew_pos,
        by rw [hsk, hmcw]; exact hinv.pool_window_gt_2skew,
        by dsimp only; rw [list_nodup_map_replace]; exact hnodup_s,
        List.nodup_cons.mpr ⟨hnot_set, hinv.settled_nodup⟩, ?_, ?_, ?_, ?_, hinv.daily_cap_inv⟩
      · intro x hx
        simp only [List.mem_cons] at hx
        rcases hx with rfl | hx'
        · dsimp only; simp [List.map_append]
        · dsimp only; rw [list_nodup_map_replace, ← hsplit]; exact hinv.settled_subset x hx'
      · intro id0 m0 hmem
        rcases mem_replace_iff hnodup_s hmem with ⟨rfl, rfl⟩ | ⟨hne, hmem_old⟩
        · rw [hxm]; simp [isTerminalStatus]
        · rw [← hsplit] at hmem_old
          simp only [List.mem_cons, hne, false_or]
          exact hinv.settled_iff_terminal id0 m0 hmem_old
      · dsimp only; rw [sumActiveTranches_append, hxm]
        simp only [sumActiveTranches, matchActiveTranche, isActiveLockedStatus,
          Bool.false_eq_true, ↓reduceIte, Nat.zero_add]; omega
      · dsimp only; rw [sumActiveStakes_append, hxm, htp]
        simp only [sumActiveStakes, matchActiveStake, Nat.zero_add]; omega

theorem multiMatchReachable_inv {s : MultiMatchState} (hr : MultiMatchReachable s) :
    MultiMatchInv s := by
  induction hr with
  | init hi => exact multiMatchInit_inv hi
  | step _ hs ih => exact multiMatchStep_inv ih hs

/-- **Tier 2 Crown Theorem 8 — Concurrent Multi-Match Pool Solvency & Conservation:**
    Across an unbounded number of concurrent matches sharing a SINGLE `CoreXPool`:
    1. `pool.locked_lamports = sumActiveTranches s.xmatches` (exact multi-match backing);
    2. Every individual active match `(id, m)` is fully backed (`m.tranche ≤ pool.locked ≤ pool.free + pool.locked`),
       so no withdrawal or concurrent match can EVER undercollateralize any other locked match;
    3. Global lamport conservation holds exactly across all concurrent matches and pool ops;
    4. No match can EVER settle or refund twice (`s.settled_ids.Nodup`, `id ∈ settled_ids ↔ terminal`);
    5. Daily tranche caps hold across all concurrent matches without operator override. -/
theorem multi_match_pool_solvency {s : MultiMatchState} (hr : MultiMatchReachable s) :
    s.pool.locked_lamports.val = sumActiveTranches s.xmatches ∧
    (∀ id m, (id, m) ∈ s.xmatches → isActiveLockedStatus m.status = true →
      m.tranche_lamports.val ≤ s.pool.locked_lamports.val ∧
      s.pool.locked_lamports.val ≤ s.pool.free_lamports.val + s.pool.locked_lamports.val) ∧
    (s.pool.free_lamports.val + s.pool.locked_lamports.val +
      sumActiveStakes s.xmatches + s.total_withdrawn +
      s.total_player_out + s.total_treasury_out + s.total_prize_out =
      s.total_deposited + s.total_stakes_in) ∧
    s.settled_ids.Nodup ∧
    (∀ id m, (id, m) ∈ s.xmatches → (id ∈ s.settled_ids ↔ isTerminalStatus m.status = true)) ∧
    (s.operator_used_daily = false →
      ∀ w, s.daily_window = some w → w.locked_in_window.val ≤ w.daily_tranche_cap.val) := by
  have hinv := multiMatchReachable_inv hr
  refine ⟨hinv.locked_exact, ?_, hinv.lamport_conservation, hinv.settled_nodup,
    hinv.settled_iff_terminal, hinv.daily_cap_inv⟩
  intro id m hmem hact
  have hle := matchActiveTranche_le_sum hmem
  simp only [matchActiveTranche, hact, ↓reduceIte] at hle
  exact ⟨by rw [hinv.locked_exact]; exact hle, Nat.le_add_left _ _⟩

/-! ### 7C. Two-Leg Cross-Chain Clock-Skew Soundness (`|t_A - t_B| ≤ S`, `2 * S < W`) -/

/-- Synchronized two-leg cross-chain match configuration across chains A and B. -/
structure TwoLegSynced (mA mB : CoreXMatch) (pA pB : CoreXPool)
    (F D : ℤ) (W S : ℕ) : Prop where
  p1_legA : bitIsP1 mA.flags = true
  p2_legB : bitIsP1 mB.flags = false
  skewA : pA.skew_margin_secs.val = S
  skewB : pB.skew_margin_secs.val = S
  skew_pos : 0 < S
  window_gt_2skew : 2 * S < W
  fundA : mA.fund_deadline.val = F
  fundB : mB.fund_deadline.val = F
  matchA : mA.match_deadline.val = D
  matchB : mB.match_deadline.val = D
  cwA : mA.claim_window_secs.val = W
  cwB : mB.claim_window_secs.val = W
  cweA : mA.claim_window_end.val = D + 8 * (W : ℤ)
  cweB : mB.claim_window_end.val = D + 8 * (W : ℤ)
  maxCwA : W ≤ pA.max_claim_window_secs.val
  maxCwB : W ≤ pB.max_claim_window_secs.val

/-- **Tier 2 Crown Theorem 9 — No Cross-Chain Split-Brain Settlement vs. Mutation:**
    Under bounded clock skew `|t_A - t_B| ≤ S` with `2 * S < W`:
    whenever an un-equivocated `plan_settle_xclaim` succeeds on Leg A at `t_A`,
    Leg B's clock strictly satisfies `D + 7 * W < t_B`, so EVERY dispute-window mutation
    on Leg B (`plan_open_xclaim`, `plan_supersede_xclaim`, `plan_counter_equivocation`,
    and any non-`LoseAll` `plan_settle_xmatch`) is STRICTLY CLOSED! -/
theorem two_leg_no_split_brain_settlement_vs_mutation
    {mA mB : CoreXMatch} {pA pB : CoreXPool} {F D : ℤ} {W S : ℕ}
    (hsync : TwoLegSynced mA mB pA pB F D W S)
    {tA tB : Std.I64}
    (hskew : tA.val - tB.val ≤ (S : ℤ) ∧ tB.val - tA.val ≤ (S : ℤ))
    (hno_imm : ¬ (mA.local_equivocated = true ∧ mA.counter_equivocated = false))
    {tbps : Std.U16} {tfin : Bool} {pl pr xl xr : Std.U64} {planA : SettleXMatchPlan}
    (hsetA : plan_settle_xclaim mA pA tA tbps tfin pl pr xl xr = ok (core.result.Result.Ok planA)) :
    D + 7 * (W : ℤ) < tB.val ∧
    (∀ cp mB', plan_open_xclaim mB pB cp tB ≠ ok (core.result.Result.Ok mB')) ∧
    (∀ cp mB', plan_supersede_xclaim mB cp tB ≠ ok (core.result.Result.Ok mB')) ∧
    (∀ sa sb dd mB', plan_counter_equivocation mB sa sb dd tB ≠ ok (core.result.Result.Ok mB')) ∧
    (∀ okind sc tbpsB tfinB plB prB xlB xrB planB,
      plan_settle_xmatch mB pB okind sc tB tbpsB tfinB plB prB xlB xrB =
        ok (core.result.Result.Ok planB) →
      isLoseAllBool planB.outcome (bitIsP1 mB.flags) = true) := by
  have hA := ok_val_of_res_spec (plan_settle_xclaim_spec mA pA tA tbps tfin pl pr xl xr) hsetA
  have htA : mA.claim_window_end.val < tA.val := by
    rcases hA.2.2.1 with himm | hgt
    · exact False.elim (hno_imm himm)
    · exact hgt
  have htB : D + 7 * (W : ℤ) < tB.val := by
    have := hsync.cweA; have := hsync.window_gt_2skew; omega
  have hdispB : min (mB.claim_window_end.val - (mB.claim_window_secs.val : ℤ))
                    (mB.match_deadline.val + 7 * (mB.claim_window_secs.val : ℤ)) = D + 7 * (W : ℤ) := by
    rw [hsync.cweB, hsync.cwB, hsync.matchB]; omega
  refine ⟨htB, ?_, ?_, ?_, ?_⟩
  · intro cp mB' h
    have hle := (ok_val_of_res_spec (plan_open_xclaim_spec mB pB cp tB) h).2.2.2.1
    rw [hdispB] at hle; omega
  · intro cp mB' h
    have hle := (ok_val_of_res_spec (plan_supersede_xclaim_spec mB cp tB) h).2.2.2.2.2.1
    rw [hdispB] at hle; omega
  · intro sa sb dd mB' h
    have hle := (ok_val_of_res_spec (plan_counter_equivocation_spec mB sa sb dd tB) h).2.2.1
    rw [hdispB] at hle; omega
  · intro okind sc tbpsB tfinB plB prB xlB xrB planB h
    have hsetB := ok_val_of_res_spec
      (plan_settle_xmatch_spec mB pB okind sc tB tbpsB tfinB plB prB xlB xrB) h
    cases hlos : isLoseAllBool planB.outcome (bitIsP1 mB.flags) with
    | true => rfl
    | false =>
      have hle := hsetB.2.2.2.1 hlos
      rw [hsync.cweB, hsync.cwB, hsync.matchB] at hle; omega

/-- **Tier 2 Crown Theorem 10 — Two-Leg Late-Mirror Rebuttal Margin Under Clock Skew:**
    If a non-terminal (`k ≤ 3`) late-mirror `LoseAll` claim is opened on Leg A at `t_A`,
    then at ANY skew-compatible clock `t_B` on Leg B (`|t_A - t_B| ≤ S`):
    1. `t_B` lies strictly inside the rebuttal window with margin `D + 6 * W - t_B > S > 0`;
    2. Un-equivocated `plan_settle_xclaim` on Leg A remains blocked for `≥ 3 * W > 6 * S` seconds. -/
theorem two_leg_late_mirror_rebuttal_margin
    {mA mB mA' : CoreXMatch} {pA pB : CoreXPool} {F D : ℤ} {W S : ℕ}
    (hsync : TwoLegSynced mA mB pA pB F D W S)
    {tA tB : Std.I64}
    (hskew : tA.val - tB.val ≤ (S : ℤ) ∧ tB.val - tA.val ≤ (S : ℤ))
    (hnot_late_before : bitLateMirror mA.flags = false)
    {cp : CoreCheckpoint} (hk : cp.step_count.val ≤ 3)
    (hopen : plan_open_xclaim mA pA cp tA = ok (core.result.Result.Ok mA'))
    (hlate_after : bitLateMirror mA'.flags = true) :
    tA.val ≤ D + 5 * (W : ℤ) ∧
    (S : ℤ) < (D + 6 * (W : ℤ)) - tB.val ∧
    6 * (S : ℤ) < mA'.claim_window_end.val - tA.val := by
  obtain ⟨_, _, _, _, _, _, _, _, _, _, _, _, hlate_new, _, _, _, _, _, hcwe', _, _, _⟩ :=
    ok_val_of_res_spec (plan_open_xclaim_spec mA pA cp tA) hopen
  have hbound := (hlate_new hnot_late_before hlate_after).2.2
  rw [hsync.matchA, hsync.cwA, hsync.cweA] at hbound
  have hk_mul : ((cp.step_count.val : ℤ) + 2) * (W : ℤ) ≤ 5 * (W : ℤ) := by nlinarith
  have htA : tA.val ≤ D + 5 * (W : ℤ) := by omega
  have h2s := hsync.window_gt_2skew
  have hcweA := hsync.cweA
  exact ⟨htA, by omega, by rw [hcwe', hcweA]; omega⟩

/-- **Tier 2 Crown Theorem 11 — Two-Leg Watchtower Rebuttal Mirror Margin:**
    If an honest rebuttal executes on Leg B at `t_B ≤ D + 6 * W`, then at ANY skew-compatible
    clock `t_A` on Leg A (`|t_A - t_B| ≤ S`), `t_A` lies strictly before Leg A's dispute close
    `D + 7 * W` with strictly positive watchtower mirror margin `> W - S > S > 0`! -/
theorem two_leg_rebuttal_watchtower_mirror_margin
    {mA mB : CoreXMatch} {pA pB : CoreXPool} {F D : ℤ} {W S : ℕ}
    (hsync : TwoLegSynced mA mB pA pB F D W S)
    {tA tB : Std.I64}
    (hskew : tA.val - tB.val ≤ (S : ℤ) ∧ tB.val - tA.val ≤ (S : ℤ))
    (htB : tB.val ≤ D + 6 * (W : ℤ)) :
    tA.val < D + 7 * (W : ℤ) ∧
    (S : ℤ) < (D + 7 * (W : ℤ)) - tA.val := by
  have := hsync.window_gt_2skew
  omega

/-- **Tier 2 Crown Theorem 12 — Two-Leg Counter-Equivocation Mirror Margin:**
    If `plan_counter_equivocation` succeeds on Leg A at `t_A`, then at ANY skew-compatible
    clock `t_B` on Leg B (`|t_A - t_B| ≤ S`), `t_B` lies strictly before Leg B's
    `claim_window_end = D + 8 * W` with strictly positive margin `> W - S > S > 0` for
    submitting `plan_local_equivocation` on Leg B before `plan_settle_xclaim` can open! -/
theorem two_leg_counter_equivocation_mirror_margin
    {mA mB mA' : CoreXMatch} {pA pB : CoreXPool} {F D : ℤ} {W S : ℕ}
    (hsync : TwoLegSynced mA mB pA pB F D W S)
    {tA tB : Std.I64}
    (hskew : tA.val - tB.val ≤ (S : ℤ) ∧ tB.val - tA.val ≤ (S : ℤ))
    {sa sb : Std.U8} {dd : Bool}
    (hceA : plan_counter_equivocation mA sa sb dd tA = ok (core.result.Result.Ok mA')) :
    tA.val ≤ D + 7 * (W : ℤ) ∧
    tB.val < mB.claim_window_end.val ∧
    (S : ℤ) < mB.claim_window_end.val - tB.val := by
  have hle := (ok_val_of_res_spec (plan_counter_equivocation_spec mA sa sb dd tA) hceA).2.2.1
  rw [hsync.cweA, hsync.cwA, hsync.matchA] at hle
  have htA : tA.val ≤ D + 7 * (W : ℤ) := by omega
  have hcweB := hsync.cweB
  have h2s := hsync.window_gt_2skew
  exact ⟨htA, by omega, by omega⟩

/-- **Tier 2 Crown Theorem 13 — Two-Leg Lock vs. `RefundKindCore.NoCert` Separation:**
    Under bounded clock skew `|t_A - t_B| ≤ S`:
    1. If ANY `plan_lock_tranche` (operator or non-operator) succeeds on Leg A at `t_A`, then
       `t_B ≤ F + S < F + 2 * S`, so `plan_refund_xmatch ... NoCert` CANNOT succeed on Leg B;
    2. If a non-operator `plan_lock_tranche` succeeds on Leg A at `t_A`, then `t_B ≤ F - S < F`,
       leaving a strictly positive operator-exclusive mirror-lock grace window `≥ S > 0` on Leg B! -/
theorem two_leg_lock_vs_refund_nocert_separation
    {mA mB : CoreXMatch} {pA pB : CoreXPool} {F D : ℤ} {W S : ℕ}
    (hsync : TwoLegSynced mA mB pA pB F D W S)
    {tA tB : Std.I64}
    (hskew : tA.val - tB.val ≤ (S : ℤ) ∧ tB.val - tA.val ≤ (S : ℤ))
    {dwA : Option DailyTrancheWindow} {tr : Std.U64} {cw : Std.U32}
    {qts : Std.U64} {qage : Std.U32} {is_op : Bool} {planA : LockTranchePlan}
    (hlockA : plan_lock_tranche mA pA dwA tr cw qts qage tA is_op = ok (core.result.Result.Ok planA)) :
    tB.val < F + 2 * (S : ℤ) ∧
    (∀ pl pr xl xr planB,
      plan_refund_xmatch mB pB RefundKindCore.NoCert tB pl pr xl xr ≠
        ok (core.result.Result.Ok planB)) ∧
    (is_op = false → tB.val + (S : ℤ) ≤ F) := by
  have hlp := ok_val_of_res_spec
    (plan_lock_tranche_spec mA pA dwA tr cw qts qage tA is_op) hlockA
  have htA_le : tA.val ≤ F := by have := hlp.2.2.1; rw [hsync.fundA] at this; exact this
  have hsp := hsync.skew_pos
  refine ⟨by omega, ?_, ?_⟩
  · intro pl pr xl xr planB href
    have hgt := ((ok_val_of_res_spec
      (plan_refund_xmatch_spec mB pB RefundKindCore.NoCert tB pl pr xl xr) href).2.2.1 rfl).2.1
    rw [hsync.fundB, hsync.skewB] at hgt; omega
  · intro hno
    have hlim := (hlp.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.1 hno).1
    have hcw_gt := hlp.2.2.2.2.2.2.1
    rw [hsync.fundA] at hlim
    rw [hsync.skewA] at hcw_gt
    omega

/-- **Tier 2 Crown Theorem 14 — Two-Leg Timeout Refund Separation:**
    If `plan_refund_xmatch ... RefundKindCore.Timeout` succeeds on Leg A at `t_A`, then
    at ANY skew-compatible clock `t_B` on Leg B (`|t_A - t_B| ≤ S`), we have
    `D + 8 * W + S < t_B`, so timeout refund NEVER overlaps any dispute or pre-settlement
    window on Leg B (`plan_open_xclaim`, `plan_supersede_xclaim`, `plan_counter_equivocation`
    are all strictly closed on Leg B)! -/
theorem two_leg_timeout_refund_separation
    {mA mB : CoreXMatch} {pA pB : CoreXPool} {F D : ℤ} {W S : ℕ}
    (hsync : TwoLegSynced mA mB pA pB F D W S)
    {tA tB : Std.I64}
    (hskew : tA.val - tB.val ≤ (S : ℤ) ∧ tB.val - tA.val ≤ (S : ℤ))
    {pl pr xl xr : Std.U64} {planA : RefundXMatchPlan}
    (hrefA : plan_refund_xmatch mA pA RefundKindCore.Timeout tA pl pr xl xr =
      ok (core.result.Result.Ok planA)) :
    D + 8 * (W : ℤ) + (S : ℤ) < tB.val ∧
    (∀ cp mB', plan_open_xclaim mB pB cp tB ≠ ok (core.result.Result.Ok mB')) ∧
    (∀ cp mB', plan_supersede_xclaim mB cp tB ≠ ok (core.result.Result.Ok mB')) ∧
    (∀ sa sb dd mB', plan_counter_equivocation mB sa sb dd tB ≠ ok (core.result.Result.Ok mB')) := by
  have hgt := ((ok_val_of_res_spec
    (plan_refund_xmatch_spec mA pA RefundKindCore.Timeout tA pl pr xl xr) hrefA).2.2.2 rfl).2.1
  rw [hsync.cweA, hsync.skewA] at hgt
  have htA : D + 8 * (W : ℤ) + 2 * (S : ℤ) < tA.val := by omega
  have htB : D + 8 * (W : ℤ) + (S : ℤ) < tB.val := by omega
  have hdispB : min (mB.claim_window_end.val - (mB.claim_window_secs.val : ℤ))
                    (mB.match_deadline.val + 7 * (mB.claim_window_secs.val : ℤ)) = D + 7 * (W : ℤ) := by
    rw [hsync.cweB, hsync.cwB, hsync.matchB]; omega
  refine ⟨htB, ?_, ?_, ?_⟩
  · intro cp mB' h
    have hle := (ok_val_of_res_spec (plan_open_xclaim_spec mB pB cp tB) h).2.2.2.1
    rw [hdispB] at hle; omega
  · intro cp mB' h
    have hle := (ok_val_of_res_spec (plan_supersede_xclaim_spec mB cp tB) h).2.2.2.2.2.1
    rw [hdispB] at hle; omega
  · intro sa sb dd mB' h
    have hle := (ok_val_of_res_spec (plan_counter_equivocation_spec mB sa sb dd tB) h).2.2.1
    rw [hdispB] at hle; omega

private theorem plan_execute_settlement_split_gen
    (next_match : CoreXMatch) (pool : CoreXPool) (outcome : XOutcomeCore)
    (treasury_split_bps : Std.U16) (tournament_finalized : Bool)
    (pool_lamports pool_rent_floor xmatch_lamports xmatch_rent_floor : Std.U64)
    (Q : XLegSplitCore → Prop)
    (hQ : compute_xleg_payoff outcome (bitIsP1 next_match.flags)
      next_match.stake_lamports next_match.tranche_lamports treasury_split_bps ⦃ resPost Q ⦄) :
    plan_execute_settlement next_match pool outcome treasury_split_bps tournament_finalized
      pool_lamports pool_rent_floor xmatch_lamports xmatch_rent_floor
      ⦃ resPost fun plan => Q plan.split ⦄ := by
  unfold plan_execute_settlement
  rw [flag_is_p1_spec]
  simp only [bind_ok]
  step_res hQ
  intro split hsplit
  simp only [lift, bind_ok]
  step_ok_or (u64_checked_sub_opt pool.locked_lamports next_match.tranche_lamports)
  intro nl _
  step_ok_or (u64_checked_add_opt split.tranche_released split.to_pool_reimburse)
  intro b2f _
  step_ok_or (u64_checked_add_opt pool.free_lamports b2f)
  intro nf _
  step_res (route_xleg_prize_for_tournament_spec split.to_treasury split.to_prize tournament_finalized)
  intro ⟨et, ep⟩ _
  step_ok_or (u64_checked_sub_opt next_match.tranche_lamports split.tranche_released)
  intro tc _
  step_ok_or (u64_checked_sub_opt split.to_player tc)
  intro fmp _
  step_ok_or (u64_checked_add_opt et split.to_pool_reimburse)
  intro fm1 _
  step_ok_or (u64_checked_add_opt fm1 ep)
  intro fm2 _
  step_ok_or (u64_checked_add_opt fm2 fmp)
  intro fmt _
  by_cases hne : fmt != next_match.stake_lamports
  · simp [hne]
  · simp only [hne, Bool.false_eq_true, ↓reduceIte]
    by_cases hpr : core.num.U64.saturating_sub pool_lamports tc < pool_rent_floor
    · simp [hpr]
    · simp only [hpr, ↓reduceIte]
      by_cases hmr : core.num.U64.saturating_sub xmatch_lamports fmt < xmatch_rent_floor
      · simp [hmr]
      · simp only [hmr, ↓reduceIte, outcome_local_won_spec, bind_ok]; open_res
        exact hsplit

/-- Helper: every `plan_execute_settlement` plan embeds the exact `compute_xleg_payoff` split. -/
theorem plan_execute_settlement_split_spec
    (next_match : CoreXMatch) (pool : CoreXPool) (outcome : XOutcomeCore)
    (treasury_split_bps : Std.U16) (tournament_finalized : Bool)
    (pool_lamports pool_rent_floor xmatch_lamports xmatch_rent_floor : Std.U64) :
    plan_execute_settlement next_match pool outcome treasury_split_bps tournament_finalized
      pool_lamports pool_rent_floor xmatch_lamports xmatch_rent_floor
      ⦃ resPost fun plan =>
        compute_xleg_payoff outcome (bitIsP1 next_match.flags)
          next_match.stake_lamports next_match.tranche_lamports treasury_split_bps =
        ok (core.result.Result.Ok plan.split) ⦄ := by
  refine plan_execute_settlement_split_gen next_match pool outcome treasury_split_bps
    tournament_finalized pool_lamports pool_rent_floor xmatch_lamports xmatch_rent_floor
    (fun s => compute_xleg_payoff outcome (bitIsP1 next_match.flags)
      next_match.stake_lamports next_match.tranche_lamports treasury_split_bps =
      ok (core.result.Result.Ok s)) ?_
  rcases spec_iff_exists_ok.mp (compute_xleg_payoff_spec outcome (bitIsP1 next_match.flags)
    next_match.stake_lamports next_match.tranche_lamports treasury_split_bps) with ⟨r, hr, _⟩
  refine spec_iff_exists_ok.mpr ⟨r, hr, ?_⟩
  cases r with
  | Err _ => trivial
  | Ok _ => exact hr

private theorem two_leg_float_arith
    {fA lA tA rA bA fA' lA' fB lB tB rB bB fB' lB' : ℕ}
    (hleA : tA ≤ lA) (hlockA : lA' = lA - tA) (hfreeA : fA' = fA + rA + bA) (hrelA : rA ≤ tA)
    (hleB : tB ≤ lB) (hlockB : lB' = lB - tB) (hfreeB : fB' = fB + rB + bB) (hrelB : rB ≤ tB)
    (hineq : (tA - rA) + (tB - rB) ≤ bA + bB) :
    (fA + lA) + (fB + lB) ≤ (fA' + lA') + (fB' + lB') ∧
    ((tA - rA) + (tB - rB) = bA + bB →
      (fA' + lA') + (fB' + lB') = (fA + lA) + (fB + lB)) := by
  exact ⟨by omega, fun heq => by omega⟩

/-- **Tier 2 Crown Theorem 15 — Two-Leg Cross-Chain Combined Pool Float Neutrality:**
    When opposite cross-chain legs (`bitIsP1 mA.flags = true`, `bitIsP1 mB.flags = false`)
    execute settlement on the SAME terminal outcome `o` with each leg's locked tranche
    bounded by the opposite leg's player stake (`mA.tranche ≤ mB.stake ∧ mB.tranche ≤ mA.stake`),
    the combined cross-chain operator pool liquidity `(free + locked)` across Chain A + Chain B
    NEVER decreases — and is EXACTLY conserved when `mA.tranche = mB.stake ∧ mB.tranche = mA.stake`! -/
theorem two_leg_settlement_pool_float_neutrality
    (mA mB : CoreXMatch) (pA pB : CoreXPool) (o : XOutcomeCore)
    (bpsA bpsB : Std.U16) (tfinA tfinB : Bool)
    (plA prA xlA xrA plB prB xlB xrB : Std.U64)
    {planA planB : SettleXMatchPlan}
    (hp1A : bitIsP1 mA.flags = true) (hp2B : bitIsP1 mB.flags = false)
    (hb1 : mA.tranche_lamports.val ≤ mB.stake_lamports.val)
    (hb2 : mB.tranche_lamports.val ≤ mA.stake_lamports.val)
    (hA : plan_execute_settlement mA pA o bpsA tfinA plA prA xlA xrA =
          ok (core.result.Result.Ok planA))
    (hB : plan_execute_settlement mB pB o bpsB tfinB plB prB xlB xrB =
          ok (core.result.Result.Ok planB)) :
    (pA.free_lamports.val + pA.locked_lamports.val) +
      (pB.free_lamports.val + pB.locked_lamports.val) ≤
    (planA.pool.free_lamports.val + planA.pool.locked_lamports.val) +
      (planB.pool.free_lamports.val + planB.pool.locked_lamports.val) ∧
    (mA.tranche_lamports.val = mB.stake_lamports.val →
     mB.tranche_lamports.val = mA.stake_lamports.val →
      (planA.pool.free_lamports.val + planA.pool.locked_lamports.val) +
        (planB.pool.free_lamports.val + planB.pool.locked_lamports.val) =
      (pA.free_lamports.val + pA.locked_lamports.val) +
        (pB.free_lamports.val + pB.locked_lamports.val)) := by
  have hsA := ok_val_of_res_spec (plan_execute_settlement_spec mA pA o bpsA tfinA plA prA xlA xrA) hA
  have hsB := ok_val_of_res_spec (plan_execute_settlement_spec mB pB o bpsB tfinB plB prB xlB xrB) hB
  have hspA := ok_val_of_res_spec (plan_execute_settlement_split_spec mA pA o bpsA tfinA plA prA xlA xrA) hA
  have hspB := ok_val_of_res_spec (plan_execute_settlement_split_spec mB pB o bpsB tfinB plB prB xlB xrB) hB
  rw [hp1A] at hspA
  rw [hp2B] at hspB
  have hfn := compute_xleg_payoff_two_leg_float_neutral o
    mA.stake_lamports mA.tranche_lamports mB.stake_lamports mB.tranche_lamports
    bpsA bpsB hspA hspB hb1 hb2
  rcases hsA with ⟨_, _, hleA, hlockA, hfreeA, _, _, _, _, hrelA, _, _, _, _, _, _, _, _⟩
  rcases hsB with ⟨_, _, hleB, hlockB, hfreeB, _, _, _, _, hrelB, _, _, _, _, _, _, _, _⟩
  have hres := two_leg_float_arith hleA hlockA hfreeA hrelA hleB hlockB hfreeB hrelB hfn.1
  exact ⟨hres.1, fun heq1 heq2 => hres.2 (hfn.2 heq1 heq2)⟩

end XchainCoreSoundness
