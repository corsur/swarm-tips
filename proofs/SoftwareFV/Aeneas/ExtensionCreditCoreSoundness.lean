/-
Copyright (c) 2026 Swarm Tips Research. All rights reserved.

End-to-end formal verification of the Aeneas-extracted `extension-credit-core`
crate (`ExtensionCreditCore.lean`, extracted from `crates/extension-credit-core/src/lib.rs`).

## Verified Properties
### Tier 1 — Complete Specifications & Single-Step Conservation (all 13 functions)
- `advance_state_from_live`, `outstanding_lamports`
- `validate_backing_extension`, `plan_open_advance_flows`, `plan_open_advance`
- `plan_recoup`: exact waterfall conservation, backer-first priority,
  non-over-recoupment, rent-floor preservation, anti-bricking on `Recouped` vaults
- `plan_mark_default`: exact conservation, strict under-recoupment, `SOL-02`/`LOW-03`
  rejection of covered vaults, zero-to-recipient guarantee, caller/recipient auth
- `plan_close_advance`, `plan_sweep_closed_advance`
- `effective_rent_floor`: `max(pinned, live)` rent-drop & rent-increase safety
- `classify_delivery`, `can_sweep_surplus_on_close`: exact deadlock-breaking
  characterization (`F-P0-04`/`S03-P0-01`)
- `is_default_mature`: exact 24h (`86,400s`) maturity check, overflow safety,
  same-block smear protection, and monotonicity in `now`

### Tier 2 — Multi-Step Inductive Solvency & Lifecycle Safety (`ReflTransGen`)
- Defines `VaultTraceState`, `VaultInit` (via `plan_open_advance`), and the
  inductive transition relation `ExtensionCreditStep` covering all operations:
  `deposit`, `recoup`, `close`, `mark_default` (maturity-gated), and `sweep_closed`.
- Proves for EVERY reachable state across arbitrarily many steps:
  1. Exact global lamport conservation (`pinned_rent_floor + total_deposited = vault_balance + total_to_backer + total_rent_to_backer + total_to_recipient`),
  2. Exact principal-recoupment accounting (`total_to_backer = core.recouped_lamports`),
  3. Non-over-recoupment (`recouped_lamports ≤ principal_lamports`),
  4. Rent-floor safety / SIMD-0194 rent-drop immunity (`pinned_rent_floor ≤ vault_balance` while live; `pinned_rent_floor ≤ total_rent_to_backer` once terminal),
  5. Backer-first waterfall across whole lifecycle (`status = Active → total_to_recipient = 0`),
  6. Terminal-state immutability (`Closed`/`Defaulted` core states are permanent),
  7. Recouped-never-defaults (`Recouped` can only stay `Recouped` or transition to `Closed`),
  8. Monotonic cumulative accounting and late-payout sweep liveness.

Zero `sorry`, zero `admit`, zero custom axioms, zero `native_decide`.
-/
import Aeneas
import ExtensionCreditCore
import Mathlib.Logic.Relation

open Aeneas Aeneas.Std Result ControlFlow Error
open extension_credit_core

namespace ExtensionCreditCoreSoundness

/-! ## 1. Scalar, Checked-Op, Saturating-Op, and Result Helpers -/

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

theorem ok_inj {α : Type _} {a b : α} (h : (ok a : Result α) = ok b) : a = b :=
  ((WP.spec_ok a).mp (h ▸ (WP.spec_ok b).mpr rfl)).symm

private theorem from_residual_same {T E : Type _} (e : E) :
    core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
      T (core.convert.FromSame E) (.Err e) = ok (.Err e) := by
  simp [core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual]

private theorem u64_max_val : U64.max = 2 ^ 64 - 1 := by
  simp [U64.max, U64.numBits]

private theorem u64_val_lt (x : Std.U64) : x.val < 2 ^ 64 := by
  have hx := x.hBounds
  simp only [UScalarTy.numBits] at hx
  exact hx

private theorem u64_val_le_max (x : Std.U64) : x.val ≤ 2 ^ 64 - 1 := by
  have := u64_val_lt x; omega

private theorem i64_min_val : I64.min = -(2 ^ 63 : ℤ) := by
  simp [I64.min, I64.numBits]

private theorem i64_max_val : I64.max = (2 ^ 63 - 1 : ℤ) := by
  simp [I64.max, I64.numBits]

private theorem i64_val_bounds (x : Std.I64) :
    -(2 ^ 63 : ℤ) ≤ x.val ∧ x.val ≤ (2 ^ 63 - 1 : ℤ) := by
  have hx := x.hBounds
  simp only [IScalarTy.numBits] at hx
  omega

private theorem u64_saturating_sub_val (a b : Std.U64) :
    (core.num.U64.saturating_sub a b).val = a.val - b.val := by
  change (BitVec.ofNat 64 (Max.max 0 (a.val - b.val))).toNat = a.val - b.val
  rw [BitVec.toNat_ofNat]
  have ha := u64_val_lt a
  have hsub : Max.max 0 (a.val - b.val) = a.val - b.val := by omega
  rw [hsub]
  exact Nat.mod_eq_of_lt (by omega)

private theorem u64_saturating_add_val (a b : Std.U64) :
    (core.num.U64.saturating_add a b).val = min (2 ^ 64 - 1) (a.val + b.val) := by
  change (BitVec.ofNat 64 (Min.min (UScalar.max .U64) (a.val + b.val))).toNat =
    min (2 ^ 64 - 1) (a.val + b.val)
  rw [UScalar.max_UScalarTy_U64_eq, u64_max_val, BitVec.toNat_ofNat]
  exact Nat.mod_eq_of_lt (by omega)

private theorem u64_checked_sub_some {a b : Std.U64} (h : b.val ≤ a.val) :
    ∃ z, U64.checked_sub a b = some z ∧ z.val = a.val - b.val := by
  have hs := U64.checked_sub_bv_spec a b
  cases hc : U64.checked_sub a b with
  | none => rw [hc] at hs; omega
  | some z => rw [hc] at hs; exact ⟨z, rfl, hs.2.1⟩

private theorem u64_checked_sub_none {a b : Std.U64} (h : a.val < b.val) :
    U64.checked_sub a b = none := by
  have hs := U64.checked_sub_bv_spec a b
  cases hc : U64.checked_sub a b with
  | none => rfl
  | some z => rw [hc] at hs; omega

private theorem u64_checked_add_some {a b : Std.U64} (h : a.val + b.val ≤ 2 ^ 64 - 1) :
    ∃ z, U64.checked_add a b = some z ∧ z.val = a.val + b.val := by
  have hs := U64.checked_add_bv_spec a b
  have hm := u64_max_val
  cases hc : U64.checked_add a b with
  | none => rw [hc] at hs; omega
  | some z => rw [hc] at hs; exact ⟨z, rfl, hs.2.1⟩

private theorem min_advance_val : MIN_ADVANCE_LAMPORTS.val = 1000000 := by
  unfold MIN_ADVANCE_LAMPORTS; decide

private theorem min_maturity_val : MIN_DEFAULT_MATURITY_SECS.val = 86400 := by
  unfold MIN_DEFAULT_MATURITY_SECS; decide

/-! ## 2. Tier 1 Specifications for All 13 Functions -/

/-- Exact specification of `advance_state_from_live`. -/
theorem advance_state_from_live_spec
    (principal recouped : Std.U64) (opened_at : Std.I64) :
    advance_state_from_live principal recouped opened_at ⦃ s =>
      s.principal_lamports = principal ∧
      s.recouped_lamports = recouped ∧
      s.opened_at = opened_at ∧
      s.status = (if recouped = principal then AdvanceStatusCore.Recouped else AdvanceStatusCore.Active) ⦄ := by
  unfold advance_state_from_live
  by_cases h : recouped = principal <;> simp [h]

/-- Exact biconditional specification of `outstanding_lamports`. -/
theorem outstanding_lamports_spec (state : CoreAdvanceState) :
    outstanding_lamports state ⦃ r =>
      match r with
      | .Ok out =>
          state.recouped_lamports.val ≤ state.principal_lamports.val ∧
          out.val = state.principal_lamports.val - state.recouped_lamports.val
      | .Err e =>
          e = ExtensionCreditCoreError.ArithmeticOverflow ∧
          state.principal_lamports.val < state.recouped_lamports.val ⦄ := by
  unfold outstanding_lamports
  simp only [lift, bind_ok]
  by_cases hlt : state.principal_lamports.val < state.recouped_lamports.val
  · rw [u64_checked_sub_none hlt]
    simp only [core.option.Option.ok_or_none, WP.spec_ok]
    exact ⟨trivial, hlt⟩
  · rcases u64_checked_sub_some (a := state.principal_lamports) (b := state.recouped_lamports) (by omega) with
      ⟨out, hout_eq, hout_val⟩
    rw [hout_eq]
    simp only [core.option.Option.ok_or_some, WP.spec_ok]
    exact ⟨by omega, hout_val⟩

/-- Complete biconditional specification of `validate_backing_extension`. -/
theorem validate_backing_extension_spec
    (extender_matches_backer recipient_matches is_unbonding : Bool)
    (bond_lamports min_bond_lamports : Std.U64) :
    validate_backing_extension extender_matches_backer recipient_matches
      is_unbonding bond_lamports min_bond_lamports ⦃ r =>
      match r with
      | .Ok () =>
          extender_matches_backer = true ∧
          recipient_matches = true ∧
          is_unbonding = false ∧
          min_bond_lamports.val ≤ bond_lamports.val
      | .Err .MissingActiveExtension =>
          extender_matches_backer = false ∨ recipient_matches = false
      | .Err .ExtensionUnbonding =>
          extender_matches_backer = true ∧ recipient_matches = true ∧ is_unbonding = true
      | .Err .InsufficientExtensionBond =>
          extender_matches_backer = true ∧ recipient_matches = true ∧
          is_unbonding = false ∧ bond_lamports.val < min_bond_lamports.val
      | .Err _ => False ⦄ := by
  unfold validate_backing_extension
  cases extender_matches_backer with
  | false => simp
  | true =>
    cases recipient_matches with
    | false => simp
    | true =>
      cases is_unbonding with
      | true => simp
      | false =>
        simp only [↓reduceIte, Bool.false_eq_true]
        by_cases hlt : bond_lamports < min_bond_lamports
        · have hlt' : bond_lamports.val < min_bond_lamports.val := by simpa using hlt
          simp only [hlt, ↓reduceIte, WP.spec_ok]
          exact ⟨trivial, trivial, trivial, hlt'⟩
        · have hge' : min_bond_lamports.val ≤ bond_lamports.val := by
            have : ¬ (bond_lamports.val < min_bond_lamports.val) := by simpa using hlt
            omega
          simp only [hlt, ↓reduceIte, WP.spec_ok]
          exact ⟨trivial, trivial, trivial, hge'⟩

/-- Exact specification and lamport conservation of `plan_open_advance_flows` (`P1-03`). -/
theorem plan_open_advance_flows_spec
    (pre_existing advance_lamports rent_floor : Std.U64) :
    plan_open_advance_flows pre_existing advance_lamports rent_floor ⦃ f =>
      f.pre_existing_to_recipient = pre_existing ∧
      f.backer_to_recipient = advance_lamports ∧
      f.backer_to_advance_rent = rent_floor ∧
      -- Total conservation: pre-existing PDA funds + backer debit = recipient credit + new PDA rent balance
      pre_existing.val + (f.backer_to_recipient.val + f.backer_to_advance_rent.val) =
        (f.pre_existing_to_recipient.val + f.backer_to_recipient.val) + rent_floor.val ⦄ := by
  unfold plan_open_advance_flows
  simp only [WP.spec_ok]
  exact ⟨trivial, trivial, trivial, by omega⟩

/-- Complete biconditional specification of `plan_open_advance`. -/
theorem plan_open_advance_spec
    (advance_lamports pre_existing_lamports rent_floor : Std.U64)
    (is_self_advance advance_is_uninitialized extender_matches_backer
      recipient_matches is_unbonding : Bool)
    (bond_lamports min_bond_lamports : Std.U64) (now : Std.I64) :
    plan_open_advance advance_lamports pre_existing_lamports rent_floor
      is_self_advance advance_is_uninitialized extender_matches_backer
      recipient_matches is_unbonding bond_lamports min_bond_lamports now ⦃ r =>
      match r with
      | .Ok plan =>
          MIN_ADVANCE_LAMPORTS.val ≤ advance_lamports.val ∧
          is_self_advance = false ∧
          extender_matches_backer = true ∧
          recipient_matches = true ∧
          is_unbonding = false ∧
          min_bond_lamports.val ≤ bond_lamports.val ∧
          advance_is_uninitialized = true ∧
          plan.flows.pre_existing_to_recipient = pre_existing_lamports ∧
          plan.flows.backer_to_recipient = advance_lamports ∧
          plan.flows.backer_to_advance_rent = rent_floor ∧
          plan.next_state = {
            status := AdvanceStatusCore.Active,
            principal_lamports := advance_lamports,
            recouped_lamports := 0#u64,
            opened_at := now
          }
      | .Err .AdvanceTooLow => advance_lamports.val < MIN_ADVANCE_LAMPORTS.val
      | .Err .SelfAdvance =>
          MIN_ADVANCE_LAMPORTS.val ≤ advance_lamports.val ∧ is_self_advance = true
      | .Err .MissingActiveExtension =>
          MIN_ADVANCE_LAMPORTS.val ≤ advance_lamports.val ∧ is_self_advance = false ∧
          (extender_matches_backer = false ∨ recipient_matches = false)
      | .Err .ExtensionUnbonding =>
          MIN_ADVANCE_LAMPORTS.val ≤ advance_lamports.val ∧ is_self_advance = false ∧
          extender_matches_backer = true ∧ recipient_matches = true ∧ is_unbonding = true
      | .Err .InsufficientExtensionBond =>
          MIN_ADVANCE_LAMPORTS.val ≤ advance_lamports.val ∧ is_self_advance = false ∧
          extender_matches_backer = true ∧ recipient_matches = true ∧
          is_unbonding = false ∧ bond_lamports.val < min_bond_lamports.val
      | .Err .AdvanceAlreadyActive =>
          MIN_ADVANCE_LAMPORTS.val ≤ advance_lamports.val ∧ is_self_advance = false ∧
          extender_matches_backer = true ∧ recipient_matches = true ∧
          is_unbonding = false ∧ min_bond_lamports.val ≤ bond_lamports.val ∧
          advance_is_uninitialized = false
      | .Err _ => False ⦄ := by
  unfold plan_open_advance
  by_cases hlow : advance_lamports < MIN_ADVANCE_LAMPORTS
  · simp only [hlow, ↓reduceIte, WP.spec_ok]; simpa using hlow
  · have hge : MIN_ADVANCE_LAMPORTS.val ≤ advance_lamports.val := by
      have : ¬ (advance_lamports.val < MIN_ADVANCE_LAMPORTS.val) := by simpa using hlow
      omega
    simp only [hlow, ↓reduceIte]
    cases is_self_advance with
    | true => simp only [↓reduceIte, WP.spec_ok]; exact ⟨hge, trivial⟩
    | false =>
      simp only [Bool.false_eq_true, ↓reduceIte]
      rcases spec_iff_exists_ok.mp
        (validate_backing_extension_spec extender_matches_backer recipient_matches
          is_unbonding bond_lamports min_bond_lamports) with ⟨rv, hrv, hvspec⟩
      rw [hrv]
      cases rv with
      | Err e =>
        simp only [bind_ok, core.result.Result.Insts.CoreOpsTry.branch, from_residual_same, WP.spec_ok]
        cases e <;> simp_all
      | Ok u =>
        cases u
        simp only [bind_ok, core.result.Result.Insts.CoreOpsTry.branch]
        rcases hvspec with ⟨hext, hrec, hunb, hbond⟩
        cases advance_is_uninitialized with
        | false =>
          simp only [Bool.false_eq_true, ↓reduceIte, WP.spec_ok]
          exact ⟨hge, trivial, hext, hrec, hunb, hbond, trivial⟩
        | true =>
          simp only [↓reduceIte, plan_open_advance_flows, bind_ok, WP.spec_ok]
          exact ⟨hge, trivial, hext, hrec, hunb, hbond, trivial, trivial, trivial, trivial, trivial⟩

/-- Complete biconditional specification and exact conservation of `plan_recoup`. -/
theorem plan_recoup_spec
    (state : CoreAdvanceState) (vault_balance rent_floor : Std.U64) :
    plan_recoup state vault_balance rent_floor ⦃ r =>
      match r with
      | .Ok plan =>
          (state.status = AdvanceStatusCore.Active ∨ state.status = AdvanceStatusCore.Recouped) ∧
          state.recouped_lamports.val ≤ state.principal_lamports.val ∧
          plan.to_backer.val =
            min (vault_balance.val - rent_floor.val)
                (state.principal_lamports.val - state.recouped_lamports.val) ∧
          plan.to_recipient.val = (vault_balance.val - rent_floor.val) - plan.to_backer.val ∧
          plan.new_recouped.val = state.recouped_lamports.val + plan.to_backer.val ∧
          plan.remaining_balance.val = min vault_balance.val rent_floor.val ∧
          plan.to_backer.val + plan.to_recipient.val + plan.remaining_balance.val = vault_balance.val ∧
          plan.next_state.principal_lamports = state.principal_lamports ∧
          plan.next_state.recouped_lamports = plan.new_recouped ∧
          plan.next_state.opened_at = state.opened_at ∧
          plan.next_state.status =
            (if plan.new_recouped = state.principal_lamports
             then AdvanceStatusCore.Recouped
             else AdvanceStatusCore.Active)
      | .Err .InvalidLamportSource =>
          state.status = AdvanceStatusCore.Defaulted ∨ state.status = AdvanceStatusCore.Closed
      | .Err .ArithmeticOverflow =>
          (state.status = AdvanceStatusCore.Active ∨ state.status = AdvanceStatusCore.Recouped) ∧
          state.principal_lamports.val < state.recouped_lamports.val
      | .Err _ => False ⦄ := by
  unfold plan_recoup
  have hav_val := u64_saturating_sub_val vault_balance rent_floor
  cases hst : state.status with
  | Defaulted => simp
  | Closed => simp
  | Active | Recouped =>
    simp only [lift, bind_ok]
    rcases spec_iff_exists_ok.mp (outstanding_lamports_spec state) with ⟨ro, hro, hospec⟩
    rw [hro]
    cases ro with
    | Err e =>
      rcases hospec with ⟨rfl, hlt⟩
      simp only [bind_ok, core.result.Result.Insts.CoreOpsTry.branch, from_residual_same, WP.spec_ok]
      exact ⟨by simp, hlt⟩
    | Ok out =>
      simp only [bind_ok, core.result.Result.Insts.CoreOpsTry.branch]
      rcases hospec with ⟨hle, hout_val⟩
      set avail := core.num.U64.saturating_sub vault_balance rent_floor
      have htb_exists : ∃ tb : Std.U64,
          (if avail < out then ok avail else ok out) = ok tb ∧
          tb.val = min avail.val out.val := by
        by_cases hlt : avail < out
        · have hlt' : avail.val < out.val := by simpa using hlt
          exact ⟨avail, by simp [hlt], by omega⟩
        · have hge' : out.val ≤ avail.val := by
            have : ¬ (avail.val < out.val) := by simpa using hlt
            omega
          exact ⟨out, by simp [hlt], by omega⟩
      rcases htb_exists with ⟨tb, htb_eq, htb_val⟩
      rw [htb_eq]
      simp only [bind_ok]
      rcases u64_checked_sub_some (a := avail) (b := tb) (by omega) with ⟨tr, htr_eq, htr_val⟩
      rw [htr_eq]
      simp only [core.option.Option.ok_or_some, bind_ok]
      have hprin_max := u64_val_le_max state.principal_lamports
      rcases u64_checked_add_some (a := state.recouped_lamports) (b := tb) (by omega) with
        ⟨nr, hnr_eq, hnr_val⟩
      rw [hnr_eq]
      simp only [core.option.Option.ok_or_some, bind_ok]
      rcases u64_checked_sub_some (a := vault_balance) (b := tb) (by omega) with ⟨ab, hab_eq, hab_val⟩
      rw [hab_eq]
      simp only [core.option.Option.ok_or_some, bind_ok]
      rcases u64_checked_sub_some (a := ab) (b := tr) (by omega) with ⟨rem, hrem_eq, hrem_val⟩
      rw [hrem_eq]
      simp only [core.option.Option.ok_or_some, bind_ok]
      by_cases hfull : nr = state.principal_lamports
      · have hfull_v : nr.val = state.principal_lamports.val := congrArg UScalar.val hfull
        simp only [hfull, ↓reduceIte, WP.spec_ok]
        refine ⟨by simp, hle, by omega, by omega, by omega, by omega, by omega,
          trivial, trivial, trivial, by simp⟩
      · simp only [hfull, ↓reduceIte, WP.spec_ok]
        refine ⟨by simp, hle, by omega, by omega, by omega, by omega, by omega,
          trivial, trivial, trivial, by simp⟩

/-- Conservation, non-over-recoupment, rent-floor preservation, backer-first priority,
    and anti-bricking for `plan_recoup`. -/
theorem plan_recoup_conservation_and_properties
    {state : CoreAdvanceState} {vault_balance rent_floor : Std.U64} {plan : RecoupPlan}
    (h : plan_recoup state vault_balance rent_floor = ok (core.result.Result.Ok plan)) :
    plan.to_backer.val + plan.to_recipient.val + plan.remaining_balance.val = vault_balance.val ∧
    state.recouped_lamports.val ≤ plan.new_recouped.val ∧
    plan.new_recouped.val ≤ state.principal_lamports.val ∧
    (rent_floor.val ≤ vault_balance.val → plan.remaining_balance = rent_floor) ∧
    (0 < plan.to_recipient.val →
      plan.new_recouped = state.principal_lamports ∧
      plan.next_state.status = AdvanceStatusCore.Recouped) ∧
    (state.recouped_lamports = state.principal_lamports →
      plan.to_backer = 0#u64 ∧
      plan.to_recipient.val = vault_balance.val - rent_floor.val ∧
      plan.next_state.status = AdvanceStatusCore.Recouped) := by
  have hs := (WP.spec_ok _).mp (h ▸ plan_recoup_spec state vault_balance rent_floor)
  rcases hs with ⟨_, hle, htb, htr, hnr, hrem, hcons, _, _, _, hnst⟩
  have hz : (0#u64 : Std.U64).val = 0 := by decide
  refine ⟨hcons, by omega, by omega, ?_, ?_, ?_⟩
  · intro hrf; exact UScalar.eq_of_val_eq (by omega)
  · intro hpos
    have hnr_eq : plan.new_recouped = state.principal_lamports := UScalar.eq_of_val_eq (by omega)
    exact ⟨hnr_eq, by simp [hnst, hnr_eq]⟩
  · intro hdone
    have hdv : state.recouped_lamports.val = state.principal_lamports.val := congrArg UScalar.val hdone
    have htb0 : plan.to_backer = 0#u64 := UScalar.eq_of_val_eq (by omega)
    have hnr_eq : plan.new_recouped = state.principal_lamports := UScalar.eq_of_val_eq (by omega)
    exact ⟨htb0, by omega, by simp [hnst, hnr_eq]⟩

/-- Complete biconditional specification and conservation of `plan_mark_default`. -/
theorem plan_mark_default_spec
    (state : CoreAdvanceState) (vault_balance rent_floor : Std.U64)
    (caller_is_backer recipient_matches : Bool) :
    plan_mark_default state vault_balance rent_floor caller_is_backer recipient_matches ⦃ r =>
      match r with
      | .Ok plan =>
          caller_is_backer = true ∧
          recipient_matches = true ∧
          (state.status = AdvanceStatusCore.Active ∨ state.status = AdvanceStatusCore.Recouped) ∧
          state.recouped_lamports.val < state.principal_lamports.val ∧
          vault_balance.val - rent_floor.val <
            state.principal_lamports.val - state.recouped_lamports.val ∧
          plan.to_backer.val = vault_balance.val - rent_floor.val ∧
          plan.to_recipient = 0#u64 ∧
          plan.new_recouped.val = state.recouped_lamports.val + plan.to_backer.val ∧
          plan.new_recouped.val < state.principal_lamports.val ∧
          plan.remaining_balance.val = min vault_balance.val rent_floor.val ∧
          plan.rent_to_backer = plan.remaining_balance ∧
          plan.to_backer.val + plan.to_recipient.val + plan.remaining_balance.val = vault_balance.val ∧
          plan.to_backer.val + plan.rent_to_backer.val = vault_balance.val ∧
          plan.next_state = {
            state with
            status := AdvanceStatusCore.Defaulted,
            recouped_lamports := plan.new_recouped
          }
      | .Err .NotBacker => caller_is_backer = false
      | .Err .InvalidRecipient => caller_is_backer = true ∧ recipient_matches = false
      | .Err .InvalidLamportSource =>
          caller_is_backer = true ∧ recipient_matches = true ∧
          (state.status = AdvanceStatusCore.Defaulted ∨ state.status = AdvanceStatusCore.Closed)
      | .Err .ArithmeticOverflow =>
          caller_is_backer = true ∧ recipient_matches = true ∧
          (state.status = AdvanceStatusCore.Active ∨ state.status = AdvanceStatusCore.Recouped) ∧
          state.principal_lamports.val < state.recouped_lamports.val
      | .Err .AlreadyFullyRecouped =>
          caller_is_backer = true ∧ recipient_matches = true ∧
          (state.status = AdvanceStatusCore.Active ∨ state.status = AdvanceStatusCore.Recouped) ∧
          state.recouped_lamports.val ≤ state.principal_lamports.val ∧
          (state.recouped_lamports.val = state.principal_lamports.val ∨
           state.principal_lamports.val - state.recouped_lamports.val ≤
             vault_balance.val - rent_floor.val)
      | .Err _ => False ⦄ := by
  unfold plan_mark_default
  have hz : (0#u64 : Std.U64).val = 0 := by decide
  have hav_val := u64_saturating_sub_val vault_balance rent_floor
  cases caller_is_backer with
  | false => simp
  | true =>
    cases recipient_matches with
    | false => simp
    | true =>
      simp only [↓reduceIte]
      cases hst : state.status with
      | Defaulted => simp
      | Closed => simp
      | Active | Recouped =>
        rcases spec_iff_exists_ok.mp (outstanding_lamports_spec state) with ⟨ro, hro, hospec⟩
        rw [hro]
        cases ro with
        | Err e =>
          rcases hospec with ⟨rfl, hlt⟩
          simp only [bind_ok, core.result.Result.Insts.CoreOpsTry.branch, from_residual_same, WP.spec_ok]
          exact ⟨trivial, trivial, by simp, hlt⟩
        | Ok out =>
          simp only [bind_ok, core.result.Result.Insts.CoreOpsTry.branch]
          rcases hospec with ⟨hle, hout_val⟩
          by_cases hout0 : out = 0#u64
          · simp only [hout0, ↓reduceIte, WP.spec_ok]
            have : out.val = 0 := by rw [hout0]; exact hz
            exact ⟨trivial, trivial, by simp, hle, Or.inl (by omega)⟩
          · simp only [hout0, ↓reduceIte, lift, bind_ok]
            have hout_ne : out.val ≠ 0 := fun h => hout0 (UScalar.eq_of_val_eq (h.trans hz.symm))
            set avail := core.num.U64.saturating_sub vault_balance rent_floor
            by_cases hcov : avail ≥ out
            · simp only [hcov, ↓reduceIte, WP.spec_ok]
              have hcov' : out.val ≤ avail.val := by simpa [ge_iff_le] using hcov
              exact ⟨trivial, trivial, by simp, hle, Or.inr (by omega)⟩
            · simp only [hcov, ↓reduceIte]
              have hlt_cov : avail.val < out.val := by
                have : ¬ (out.val ≤ avail.val) := by simpa [ge_iff_le] using hcov
                omega
              rcases u64_checked_sub_some (a := avail) (b := avail) (le_refl _) with ⟨tr, htr_eq, htr_val⟩
              rw [htr_eq]
              simp only [core.option.Option.ok_or_some, bind_ok]
              have hprin_max := u64_val_le_max state.principal_lamports
              rcases u64_checked_add_some (a := state.recouped_lamports) (b := avail) (by omega) with
                ⟨nr, hnr_eq, hnr_val⟩
              rw [hnr_eq]
              simp only [core.option.Option.ok_or_some, bind_ok]
              rcases u64_checked_sub_some (a := vault_balance) (b := avail) (by omega) with
                ⟨ab, hab_eq, hab_val⟩
              rw [hab_eq]
              simp only [core.option.Option.ok_or_some, bind_ok]
              rcases u64_checked_sub_some (a := ab) (b := tr) (by omega) with ⟨rem, hrem_eq, hrem_val⟩
              rw [hrem_eq]
              simp only [core.option.Option.ok_or_some, bind_ok, WP.spec_ok]
              have htr0 : tr = 0#u64 := UScalar.eq_of_val_eq (by omega)
              refine ⟨trivial, trivial, by simp, by omega, by omega, hav_val, htr0,
                by omega, by omega, by omega, trivial, by omega, by omega, trivial⟩

/-- Complete biconditional specification and conservation of `plan_close_advance`. -/
theorem plan_close_advance_spec
    (state : CoreAdvanceState) (vault_balance rent_floor : Std.U64) (caller_is_backer : Bool) :
    plan_close_advance state vault_balance rent_floor caller_is_backer ⦃ r =>
      match r with
      | .Ok plan =>
          caller_is_backer = true ∧
          (state.status = AdvanceStatusCore.Active ∨ state.status = AdvanceStatusCore.Recouped) ∧
          state.recouped_lamports = state.principal_lamports ∧
          vault_balance.val ≤ rent_floor.val ∧
          plan.rent_to_backer = vault_balance ∧
          plan.next_state = { state with status := AdvanceStatusCore.Closed }
      | .Err .NotBacker => caller_is_backer = false
      | .Err .InvalidLamportSource =>
          caller_is_backer = true ∧
          (state.status = AdvanceStatusCore.Defaulted ∨ state.status = AdvanceStatusCore.Closed)
      | .Err .ArithmeticOverflow =>
          caller_is_backer = true ∧
          (state.status = AdvanceStatusCore.Active ∨ state.status = AdvanceStatusCore.Recouped) ∧
          state.principal_lamports.val < state.recouped_lamports.val
      | .Err .NotFullyRecouped =>
          caller_is_backer = true ∧
          (state.status = AdvanceStatusCore.Active ∨ state.status = AdvanceStatusCore.Recouped) ∧
          state.recouped_lamports.val < state.principal_lamports.val
      | .Err .VaultNotDrained =>
          caller_is_backer = true ∧
          (state.status = AdvanceStatusCore.Active ∨ state.status = AdvanceStatusCore.Recouped) ∧
          state.recouped_lamports = state.principal_lamports ∧
          rent_floor.val < vault_balance.val
      | .Err _ => False ⦄ := by
  unfold plan_close_advance
  have hz : (0#u64 : Std.U64).val = 0 := by decide
  cases caller_is_backer with
  | false => simp
  | true =>
    simp only [↓reduceIte]
    cases hst : state.status with
    | Defaulted => simp
    | Closed => simp
    | Active | Recouped =>
      rcases spec_iff_exists_ok.mp (outstanding_lamports_spec state) with ⟨ro, hro, hospec⟩
      rw [hro]
      cases ro with
      | Err e =>
        rcases hospec with ⟨rfl, hlt⟩
        simp only [bind_ok, core.result.Result.Insts.CoreOpsTry.branch, from_residual_same, WP.spec_ok]
        exact ⟨trivial, by simp, hlt⟩
      | Ok out =>
        simp only [bind_ok, core.result.Result.Insts.CoreOpsTry.branch]
        rcases hospec with ⟨hle, hout_val⟩
        by_cases hout0 : out = 0#u64
        · have hne0 : (out != 0#u64) = false := by simp [hout0]
          simp only [hne0, Bool.false_eq_true, ↓reduceIte]
          have hreq : state.recouped_lamports = state.principal_lamports := by
            have : out.val = 0 := by rw [hout0]; exact hz
            exact UScalar.eq_of_val_eq (by omega)
          by_cases hgt : vault_balance > rent_floor
          · simp only [hgt, ↓reduceIte, WP.spec_ok]
            exact ⟨trivial, by simp, hreq, by simpa [gt_iff_lt] using hgt⟩
          · simp only [hgt, ↓reduceIte, WP.spec_ok]
            have hle_rf : vault_balance.val ≤ rent_floor.val := by
              have : ¬ (rent_floor.val < vault_balance.val) := by simpa [gt_iff_lt] using hgt
              omega
            exact ⟨trivial, by simp, hreq, hle_rf, trivial, trivial⟩
        · have hne0 : (out != 0#u64) = true := by simp [bne_iff_ne, hout0]
          simp only [hne0, ↓reduceIte, WP.spec_ok]
          have hout_ne : out.val ≠ 0 := fun h => hout0 (UScalar.eq_of_val_eq (h.trans hz.symm))
          exact ⟨trivial, by simp, by omega⟩

/-- Complete biconditional specification and conservation of `plan_sweep_closed_advance`. -/
theorem plan_sweep_closed_advance_spec
    (pda_is_closed : Bool) (vault_balance : Std.U64) :
    plan_sweep_closed_advance pda_is_closed vault_balance ⦃ r =>
      match r with
      | .Ok plan =>
          pda_is_closed = true ∧
          plan.to_recipient = vault_balance ∧
          plan.remaining_balance = 0#u64 ∧
          plan.to_recipient.val + plan.remaining_balance.val = vault_balance.val
      | .Err e =>
          e = ExtensionCreditCoreError.InvalidLamportSource ∧ pda_is_closed = false ⦄ := by
  unfold plan_sweep_closed_advance
  have hz : (0#u64 : Std.U64).val = 0 := by decide
  cases pda_is_closed with
  | false => simp
  | true =>
    simp only [↓reduceIte, WP.spec_ok]
    exact ⟨trivial, trivial, trivial, by omega⟩

/-- Exact specification of `effective_rent_floor`: equals `max pinned live`,
    protecting against both rent drops (SIMD-0194) and rent increases. -/
theorem effective_rent_floor_spec (pinned live : Std.U64) :
    effective_rent_floor pinned live ⦃ rf =>
      rf.val = max pinned.val live.val ∧
      pinned.val ≤ rf.val ∧
      live.val ≤ rf.val ⦄ := by
  unfold effective_rent_floor
  by_cases h : pinned > live
  · have h' : live.val < pinned.val := by simpa [gt_iff_lt] using h
    simp only [h, ↓reduceIte, WP.spec_ok]
    omega
  · have h' : pinned.val ≤ live.val := by
      have : ¬ (live.val < pinned.val) := by simpa [gt_iff_lt] using h
      omega
    simp only [h, ↓reduceIte, WP.spec_ok]
    omega

/-- `effective_rent_floor` is commutative and idempotent. -/
theorem effective_rent_floor_comm_idemp (a b : Std.U64) :
    effective_rent_floor a b = effective_rent_floor b a ∧
    effective_rent_floor a a = ok a := by
  constructor
  · rcases spec_iff_exists_ok.mp (effective_rent_floor_spec a b) with ⟨r1, hr1, h1⟩
    rcases spec_iff_exists_ok.mp (effective_rent_floor_spec b a) with ⟨r2, hr2, h2⟩
    rw [hr1, hr2]
    congr 1
    exact UScalar.eq_of_val_eq (by omega)
  · rcases spec_iff_exists_ok.mp (effective_rent_floor_spec a a) with ⟨r, hr, h⟩
    rw [hr]
    congr 1
    exact UScalar.eq_of_val_eq (by omega)

/-- Complete specification of `classify_delivery` (`F-P0-04` / `S03-P0-01`). -/
theorem classify_delivery_spec
    (amount : Std.U64) (is_perm_uncred is_empty_sys : Bool)
    (current_lamports zero_byte_rent_floor : Std.U64) :
    classify_delivery amount is_perm_uncred is_empty_sys current_lamports zero_byte_rent_floor ⦃ d =>
      (d = CreditabilityDisposition.RedirectToFallback ↔
        amount.val ≠ 0 ∧ is_perm_uncred = true) ∧
      (d = CreditabilityDisposition.RetainSubRentDust ↔
        amount.val ≠ 0 ∧ is_perm_uncred = false ∧ is_empty_sys = true ∧
        min (2 ^ 64 - 1) (current_lamports.val + amount.val) < zero_byte_rent_floor.val) ∧
      (d = CreditabilityDisposition.Direct ↔
        amount.val = 0 ∨
        (is_perm_uncred = false ∧
          (is_empty_sys = false ∨
           zero_byte_rent_floor.val ≤ min (2 ^ 64 - 1) (current_lamports.val + amount.val)))) ⦄ := by
  unfold classify_delivery
  have hz : (0#u64 : Std.U64).val = 0 := by decide
  by_cases ha0 : amount = 0#u64
  · subst ha0
    simp only [↓reduceIte, WP.spec_ok, hz]
    exact ⟨by simp, by simp, by simp⟩
  · have ha_ne : amount.val ≠ 0 := fun h => ha0 (UScalar.eq_of_val_eq (h.trans hz.symm))
    simp only [ha0, ↓reduceIte]
    cases is_perm_uncred with
    | true =>
      simp only [↓reduceIte, WP.spec_ok]
      exact ⟨by simp [ha_ne], by simp, by simp [ha_ne]⟩
    | false =>
      simp only [Bool.false_eq_true, ↓reduceIte]
      cases is_empty_sys with
      | false =>
        simp only [Bool.false_eq_true, ↓reduceIte, WP.spec_ok]
        exact ⟨by simp, by simp, by simp⟩
      | true =>
        simp only [↓reduceIte, lift, bind_ok]
        have hsadd := u64_saturating_add_val current_lamports amount
        by_cases hlt : core.num.U64.saturating_add current_lamports amount < zero_byte_rent_floor
        · have hlt' : min (2 ^ 64 - 1) (current_lamports.val + amount.val) < zero_byte_rent_floor.val := by
            have : (core.num.U64.saturating_add current_lamports amount).val < zero_byte_rent_floor.val := by
              simpa using hlt
            omega
          simp only [hlt, ↓reduceIte, WP.spec_ok]
          exact ⟨by simp, by simp [ha_ne]; omega, by simp [ha_ne]; omega⟩
        · have hge' : zero_byte_rent_floor.val ≤ min (2 ^ 64 - 1) (current_lamports.val + amount.val) := by
            have : ¬ ((core.num.U64.saturating_add current_lamports amount).val < zero_byte_rent_floor.val) := by
              simpa using hlt
            omega
          simp only [hlt, ↓reduceIte, WP.spec_ok]
          exact ⟨by simp, by simp; omega, by simp; omega⟩

/-- Complete biconditional specification of `can_sweep_surplus_on_close` (`F-P0-04`/`S03-P0-01`):
    returns `true` iff `surplus > 0` AND `classify_delivery` is NOT `Direct`
    (deadlock-breaking completeness while preserving `VaultNotDrained` whenever recipient IS creditable). -/
theorem can_sweep_surplus_on_close_spec
    (surplus : Std.U64) (rec_perm_uncred rec_empty_sys : Bool)
    (rec_lamports zero_byte_rent_floor : Std.U64) :
    can_sweep_surplus_on_close surplus rec_perm_uncred rec_empty_sys
      rec_lamports zero_byte_rent_floor ⦃ b =>
      (b = true ↔
        surplus.val ≠ 0 ∧
        (rec_perm_uncred = true ∨
         (rec_empty_sys = true ∧
          min (2 ^ 64 - 1) (rec_lamports.val + surplus.val) < zero_byte_rent_floor.val))) ∧
      (b = true ↔
        surplus.val ≠ 0 ∧
        classify_delivery surplus rec_perm_uncred rec_empty_sys
          rec_lamports zero_byte_rent_floor ≠ ok CreditabilityDisposition.Direct) ⦄ := by
  unfold can_sweep_surplus_on_close
  have hz : (0#u64 : Std.U64).val = 0 := by decide
  rcases spec_iff_exists_ok.mp
    (classify_delivery_spec surplus rec_perm_uncred rec_empty_sys rec_lamports zero_byte_rent_floor) with
    ⟨d, hd, hdspec⟩
  rcases hdspec with ⟨hred, hret, hdir⟩
  by_cases hs0 : surplus = 0#u64
  · subst hs0
    simp only [↓reduceIte, WP.spec_ok, hz]
    exact ⟨by simp, by simp⟩
  · have hs_ne : surplus.val ≠ 0 := fun h => hs0 (UScalar.eq_of_val_eq (h.trans hz.symm))
    simp only [hs0, ↓reduceIte]
    rw [hd]
    simp only [bind_ok]
    cases d with
    | Direct =>
      simp only [WP.spec_ok]
      have hcond := hdir.mp rfl
      refine ⟨?_, by simp⟩
      constructor
      · intro h; cases h
      · rintro ⟨_, hbad⟩
        rcases hcond with h0 | ⟨hpu, hes | hge⟩
        · exact absurd h0 hs_ne
        · rcases hbad with h1 | ⟨h2, _⟩ <;> simp_all
        · rcases hbad with h1 | ⟨_, hlt⟩
          · simp_all
          · simp_all; omega
    | RetainSubRentDust =>
      simp only [WP.spec_ok]
      have hcond := hret.mp rfl
      refine ⟨⟨fun _ => ⟨hs_ne, Or.inr ⟨hcond.2.2.1, hcond.2.2.2⟩⟩, fun _ => trivial⟩,
              ⟨fun _ => ⟨hs_ne, fun heq => by cases ok_inj heq⟩, fun _ => trivial⟩⟩
    | RedirectToFallback =>
      simp only [WP.spec_ok]
      have hcond := hred.mp rfl
      refine ⟨⟨fun _ => ⟨hs_ne, Or.inl hcond.2⟩, fun _ => trivial⟩,
              ⟨fun _ => ⟨hs_ne, fun heq => by cases ok_inj heq⟩, fun _ => trivial⟩⟩

/-- Complete biconditional specification of `is_default_mature` (`P2-03`). -/
theorem is_default_mature_spec (opened_at now : Std.I64) :
    is_default_mature opened_at now ⦃ r =>
      match r with
      | .Ok b =>
          opened_at.val + 86400 ≤ (2 ^ 63 - 1 : ℤ) ∧
          (b = true ↔ opened_at.val + 86400 ≤ now.val)
      | .Err e =>
          e = ExtensionCreditCoreError.ArithmeticOverflow ∧
          (2 ^ 63 - 1 : ℤ) < opened_at.val + 86400 ⦄ := by
  unfold is_default_mature
  simp only [lift, bind_ok]
  have hm := min_maturity_val
  have hbounds := i64_val_bounds opened_at
  have hmin := i64_min_val
  have hmax := i64_max_val
  have hadd := I64.checked_add_bv_spec opened_at MIN_DEFAULT_MATURITY_SECS
  change match I64.checked_add opened_at MIN_DEFAULT_MATURITY_SECS with
    | some _ => _ | none => _ at hadd
  cases hc : I64.checked_add opened_at MIN_DEFAULT_MATURITY_SECS with
  | none =>
    rw [hc] at hadd
    simp only [core.option.Option.ok_or_none, bind_ok,
      core.result.Result.Insts.CoreOpsTry.branch, from_residual_same, WP.spec_ok]
    exact ⟨trivial, by omega⟩
  | some mat =>
    rw [hc] at hadd
    rcases hadd with ⟨_, hle_max, hmat_val, _⟩
    simp only [core.option.Option.ok_or_some, bind_ok,
      core.result.Result.Insts.CoreOpsTry.branch, WP.spec_ok]
    refine ⟨by omega, ?_⟩
    simp only [decide_eq_true_eq, ge_iff_le]
    constructor <;> intro h
    · have : mat.val ≤ now.val := h
      omega
    · change mat.val ≤ now.val
      omega

/-- Same-block smear protection & monotonicity in `now` for `is_default_mature`. -/
theorem is_default_mature_properties (opened_at now₁ now₂ : Std.I64) :
    (opened_at.val + 86400 ≤ (2 ^ 63 - 1 : ℤ) →
      is_default_mature opened_at opened_at = ok (core.result.Result.Ok false)) ∧
    (now₁.val ≤ now₂.val →
      is_default_mature opened_at now₁ = ok (core.result.Result.Ok true) →
      is_default_mature opened_at now₂ = ok (core.result.Result.Ok true)) := by
  constructor
  · intro hno_ovf
    rcases spec_iff_exists_ok.mp (is_default_mature_spec opened_at opened_at) with ⟨r, hr, hspec⟩
    cases r with
    | Err e => exfalso; omega
    | Ok b =>
      cases b with
      | false => exact hr
      | true => exfalso; have := hspec.2.mp rfl; omega
  · intro hle h1
    have hs1 := (WP.spec_ok _).mp (h1 ▸ is_default_mature_spec opened_at now₁)
    have hm1 := hs1.2.mp rfl
    rcases spec_iff_exists_ok.mp (is_default_mature_spec opened_at now₂) with ⟨r, hr, hspec⟩
    cases r with
    | Err e => exfalso; omega
    | Ok b =>
      cases b with
      | true => exact hr
      | false =>
        exfalso
        have htrue : false = true := hspec.2.mpr (by omega)
        cases htrue

/-! ## 3. Tier 2: Multi-Step Inductive Solvency & Lifecycle State Machine -/

/-- Full economic and ledger trace state of an `extension-credit` `Advance` vault.
    Tracks the Aeneas-extracted `CoreAdvanceState`, live vault lamport balance,
    pinned rent floor, and exact mathematical (`ℕ`) cumulative transfer ledgers. -/
structure VaultTraceState where
  core : CoreAdvanceState
  vault_balance : Std.U64
  pinned_rent_floor : Std.U64
  total_deposited : ℕ
  total_to_backer : ℕ
  total_rent_to_backer : ℕ
  total_to_recipient : ℕ

/-- Initial vault state produced by a validated `plan_open_advance` call. -/
inductive VaultInit : VaultTraceState → Prop where
  | mk
      (advance_lamports pre_existing_lamports rent_floor : Std.U64)
      (is_self_advance advance_is_uninitialized extender_matches_backer
        recipient_matches is_unbonding : Bool)
      (bond_lamports min_bond_lamports : Std.U64) (now : Std.I64)
      (plan : OpenAdvancePlan)
      (hopen : plan_open_advance advance_lamports pre_existing_lamports rent_floor
        is_self_advance advance_is_uninitialized extender_matches_backer
        recipient_matches is_unbonding bond_lamports min_bond_lamports now =
        ok (core.result.Result.Ok plan)) :
      VaultInit {
        core := plan.next_state,
        vault_balance := plan.flows.backer_to_advance_rent,
        pinned_rent_floor := plan.flows.backer_to_advance_rent,
        total_deposited := 0,
        total_to_backer := 0,
        total_rent_to_backer := 0,
        total_to_recipient := 0
      }

/-- Small-step transition relation covering EVERY `extension-credit` vault operation:
    incoming earnings deposits, `route_and_recoup`, `close_advance`,
    maturity-gated `mark_default`, and post-close `sweep_closed_advance`.
    Each operational transition is defined directly by the Aeneas-extracted
    Rust state-machine functions. -/
inductive ExtensionCreditStep : VaultTraceState → VaultTraceState → Prop where
  | deposit (s : VaultTraceState) (delta new_bal : Std.U64)
      (hadd : U64.checked_add s.vault_balance delta = some new_bal) :
      ExtensionCreditStep s {
        s with
        vault_balance := new_bal,
        total_deposited := s.total_deposited + delta.val
      }
  | recoup (s : VaultTraceState) (live_rent rf : Std.U64) (plan : RecoupPlan)
      (hrf : effective_rent_floor s.pinned_rent_floor live_rent = ok rf)
      (hplan : plan_recoup s.core s.vault_balance rf = ok (core.result.Result.Ok plan)) :
      ExtensionCreditStep s {
        s with
        core := plan.next_state,
        vault_balance := plan.remaining_balance,
        total_to_backer := s.total_to_backer + plan.to_backer.val,
        total_to_recipient := s.total_to_recipient + plan.to_recipient.val
      }
  | close (s : VaultTraceState) (live_rent rf : Std.U64) (caller_is_backer : Bool)
      (plan : CloseAdvancePlan)
      (hrf : effective_rent_floor s.pinned_rent_floor live_rent = ok rf)
      (hplan : plan_close_advance s.core s.vault_balance rf caller_is_backer =
        ok (core.result.Result.Ok plan)) :
      ExtensionCreditStep s {
        s with
        core := plan.next_state,
        vault_balance := 0#u64,
        total_rent_to_backer := s.total_rent_to_backer + plan.rent_to_backer.val
      }
  | mark_default (s : VaultTraceState) (live_rent rf : Std.U64) (now : Std.I64)
      (caller_is_backer recipient_matches : Bool) (plan : MarkDefaultPlan)
      (hmature : is_default_mature s.core.opened_at now = ok (core.result.Result.Ok true))
      (hrf : effective_rent_floor s.pinned_rent_floor live_rent = ok rf)
      (hplan : plan_mark_default s.core s.vault_balance rf caller_is_backer recipient_matches =
        ok (core.result.Result.Ok plan)) :
      ExtensionCreditStep s {
        s with
        core := plan.next_state,
        vault_balance := 0#u64,
        total_to_backer := s.total_to_backer + plan.to_backer.val,
        total_to_recipient := s.total_to_recipient + plan.to_recipient.val,
        total_rent_to_backer := s.total_rent_to_backer + plan.rent_to_backer.val
      }
  | sweep_closed (s : VaultTraceState) (plan : SweepClosedPlan)
      (hterm : s.core.status = AdvanceStatusCore.Closed ∨
               s.core.status = AdvanceStatusCore.Defaulted)
      (hplan : plan_sweep_closed_advance true s.vault_balance =
        ok (core.result.Result.Ok plan)) :
      ExtensionCreditStep s {
        s with
        vault_balance := plan.remaining_balance,
        total_to_recipient := s.total_to_recipient + plan.to_recipient.val
      }

/-- Master inductive solvency & safety invariant for an `extension-credit` vault. -/
structure VaultSolvencyInv (s : VaultTraceState) : Prop where
  /-- Exact global lamport conservation: initial rent + all deposits = live vault + all outflows. -/
  lamport_conservation :
    s.pinned_rent_floor.val + s.total_deposited =
      s.vault_balance.val + s.total_to_backer + s.total_rent_to_backer + s.total_to_recipient
  /-- Cumulative recoupments paid to backer match on-chain `recouped_lamports` exactly. -/
  backer_accounting :
    s.total_to_backer = s.core.recouped_lamports.val
  /-- Non-over-recoupment: backer can never recoup more than principal. -/
  no_over_recoup :
    s.core.recouped_lamports.val ≤ s.core.principal_lamports.val
  /-- Principal meets protocol minimum. -/
  principal_min :
    MIN_ADVANCE_LAMPORTS.val ≤ s.core.principal_lamports.val
  /-- Status-recoupment exact consistency across all 4 lifecycle states. -/
  status_active :
    s.core.status = AdvanceStatusCore.Active →
      s.core.recouped_lamports.val < s.core.principal_lamports.val
  status_recouped :
    s.core.status = AdvanceStatusCore.Recouped →
      s.core.recouped_lamports.val = s.core.principal_lamports.val
  status_closed :
    s.core.status = AdvanceStatusCore.Closed →
      s.core.recouped_lamports.val = s.core.principal_lamports.val
  status_defaulted :
    s.core.status = AdvanceStatusCore.Defaulted →
      s.core.recouped_lamports.val < s.core.principal_lamports.val
  /-- Rent-floor safety while live (`Active`/`Recouped`): SIMD-0194 rent drops can never unlock backer rent. -/
  live_rent_floor :
    (s.core.status = AdvanceStatusCore.Active ∨ s.core.status = AdvanceStatusCore.Recouped) →
      s.pinned_rent_floor.val ≤ s.vault_balance.val ∧ s.total_rent_to_backer = 0
  /-- Rent-floor safety once terminal (`Closed`/`Defaulted`): backer received at least pinned rent back. -/
  terminal_rent_returned :
    (s.core.status = AdvanceStatusCore.Closed ∨ s.core.status = AdvanceStatusCore.Defaulted) →
      s.pinned_rent_floor.val ≤ s.total_rent_to_backer
  /-- Backer-first priority across the entire active lifecycle: recipient receives 0 routed earnings while Active. -/
  backer_first_active :
    s.core.status = AdvanceStatusCore.Active → s.total_to_recipient = 0

/-- Base case: every state initialized by `plan_open_advance` satisfies `VaultSolvencyInv`. -/
theorem vault_init_satisfies_inv {s : VaultTraceState} (hinit : VaultInit s) :
    VaultSolvencyInv s := by
  cases hinit with
  | mk adv pre rf is_self uninit ext rec unb bond min_bond now plan hopen =>
    have hs := (WP.spec_ok _).mp
      (hopen ▸ plan_open_advance_spec adv pre rf is_self uninit ext rec unb bond min_bond now)
    rcases hs with ⟨hmin, _, _, _, _, _, _, _, _, hrf_eq, hns⟩
    have hmv := min_advance_val
    have hz : (0#u64 : Std.U64).val = 0 := by decide
    refine {
      lamport_conservation := by simp
      backer_accounting := by rw [hns]; simp [hz]
      no_over_recoup := by rw [hns]; simp [hz]
      principal_min := by rw [hns]; exact hmin
      status_active := by rw [hns]; intro _; simp [hz]; omega
      status_recouped := by rw [hns]; intro h; cases h
      status_closed := by rw [hns]; intro h; cases h
      status_defaulted := by rw [hns]; intro h; cases h
      live_rent_floor := by intro _; exact ⟨le_refl _, rfl⟩
      terminal_rent_returned := by rw [hns]; rintro (h | h) <;> cases h
      backer_first_active := by intro _; rfl
    }

/-- Single-step preservation: every `ExtensionCreditStep` preserves `VaultSolvencyInv`,
    immutable metadata, and monotone accounting. -/
theorem extension_credit_step_preserves_inv {s s' : VaultTraceState}
    (hinv : VaultSolvencyInv s) (hstep : ExtensionCreditStep s s') :
    VaultSolvencyInv s' ∧
    s'.core.principal_lamports = s.core.principal_lamports ∧
    s'.core.opened_at = s.core.opened_at ∧
    s'.pinned_rent_floor = s.pinned_rent_floor ∧
    s.core.recouped_lamports.val ≤ s'.core.recouped_lamports.val ∧
    s.total_deposited ≤ s'.total_deposited ∧
    s.total_to_backer ≤ s'.total_to_backer ∧
    s.total_rent_to_backer ≤ s'.total_rent_to_backer ∧
    s.total_to_recipient ≤ s'.total_to_recipient := by
  have hz : (0#u64 : Std.U64).val = 0 := by decide
  cases hstep with
  | deposit delta new_bal hadd =>
    have hadd_spec := U64.checked_add_bv_spec s.vault_balance delta
    rw [hadd] at hadd_spec
    have hbal : new_bal.val = s.vault_balance.val + delta.val := hadd_spec.2.1
    refine ⟨{
      lamport_conservation := by
        dsimp only; have := hinv.lamport_conservation; omega
      backer_accounting := hinv.backer_accounting
      no_over_recoup := hinv.no_over_recoup
      principal_min := hinv.principal_min
      status_active := hinv.status_active
      status_recouped := hinv.status_recouped
      status_closed := hinv.status_closed
      status_defaulted := hinv.status_defaulted
      live_rent_floor := fun hlive => by
        have := hinv.live_rent_floor hlive
        dsimp only; exact ⟨by omega, this.2⟩
      terminal_rent_returned := hinv.terminal_rent_returned
      backer_first_active := hinv.backer_first_active
    }, rfl, rfl, rfl, le_refl _, by dsimp only; omega, le_refl _, le_refl _, le_refl _⟩
  | recoup live_rent rf plan hrf hplan =>
    have hrfs := (WP.spec_ok _).mp (hrf ▸ effective_rent_floor_spec s.pinned_rent_floor live_rent)
    have hps := (WP.spec_ok _).mp (hplan ▸ plan_recoup_spec s.core s.vault_balance rf)
    rcases hps with ⟨hlive, hle, htb, htr, hnr, hrem, hcons, hprin, hrec, hop, hnst⟩
    have hlive_rf := hinv.live_rent_floor hlive
    have hnr_val : plan.next_state.recouped_lamports.val = plan.new_recouped.val :=
      congrArg UScalar.val hrec
    refine ⟨{
      lamport_conservation := by
        dsimp only; have := hinv.lamport_conservation; omega
      backer_accounting := by
        dsimp only; have := hinv.backer_accounting; omega
      no_over_recoup := by
        dsimp only; rw [hprin, hrec]; omega
      principal_min := by
        dsimp only; rw [hprin]; exact hinv.principal_min
      status_active := by
        dsimp only; intro hact
        rw [hnst] at hact
        by_cases hfull : plan.new_recouped = s.core.principal_lamports
        · simp [hfull] at hact
        · have hne : plan.new_recouped.val ≠ s.core.principal_lamports.val :=
            fun h => hfull (UScalar.eq_of_val_eq h)
          rw [hprin, hrec]; omega
      status_recouped := by
        dsimp only; intro hrec_st
        rw [hnst] at hrec_st
        by_cases hfull : plan.new_recouped = s.core.principal_lamports
        · rw [hprin, hrec, hfull]
        · simp [hfull] at hrec_st
      status_closed := by
        dsimp only; intro hcl
        rw [hnst] at hcl
        split at hcl <;> cases hcl
      status_defaulted := by
        dsimp only; intro hdef
        rw [hnst] at hdef
        split at hdef <;> cases hdef
      live_rent_floor := by
        dsimp only; intro _
        exact ⟨by omega, hlive_rf.2⟩
      terminal_rent_returned := by
        dsimp only; rw [hnst]; rintro (h | h) <;> split at h <;> cases h
      backer_first_active := by
        dsimp only; intro hact
        rw [hnst] at hact
        by_cases hfull : plan.new_recouped = s.core.principal_lamports
        · simp [hfull] at hact
        · have hne : plan.new_recouped.val ≠ s.core.principal_lamports.val :=
            fun h => hfull (UScalar.eq_of_val_eq h)
          have htr0 : plan.to_recipient.val = 0 := by omega
          have hwas_act : s.core.status = AdvanceStatusCore.Active := by
            rcases hlive with h | h
            · exact h
            · exfalso; have := hinv.status_recouped h; omega
          have := hinv.backer_first_active hwas_act
          omega
    }, hprin, hop, rfl, by dsimp only; omega, le_refl _, by dsimp only; omega, le_refl _, by dsimp only; omega⟩
  | close live_rent rf caller_is_backer plan hrf hplan =>
    have hrfs := (WP.spec_ok _).mp (hrf ▸ effective_rent_floor_spec s.pinned_rent_floor live_rent)
    have hps := (WP.spec_ok _).mp (hplan ▸ plan_close_advance_spec s.core s.vault_balance rf caller_is_backer)
    rcases hps with ⟨_, hlive, hreq, hbal_le, hrent_eq, hns⟩
    have hlive_rf := hinv.live_rent_floor hlive
    have hreq_val : s.core.recouped_lamports.val = s.core.principal_lamports.val :=
      congrArg UScalar.val hreq
    refine ⟨{
      lamport_conservation := by
        dsimp only; rw [hrent_eq]; have := hinv.lamport_conservation; omega
      backer_accounting := by rw [hns]; exact hinv.backer_accounting
      no_over_recoup := by rw [hns]; exact hinv.no_over_recoup
      principal_min := by rw [hns]; exact hinv.principal_min
      status_active := by rw [hns]; intro h; cases h
      status_recouped := by rw [hns]; intro h; cases h
      status_closed := by rw [hns]; intro _; exact hreq_val
      status_defaulted := by rw [hns]; intro h; cases h
      live_rent_floor := by rw [hns]; rintro (h | h) <;> cases h
      terminal_rent_returned := by
        dsimp only; rw [hrent_eq]; intro _; omega
      backer_first_active := by rw [hns]; intro h; cases h
    }, by rw [hns], by rw [hns], rfl, by rw [hns], le_refl _, le_refl _, by dsimp only; omega, le_refl _⟩
  | mark_default live_rent rf now caller_is_backer recipient_matches plan hmature hrf hplan =>
    have hrfs := (WP.spec_ok _).mp (hrf ▸ effective_rent_floor_spec s.pinned_rent_floor live_rent)
    have hps := (WP.spec_ok _).mp
      (hplan ▸ plan_mark_default_spec s.core s.vault_balance rf caller_is_backer recipient_matches)
    rcases hps with ⟨_, _, hlive, _, _, _, htr0, hnr, hnr_lt, hrem, hrtb, hcons, htot_b, hns⟩
    have hlive_rf := hinv.live_rent_floor hlive
    have htr0_val : plan.to_recipient.val = 0 := by rw [htr0]; exact hz
    have hrtb_val : plan.rent_to_backer.val = plan.remaining_balance.val := congrArg UScalar.val hrtb
    refine ⟨{
      lamport_conservation := by
        dsimp only; have := hinv.lamport_conservation; omega
      backer_accounting := by
        dsimp only; rw [hns]; dsimp only; have := hinv.backer_accounting; omega
      no_over_recoup := by
        dsimp only; rw [hns]; dsimp only; omega
      principal_min := by rw [hns]; exact hinv.principal_min
      status_active := by rw [hns]; intro h; cases h
      status_recouped := by rw [hns]; intro h; cases h
      status_closed := by rw [hns]; intro h; cases h
      status_defaulted := by rw [hns]; intro _; exact hnr_lt
      live_rent_floor := by rw [hns]; rintro (h | h) <;> cases h
      terminal_rent_returned := by
        dsimp only; intro _; omega
      backer_first_active := by rw [hns]; intro h; cases h
    }, by rw [hns], by rw [hns], rfl, by dsimp only; rw [hns]; dsimp only; omega, le_refl _,
       by dsimp only; omega, by dsimp only; omega, by dsimp only; omega⟩
  | sweep_closed plan hterm hplan =>
    have hps := (WP.spec_ok _).mp (hplan ▸ plan_sweep_closed_advance_spec true s.vault_balance)
    rcases hps with ⟨_, htrec, hrem0, hcons⟩
    refine ⟨{
      lamport_conservation := by
        dsimp only; have := hinv.lamport_conservation; omega
      backer_accounting := hinv.backer_accounting
      no_over_recoup := hinv.no_over_recoup
      principal_min := hinv.principal_min
      status_active := hinv.status_active
      status_recouped := hinv.status_recouped
      status_closed := hinv.status_closed
      status_defaulted := hinv.status_defaulted
      live_rent_floor := fun hlive => by
        exfalso; rcases hterm with h | h <;> rcases hlive with h' | h' <;> rw [h] at h' <;> cases h'
      terminal_rent_returned := hinv.terminal_rent_returned
      backer_first_active := fun hact => by
        exfalso; rcases hterm with h | h <;> rw [h] at hact <;> cases hact
    }, rfl, rfl, rfl, le_refl _, le_refl _, le_refl _, le_refl _, by dsimp only; omega⟩

/-- **Headline Tier 2 Multi-Step Inductive Solvency Theorem**:
    For EVERY initial state `s₀` opened by `plan_open_advance` and EVERY state `s`
    reachable after arbitrarily many `ExtensionCreditStep` transitions
    (`open → (deposit | recoup)* → {close | mark_default} → (deposit | sweep_closed)*`):
    - Exact global lamport conservation holds (`pinned_rent_floor + total_deposited = vault_balance + total_to_backer + total_rent_to_backer + total_to_recipient`),
    - Non-over-recoupment (`recouped_lamports ≤ principal_lamports`) and exact backer accounting hold,
    - Rent-floor safety holds under arbitrary rent fluctuations (SIMD-0194 rent-drop immunity),
    - Backer-first priority holds across the entire active lifecycle,
    - Principal, `opened_at`, and `pinned_rent_floor` remain permanently immutable. -/
theorem extension_credit_reachable_solvency
    {s₀ s : VaultTraceState}
    (hinit : VaultInit s₀)
    (hreach : Relation.ReflTransGen ExtensionCreditStep s₀ s) :
    VaultSolvencyInv s ∧
    s.core.principal_lamports = s₀.core.principal_lamports ∧
    s.core.opened_at = s₀.core.opened_at ∧
    s.pinned_rent_floor = s₀.pinned_rent_floor := by
  induction hreach with
  | refl =>
    exact ⟨vault_init_satisfies_inv hinit, rfl, rfl, rfl⟩
  | tail _ hstep ih =>
    rcases ih with ⟨hinv, hprin, hop, hrf⟩
    rcases extension_credit_step_preserves_inv hinv hstep with
      ⟨hinv', hprin', hop', hrf', _⟩
    exact ⟨hinv', hprin'.trans hprin, hop'.trans hop, hrf'.trans hrf⟩

/-- **Tier 2 Monotonic Accounting Theorem**:
    Along ANY multi-step trace starting from a valid state, `recouped_lamports`,
    `total_deposited`, `total_to_backer`, `total_rent_to_backer`, and
    `total_to_recipient` are all monotonically non-decreasing. -/
theorem extension_credit_monotonic_accounting
    {s₁ s₂ : VaultTraceState}
    (hinv : VaultSolvencyInv s₁)
    (hreach : Relation.ReflTransGen ExtensionCreditStep s₁ s₂) :
    VaultSolvencyInv s₂ ∧
    s₁.core.recouped_lamports.val ≤ s₂.core.recouped_lamports.val ∧
    s₁.total_deposited ≤ s₂.total_deposited ∧
    s₁.total_to_backer ≤ s₂.total_to_backer ∧
    s₁.total_rent_to_backer ≤ s₂.total_rent_to_backer ∧
    s₁.total_to_recipient ≤ s₂.total_to_recipient := by
  induction hreach with
  | refl =>
    exact ⟨hinv, le_refl _, le_refl _, le_refl _, le_refl _, le_refl _⟩
  | tail _ hstep ih =>
    rcases ih with ⟨hinv_b, hrec, hdep, htb, hrtb, htr⟩
    rcases extension_credit_step_preserves_inv hinv_b hstep with
      ⟨hinv_c, _, _, _, hrec', hdep', htb', hrtb', htr'⟩
    exact ⟨hinv_c, le_trans hrec hrec', le_trans hdep hdep',
      le_trans htb htb', le_trans hrtb hrtb', le_trans htr htr'⟩

/-- **Tier 2 Terminal-State Immutability Theorem**:
    Once an advance reaches `Closed` or `Defaulted`, its `CoreAdvanceState`
    (`status`, `principal_lamports`, `recouped_lamports`, `opened_at`),
    `total_to_backer`, and `total_rent_to_backer` are PERMANENTLY IMMUTABLE
    across arbitrarily many subsequent transitions — and `plan_recoup`,
    `plan_close_advance`, and `plan_mark_default` all fail closed with
    `InvalidLamportSource`. -/
theorem extension_credit_terminal_immutability
    {s₁ s₂ : VaultTraceState}
    (hterm : s₁.core.status = AdvanceStatusCore.Closed ∨
             s₁.core.status = AdvanceStatusCore.Defaulted)
    (hreach : Relation.ReflTransGen ExtensionCreditStep s₁ s₂) :
    s₂.core = s₁.core ∧
    s₂.total_to_backer = s₁.total_to_backer ∧
    s₂.total_rent_to_backer = s₁.total_rent_to_backer ∧
    (∀ bal rf, plan_recoup s₂.core bal rf =
      ok (core.result.Result.Err ExtensionCreditCoreError.InvalidLamportSource)) ∧
    (∀ bal rf, plan_close_advance s₂.core bal rf true =
      ok (core.result.Result.Err ExtensionCreditCoreError.InvalidLamportSource)) ∧
    (∀ bal rf, plan_mark_default s₂.core bal rf true true =
      ok (core.result.Result.Err ExtensionCreditCoreError.InvalidLamportSource)) := by
  have hcore : s₂.core = s₁.core ∧
      s₂.total_to_backer = s₁.total_to_backer ∧
      s₂.total_rent_to_backer = s₁.total_rent_to_backer := by
    induction hreach with
    | refl => exact ⟨rfl, rfl, rfl⟩
    | tail _ hstep ih =>
      rcases ih with ⟨hc, htb, hrtb⟩
      have hterm_b : _ := hc.symm ▸ hterm
      cases hstep with
      | deposit => exact ⟨hc, htb, hrtb⟩
      | sweep_closed => exact ⟨hc, htb, hrtb⟩
      | recoup _ _ _ _ hplan =>
        exfalso
        have hs := (WP.spec_ok _).mp (hplan ▸ plan_recoup_spec _ _ _)
        rcases hterm_b with h | h <;> rcases hs.1 with h' | h' <;> rw [h] at h' <;> cases h'
      | close _ _ _ _ _ hplan =>
        exfalso
        have hs := (WP.spec_ok _).mp (hplan ▸ plan_close_advance_spec _ _ _ _)
        rcases hterm_b with h | h <;> rcases hs.2.1 with h' | h' <;> rw [h] at h' <;> cases h'
      | mark_default _ _ _ _ _ _ _ _ hplan =>
        exfalso
        have hs := (WP.spec_ok _).mp (hplan ▸ plan_mark_default_spec _ _ _ _ _)
        rcases hterm_b with h | h <;> rcases hs.2.2.1 with h' | h' <;> rw [h] at h' <;> cases h'
  rcases hcore with ⟨hc, htb, hrtb⟩
  refine ⟨hc, htb, hrtb, ?_, ?_, ?_⟩
  · intro bal rf; unfold plan_recoup; rw [hc]
    rcases hterm with h | h <;> simp [h]
  · intro bal rf; unfold plan_close_advance; rw [hc]
    rcases hterm with h | h <;> simp [h]
  · intro bal rf; unfold plan_mark_default; rw [hc]
    rcases hterm with h | h <;> simp [h]

/-- **Tier 2 Recouped-Never-Defaults Theorem**:
    Once a valid advance enters `Recouped`, it can NEVER regress to `Active`
    and can NEVER transition to `Defaulted` across any finite sequence of steps;
    its status remains exclusively in `{Recouped, Closed}` with full recoupment preserved. -/
theorem extension_credit_recouped_never_defaults
    {s₁ s₂ : VaultTraceState}
    (hinv : VaultSolvencyInv s₁)
    (hrec : s₁.core.status = AdvanceStatusCore.Recouped)
    (hreach : Relation.ReflTransGen ExtensionCreditStep s₁ s₂) :
    (s₂.core.status = AdvanceStatusCore.Recouped ∨ s₂.core.status = AdvanceStatusCore.Closed) ∧
    s₂.core.recouped_lamports = s₁.core.principal_lamports := by
  have haux : VaultSolvencyInv s₂ ∧
      (s₂.core.status = AdvanceStatusCore.Recouped ∨ s₂.core.status = AdvanceStatusCore.Closed) ∧
      s₂.core.principal_lamports = s₁.core.principal_lamports := by
    induction hreach with
    | refl => exact ⟨hinv, Or.inl hrec, rfl⟩
    | @tail b _ _ hstep ih =>
      rcases ih with ⟨hinv_b, hst_b, hprin_b⟩
      rcases extension_credit_step_preserves_inv hinv_b hstep with ⟨hinv_c, hprin_c, _⟩
      refine ⟨hinv_c, ?_, hprin_c.trans hprin_b⟩
      cases hstep with
      | deposit => exact hst_b
      | sweep_closed => exact hst_b
      | close _ _ _ _ _ hplan =>
        have hps := (WP.spec_ok _).mp (hplan ▸ plan_close_advance_spec _ _ _ _)
        right; rw [hps.2.2.2.2.2]
      | recoup _ _ plan _ hplan =>
        have hps := (WP.spec_ok _).mp (hplan ▸ plan_recoup_spec _ _ _)
        rcases hst_b with hr_b | hcl_b
        · have hfull_b := hinv_b.status_recouped hr_b
          have hnr_eq : plan.new_recouped = b.core.principal_lamports := UScalar.eq_of_val_eq (by
            rcases hps with ⟨_, _, htb, _, hnr, _⟩; omega)
          left; rw [hps.2.2.2.2.2.2.2.2.2.2]; simp [hnr_eq]
        · exfalso; rcases hps.1 with h | h <;> rw [hcl_b] at h <;> cases h
      | mark_default _ _ _ _ _ _ _ _ hplan =>
        exfalso
        have hps := (WP.spec_ok _).mp (hplan ▸ plan_mark_default_spec _ _ _ _ _)
        rcases hst_b with hr_b | hcl_b
        · have hfull_b := hinv_b.status_recouped hr_b
          have hlt := hps.2.2.2.1
          omega
        · rcases hps.2.2.1 with h | h <;> rw [hcl_b] at h <;> cases h
  rcases haux with ⟨hinv2, hst2, hprin2⟩
  refine ⟨hst2, ?_⟩
  rcases hst2 with hr | hcl
  · exact UScalar.eq_of_val_eq ((hinv2.status_recouped hr).trans (congrArg UScalar.val hprin2))
  · exact UScalar.eq_of_val_eq ((hinv2.status_closed hcl).trans (congrArg UScalar.val hprin2))

/-- **Tier 2 Late-Payout Anti-Bricking Liveness Theorem (`NEW-HIGH-02`)**:
    In ANY terminal (`Closed` or `Defaulted`) vault state, any late-arriving
    vault balance can ALWAYS be swept 100% to `recipient` in a single
    `ExtensionCreditStep.sweep_closed` step, draining the vault to `0#u64`. -/
theorem extension_credit_terminal_sweep_liveness
    (s : VaultTraceState)
    (hterm : s.core.status = AdvanceStatusCore.Closed ∨
             s.core.status = AdvanceStatusCore.Defaulted) :
    ∃ s',
      ExtensionCreditStep s s' ∧
      s'.vault_balance = 0#u64 ∧
      s'.total_to_recipient = s.total_to_recipient + s.vault_balance.val := by
  refine ⟨{ s with
      vault_balance := 0#u64,
      total_to_recipient := s.total_to_recipient + s.vault_balance.val },
    ?_, rfl, rfl⟩
  exact ExtensionCreditStep.sweep_closed s
    { to_recipient := s.vault_balance, remaining_balance := 0#u64 } hterm rfl

end ExtensionCreditCoreSoundness
