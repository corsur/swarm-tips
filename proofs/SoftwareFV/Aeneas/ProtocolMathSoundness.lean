/-
Copyright (c) 2026 Swarm Tips Research. All rights reserved.

End-to-end formal verification of the Aeneas-extracted `protocol-math` crate
(`ProtocolMath.lean`, extracted from `crates/protocol-math/src/lib.rs`).

## Verified Properties
- `mul_div_u64`: exact `u128`-precision floor arithmetic, zero-denominator
  rejection, exact overflow boundary, upper bounds (`b ≤ denom → res ≤ a`),
  commutativity, and monotonicity/antitonicity.
- `compute_task_payout` (v1) & `compute_task_payout_v2` (v2): totality on valid
  inputs, exact lamport conservation (`payment + fee + refund = escrow`),
  below-threshold / zero-score full refund, fee bounds (`≤ 10%` v1 / `≤ 25%` v2),
  and monotonicity of gross/fee/payment (and antitonicity of refund) in score.
- `compute_route_and_recoup` & `compute_mark_default`: exact lamport
  conservation, non-over-recoupment, rent-floor preservation, backer-first
  priority, and `SOL-02`/`LOW-03` rejection of covered vaults on default.
- `compute_xleg_split` (v1) & `compute_xleg_split_v2` (v2): exact per-leg
  conservation across all outcome classes, split-bps bounds
  `[MIN_TREASURY_SPLIT_BPS_V2, MAX_TREASURY_SPLIT_BPS_V2]`, seat symmetry,
  zero-net cross-chain operator float drift on WinAll/LoseAll, and global
  two-leg conservation across all 9 canonical outcomes.

Zero `sorry`, zero `admit`, zero custom axioms, zero `native_decide`.
-/
import Aeneas
import ProtocolMath
import Mathlib.Tactic.Linarith

open Aeneas Aeneas.Std Result ControlFlow Error
open protocol_math

namespace ProtocolMathSoundness

/-! ## 1. Scalar, Checked-Op, Saturating-Op, and Cast Helpers -/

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

private theorem u64_max_val : U64.max = 2 ^ 64 - 1 := by
  simp [U64.max, U64.numBits]

private theorem u64_core_max_val : (core.num.U64.MAX : Std.U64).val = 2 ^ 64 - 1 := by
  decide

private theorem u128_max_val : U128.max = 2 ^ 128 - 1 := by
  simp [U128.max, U128.numBits]

private theorem u64_val_le_max (x : Std.U64) : x.val ≤ 2 ^ 64 - 1 := by
  have hx := x.hBounds
  simp only [UScalarTy.numBits] at hx
  omega

private theorem u64_val_lt (x : Std.U64) : x.val < 2 ^ 64 := by
  have hx := x.hBounds
  simp only [UScalarTy.numBits] at hx
  exact hx

private theorem u64_cast_u128_val (x : Std.U64) : (UScalar.cast .U128 x).val = x.val :=
  U64.cast_U128_val_eq x

private theorem u128_cast_u64_val (x : Std.U128) (hx : x.val ≤ 2 ^ 64 - 1) :
    (UScalar.cast .U64 x).val = x.val := by
  rw [UScalar.cast_val_eq]
  simp only [UScalarTy.numBits]
  exact Nat.mod_eq_of_lt (by omega)

private theorem u64_saturating_sub_val (a b : Std.U64) :
    (core.num.U64.saturating_sub a b).val = a.val - b.val := by
  change (BitVec.ofNat 64 (Max.max 0 (a.val - b.val))).toNat = a.val - b.val
  rw [BitVec.toNat_ofNat]
  have ha := u64_val_lt a
  have hsub : Max.max 0 (a.val - b.val) = a.val - b.val := by omega
  rw [hsub]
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

private theorem u64_checked_add_none {a b : Std.U64} (h : 2 ^ 64 - 1 < a.val + b.val) :
    U64.checked_add a b = none := by
  have hs := U64.checked_add_bv_spec a b
  have hm := u64_max_val
  cases hc : U64.checked_add a b with
  | none => rfl
  | some z => rw [hc] at hs; omega

private theorem u64_checked_div_some {a b : Std.U64} (h : b.val ≠ 0) :
    ∃ z, U64.checked_div a b = some z ∧ z.val = a.val / b.val := by
  have hs := U64.checked_div_bv_spec a b
  cases hc : U64.checked_div a b with
  | none => rw [hc] at hs; exact absurd hs h
  | some z => rw [hc] at hs; exact ⟨z, rfl, hs.2.1⟩

private theorem u128_checked_mul_some {a b : Std.U128} (h : a.val * b.val ≤ 2 ^ 128 - 1) :
    ∃ z, U128.checked_mul a b = some z ∧ z.val = a.val * b.val := by
  have hs := U128.checked_mul_bv_spec a b
  have hm := u128_max_val
  cases hc : U128.checked_mul a b with
  | none => rw [hc] at hs; omega
  | some z => rw [hc] at hs; exact ⟨z, rfl, hs.2.1⟩

private theorem u128_checked_div_some {a b : Std.U128} (h : b.val ≠ 0) :
    ∃ z, U128.checked_div a b = some z ∧ z.val = a.val / b.val := by
  have hs := U128.checked_div_bv_spec a b
  cases hc : U128.checked_div a b with
  | none => rw [hc] at hs; exact absurd hs h
  | some z => rw [hc] at hs; exact ⟨z, rfl, hs.2.1⟩

private theorem bps_denom_val : BPS_DENOMINATOR.val = 10000 := by
  unfold BPS_DENOMINATOR; decide

private theorem max_fee_v1_val : MAX_PROTOCOL_FEE_BPS.val = 1000 := by
  unfold MAX_PROTOCOL_FEE_BPS; decide

private theorem max_score_v2_val : MAX_SCORE_V2.val = 1000000 := by
  unfold MAX_SCORE_V2; decide

private theorem max_fee_v2_val : MAX_PROTOCOL_FEE_BPS_V2.val = 2500 := by
  unfold MAX_PROTOCOL_FEE_BPS_V2; decide

private theorem min_split_v2_val : MIN_TREASURY_SPLIT_BPS_V2.val = 2000 := by
  unfold MIN_TREASURY_SPLIT_BPS_V2; decide

private theorem max_split_v2_val : MAX_TREASURY_SPLIT_BPS_V2.val = 8000 := by
  unfold MAX_TREASURY_SPLIT_BPS_V2; decide

/-- Elementary monotonicity lemma: for any `f ≤ d` (`d > 0`), `g ↦ g - ⌊g * f / d⌋` is monotone. -/
private theorem sub_mul_div_mono {g₁ g₂ f d : ℕ} (hg : g₁ ≤ g₂) (hfd : f ≤ d) (hd : 0 < d) :
    g₁ - (g₁ * f) / d ≤ g₂ - (g₂ * f) / d := by
  have h1 : (g₁ * f) / d ≤ g₁ := by
    have hmul : g₁ * f ≤ g₁ * d := Nat.mul_le_mul_left g₁ hfd
    have hdiv := Nat.div_le_div_right (c := d) hmul
    rwa [Nat.mul_div_cancel g₁ hd] at hdiv
  have h2 : (g₂ * f) / d ≤ g₂ := by
    have hmul : g₂ * f ≤ g₂ * d := Nat.mul_le_mul_left g₂ hfd
    have hdiv := Nat.div_le_div_right (c := d) hmul
    rwa [Nat.mul_div_cancel g₂ hd] at hdiv
  -- Key step: (g₂ * f) / d ≤ (g₁ * f) / d + (g₂ - g₁)
  have hstep : (g₂ * f) / d ≤ (g₁ * f) / d + (g₂ - g₁) := by
    have hq : g₁ * f < ((g₁ * f) / d + 1) * d := by
      have hdm := Nat.div_add_mod (g₁ * f) d
      have hmod := Nat.mod_lt (g₁ * f) hd
      nlinarith
    have hdiff : (g₂ - g₁) * f ≤ (g₂ - g₁) * d := Nat.mul_le_mul_left (g₂ - g₁) hfd
    have hsum : g₂ * f = g₁ * f + (g₂ - g₁) * f := by
      rw [← Nat.add_mul, Nat.add_sub_of_le hg]
    have hlt : g₂ * f < ((g₁ * f) / d + (g₂ - g₁) + 1) * d := by nlinarith
    have hdiv_lt : (g₂ * f) / d < (g₁ * f) / d + (g₂ - g₁) + 1 :=
      (Nat.div_lt_iff_lt_mul hd).mpr hlt
    omega
  omega

/-! ## 2. `mul_div_u64` Verification -/

/-- Complete biconditional specification of `mul_div_u64`:
    always terminates without panicking, returns `none` iff `denom = 0` or
    `⌊a * b / denom⌋ > U64.max`, and otherwise returns `some r` with exact
    floor equality `r.val = (a.val * b.val) / denom.val`. -/
theorem mul_div_u64_spec (a b denom : Std.U64) :
    mul_div_u64 a b denom ⦃ o =>
      match o with
      | none => denom.val = 0 ∨ 2 ^ 64 - 1 < (a.val * b.val) / denom.val
      | some r => denom.val ≠ 0 ∧ r.val = (a.val * b.val) / denom.val ⦄ := by
  unfold mul_div_u64
  by_cases hd0 : denom = 0#u64
  · simp only [hd0, ↓reduceIte, WP.spec_ok]
    left; decide
  · simp only [hd0, ↓reduceIte, lift, bind_ok]
    have hd_ne : denom.val ≠ 0 := by
      intro h; apply hd0
      have hz : (0#u64 : Std.U64).val = 0 := by decide
      exact UScalar.eq_of_val_eq (h.trans hz.symm)
    have ha := u64_val_le_max a
    have hb := u64_val_le_max b
    have hcast_a := u64_cast_u128_val a
    have hcast_b := u64_cast_u128_val b
    have hcast_d := u64_cast_u128_val denom
    have hprod_le : (UScalar.cast .U128 a).val * (UScalar.cast .U128 b).val ≤ 2 ^ 128 - 1 := by
      rw [hcast_a, hcast_b]
      have h1 : a.val * b.val ≤ (2 ^ 64 - 1) * (2 ^ 64 - 1) := Nat.mul_le_mul ha hb
      have h2 : (2 ^ 64 - 1) * (2 ^ 64 - 1) ≤ 2 ^ 128 - 1 := by norm_num
      exact le_trans h1 h2
    rcases u128_checked_mul_some hprod_le with ⟨prod, hprod_eq, hprod_val⟩
    rw [hprod_eq]
    simp only [core.option.Option.Insts.CoreOpsTry_traitTry.branch, bind_ok]
    have hd128_ne : (UScalar.cast .U128 denom).val ≠ 0 := by rwa [hcast_d]
    rcases u128_checked_div_some (a := prod) hd128_ne with ⟨quot, hquot_eq, hquot_val⟩
    rw [hquot_eq]
    simp only [bind_ok]
    have hq_exact : quot.val = (a.val * b.val) / denom.val := by
      rw [hquot_val, hprod_val, hcast_a, hcast_b, hcast_d]
    have hmax128 : (UScalar.cast .U128 core.num.U64.MAX).val = 2 ^ 64 - 1 := by
      rw [u64_cast_u128_val, u64_core_max_val]
    by_cases hgt : quot > UScalar.cast .U128 core.num.U64.MAX
    · simp only [hgt, ↓reduceIte, WP.spec_ok]
      right
      have hgt' : (UScalar.cast .U128 core.num.U64.MAX).val < quot.val := by
        simpa [gt_iff_lt] using hgt
      omega
    · simp only [hgt, ↓reduceIte, WP.spec_ok]
      have hle' : quot.val ≤ 2 ^ 64 - 1 := by
        have : ¬ ((UScalar.cast .U128 core.num.U64.MAX).val < quot.val) := by
          simpa [gt_iff_lt] using hgt
        omega
      refine ⟨hd_ne, ?_⟩
      rw [u128_cast_u64_val quot hle', hq_exact]

theorem mul_div_u64_zero_denom (a b : Std.U64) :
    mul_div_u64 a b 0#u64 = ok none := by
  unfold mul_div_u64; simp

theorem mul_div_u64_some_of_le (a b denom : Std.U64)
    (hd : denom.val ≠ 0) (hle : (a.val * b.val) / denom.val ≤ 2 ^ 64 - 1) :
    ∃ r, mul_div_u64 a b denom = ok (some r) ∧ r.val = (a.val * b.val) / denom.val := by
  rcases spec_iff_exists_ok.mp (mul_div_u64_spec a b denom) with ⟨o, ho, hspec⟩
  cases o with
  | none =>
    rcases hspec with h0 | hovf
    · exact absurd h0 hd
    · omega
  | some r => exact ⟨r, ho, hspec.2⟩

/-- When `b ≤ denom` and `denom ≠ 0`, `mul_div_u64 a b denom` ALWAYS succeeds with `r ≤ a`. -/
theorem mul_div_u64_le_left (a b denom : Std.U64)
    (hd : denom.val ≠ 0) (hb : b.val ≤ denom.val) :
    ∃ r, mul_div_u64 a b denom = ok (some r) ∧
      r.val = (a.val * b.val) / denom.val ∧ r.val ≤ a.val := by
  have hd_pos : 0 < denom.val := Nat.pos_of_ne_zero hd
  have hdiv_le : (a.val * b.val) / denom.val ≤ a.val := by
    have hmul : a.val * b.val ≤ a.val * denom.val := Nat.mul_le_mul_left a.val hb
    have hdiv := Nat.div_le_div_right (c := denom.val) hmul
    rwa [Nat.mul_div_cancel a.val hd_pos] at hdiv
  have ha_max := u64_val_le_max a
  rcases mul_div_u64_some_of_le a b denom hd (le_trans hdiv_le ha_max) with ⟨r, hr, hr_val⟩
  exact ⟨r, hr, hr_val, hr_val ▸ hdiv_le⟩

/-- When `a ≤ denom` and `denom ≠ 0`, `mul_div_u64 a b denom` ALWAYS succeeds with `r ≤ b`. -/
theorem mul_div_u64_le_right (a b denom : Std.U64)
    (hd : denom.val ≠ 0) (ha : a.val ≤ denom.val) :
    ∃ r, mul_div_u64 a b denom = ok (some r) ∧
      r.val = (a.val * b.val) / denom.val ∧ r.val ≤ b.val := by
  have hd_pos : 0 < denom.val := Nat.pos_of_ne_zero hd
  have hdiv_le : (a.val * b.val) / denom.val ≤ b.val := by
    rw [Nat.mul_comm]
    have hmul : b.val * a.val ≤ b.val * denom.val := Nat.mul_le_mul_left b.val ha
    have hdiv := Nat.div_le_div_right (c := denom.val) hmul
    rwa [Nat.mul_div_cancel b.val hd_pos] at hdiv
  have hb_max := u64_val_le_max b
  rcases mul_div_u64_some_of_le a b denom hd (le_trans hdiv_le hb_max) with ⟨r, hr, hr_val⟩
  exact ⟨r, hr, hr_val, hr_val ▸ hdiv_le⟩

/-- `mul_div_u64` is monotone in its first argument `a`. -/
theorem mul_div_u64_mono_left {a₁ a₂ b denom r₁ r₂ : Std.U64}
    (hle : a₁.val ≤ a₂.val)
    (h1 : mul_div_u64 a₁ b denom = ok (some r₁))
    (h2 : mul_div_u64 a₂ b denom = ok (some r₂)) :
    r₁.val ≤ r₂.val := by
  have hs1 := (WP.spec_ok _).mp (h1 ▸ mul_div_u64_spec a₁ b denom)
  have hs2 := (WP.spec_ok _).mp (h2 ▸ mul_div_u64_spec a₂ b denom)
  rw [hs1.2, hs2.2]
  exact Nat.div_le_div_right (Nat.mul_le_mul_right b.val hle)

/-- `mul_div_u64` is monotone in its second argument `b`. -/
theorem mul_div_u64_mono_right {a b₁ b₂ denom r₁ r₂ : Std.U64}
    (hle : b₁.val ≤ b₂.val)
    (h1 : mul_div_u64 a b₁ denom = ok (some r₁))
    (h2 : mul_div_u64 a b₂ denom = ok (some r₂)) :
    r₁.val ≤ r₂.val := by
  have hs1 := (WP.spec_ok _).mp (h1 ▸ mul_div_u64_spec a b₁ denom)
  have hs2 := (WP.spec_ok _).mp (h2 ▸ mul_div_u64_spec a b₂ denom)
  rw [hs1.2, hs2.2]
  exact Nat.div_le_div_right (Nat.mul_le_mul_left a.val hle)

/-- `mul_div_u64` is antitone in its positive denominator `denom`. -/
theorem mul_div_u64_antitone_denom {a b d₁ d₂ r₁ r₂ : Std.U64}
    (hle : d₁.val ≤ d₂.val)
    (h1 : mul_div_u64 a b d₁ = ok (some r₁))
    (h2 : mul_div_u64 a b d₂ = ok (some r₂)) :
    r₂.val ≤ r₁.val := by
  have hs1 := (WP.spec_ok _).mp (h1 ▸ mul_div_u64_spec a b d₁)
  have hs2 := (WP.spec_ok _).mp (h2 ▸ mul_div_u64_spec a b d₂)
  rw [hs1.2, hs2.2]
  exact Nat.div_le_div_left hle (Nat.pos_of_ne_zero hs1.1)

/-- `mul_div_u64` is commutative in its two numerator arguments. -/
theorem mul_div_u64_comm (a b denom : Std.U64) :
    mul_div_u64 a b denom = mul_div_u64 b a denom := by
  rcases spec_iff_exists_ok.mp (mul_div_u64_spec a b denom) with ⟨o1, ho1, hs1⟩
  rcases spec_iff_exists_ok.mp (mul_div_u64_spec b a denom) with ⟨o2, ho2, hs2⟩
  rw [ho1, ho2]
  congr 1
  cases o1 with
  | none =>
    cases o2 with
    | none => rfl
    | some r2 =>
      rcases hs1 with h0 | hovf
      · exact absurd h0 hs2.1
      · have := u64_val_le_max r2
        rw [Nat.mul_comm] at hovf
        omega
  | some r1 =>
    cases o2 with
    | none =>
      rcases hs2 with h0 | hovf
      · exact absurd h0 hs1.1
      · have := u64_val_le_max r1
        rw [Nat.mul_comm] at hovf
        omega
    | some r2 =>
      congr 1
      apply UScalar.eq_of_val_eq
      rw [hs1.2, hs2.2, Nat.mul_comm]

/-- `mul_div_u64 a denom denom = ok (some a)` for any nonzero `denom`. -/
theorem mul_div_u64_self (a denom : Std.U64) (hd : denom.val ≠ 0) :
    mul_div_u64 a denom denom = ok (some a) := by
  rcases mul_div_u64_le_left a denom denom hd (le_refl _) with ⟨r, hr, hr_val, _⟩
  rw [hr]
  congr 2
  apply UScalar.eq_of_val_eq
  rw [hr_val, Nat.mul_div_cancel a.val (Nat.pos_of_ne_zero hd)]

/-- `mul_div_u64 0 b denom = ok (some 0)` and `mul_div_u64 a 0 denom = ok (some 0)` for `denom ≠ 0`. -/
theorem mul_div_u64_zero (a b denom : Std.U64) (hd : denom.val ≠ 0) :
    mul_div_u64 0#u64 b denom = ok (some 0#u64) ∧
    mul_div_u64 a 0#u64 denom = ok (some 0#u64) := by
  have hz : (0#u64 : Std.U64).val = 0 := by decide
  constructor
  · rcases mul_div_u64_some_of_le 0#u64 b denom hd (by simp [hz]) with ⟨r, hr, hr_val⟩
    rw [hr]; congr 2; exact UScalar.eq_of_val_eq (by simp [hz] at hr_val; omega)
  · rcases mul_div_u64_some_of_le a 0#u64 denom hd (by simp [hz]) with ⟨r, hr, hr_val⟩
    rw [hr]; congr 2; exact UScalar.eq_of_val_eq (by simp [hz] at hr_val; omega)

/-! ## 3. `compute_task_payout` (v1) Verification -/

/-- Complete biconditional specification of `compute_task_payout`:
    returns `ok none` iff inputs violate `max_score > 0`, `score ≤ max_score`,
    or `fee_bps ≤ MAX_PROTOCOL_FEE_BPS`; otherwise ALWAYS succeeds without
    underflow or overflow and yields exact closed-form payouts. -/
theorem compute_task_payout_spec
    (escrow score threshold max_score fee_bps : Std.U64) :
    compute_task_payout escrow score threshold max_score fee_bps ⦃ o =>
      match o with
      | none =>
          max_score.val = 0 ∨ max_score.val < score.val ∨
            MAX_PROTOCOL_FEE_BPS.val < fee_bps.val
      | some s =>
          max_score.val ≠ 0 ∧ score.val ≤ max_score.val ∧
          fee_bps.val ≤ MAX_PROTOCOL_FEE_BPS.val ∧
          s.payment_amount.val + s.fee_amount.val + s.client_refund.val = escrow.val ∧
          (if score.val < threshold.val then
            s.payment_amount = 0#u64 ∧ s.fee_amount = 0#u64 ∧ s.client_refund = escrow
          else
            let gross := (escrow.val * score.val) / max_score.val
            s.fee_amount.val = (gross * fee_bps.val) / BPS_DENOMINATOR.val ∧
            s.payment_amount.val = gross - s.fee_amount.val ∧
            s.client_refund.val = escrow.val - gross) ⦄ := by
  unfold compute_task_payout
  by_cases hm0 : max_score = 0#u64
  · simp only [hm0, ↓reduceIte, WP.spec_ok]
    left; decide
  · simp only [hm0, ↓reduceIte]
    have hm_ne : max_score.val ≠ 0 := by
      intro h; apply hm0
      have hz : (0#u64 : Std.U64).val = 0 := by decide
      exact UScalar.eq_of_val_eq (h.trans hz.symm)
    by_cases hsgt : score > max_score
    · simp only [hsgt, ↓reduceIte, WP.spec_ok]
      right; left; simpa [gt_iff_lt] using hsgt
    · simp only [hsgt, ↓reduceIte]
      have hs_le : score.val ≤ max_score.val := by
        have : ¬ (max_score.val < score.val) := by simpa [gt_iff_lt] using hsgt
        omega
      by_cases hfgt : fee_bps > MAX_PROTOCOL_FEE_BPS
      · simp only [hfgt, ↓reduceIte, WP.spec_ok]
        right; right; simpa [gt_iff_lt] using hfgt
      · simp only [hfgt, ↓reduceIte]
        have hf_le : fee_bps.val ≤ MAX_PROTOCOL_FEE_BPS.val := by
          have : ¬ (MAX_PROTOCOL_FEE_BPS.val < fee_bps.val) := by simpa [gt_iff_lt] using hfgt
          omega
        by_cases hlt : score < threshold
        · have hlt' : score.val < threshold.val := by simpa using hlt
          simp only [hlt, ↓reduceIte, WP.spec_ok, hlt']
          have hz : (0#u64 : Std.U64).val = 0 := by decide
          exact ⟨hm_ne, hs_le, hf_le, by rw [hz]; omega, trivial, trivial, trivial⟩
        · have hge' : ¬ (score.val < threshold.val) := by simpa using hlt
          simp only [hlt, ↓reduceIte]
          rcases mul_div_u64_le_left escrow score max_score hm_ne hs_le with
            ⟨gross, hgross_eq, hgross_val, hgross_le⟩
          rw [hgross_eq]
          simp only [bind_ok, core.option.Option.Insts.CoreOpsTry_traitTry.branch]
          have hbps_ne : BPS_DENOMINATOR.val ≠ 0 := by rw [bps_denom_val]; omega
          have hf_le_bps : fee_bps.val ≤ BPS_DENOMINATOR.val := by
            rw [bps_denom_val]; rw [max_fee_v1_val] at hf_le; omega
          rcases mul_div_u64_le_left gross fee_bps BPS_DENOMINATOR hbps_ne hf_le_bps with
            ⟨fee, hfee_eq, hfee_val, hfee_le⟩
          rw [hfee_eq]
          simp only [bind_ok, lift]
          rcases u64_checked_sub_some hfee_le with ⟨pay, hpay_eq, hpay_val⟩
          rw [hpay_eq]
          simp only [bind_ok]
          have hgross_max := u64_val_le_max gross
          rcases u64_checked_add_some (a := pay) (b := fee) (by omega) with ⟨tot, htot_eq, htot_val⟩
          rw [htot_eq]
          simp only [bind_ok]
          rcases u64_checked_sub_some (a := escrow) (b := tot) (by omega) with
            ⟨ref, href_eq, href_val⟩
          rw [href_eq]
          simp only [bind_ok, WP.spec_ok, hge', ↓reduceIte]
          refine ⟨hm_ne, hs_le, hf_le, by omega, ?_, ?_, ?_⟩
          · rw [hfee_val, hgross_val]
          · rw [hpay_val, hgross_val]
          · omega

/-- Exact lamport conservation for `compute_task_payout`:
    whenever `compute_task_payout` returns `some s`, `payment + fee + refund = escrow`. -/
theorem compute_task_payout_conservation
    {escrow score threshold max_score fee_bps : Std.U64} {s : TaskPayoutSplit}
    (h : compute_task_payout escrow score threshold max_score fee_bps = ok (some s)) :
    s.payment_amount.val + s.fee_amount.val + s.client_refund.val = escrow.val := by
  have hs := (WP.spec_ok _).mp (h ▸ compute_task_payout_spec escrow score threshold max_score fee_bps)
  exact hs.2.2.2.1

/-- Totality on all valid inputs (including `escrow = u64::MAX`): never overflows or underflows. -/
theorem compute_task_payout_total_valid
    (escrow score threshold max_score fee_bps : Std.U64)
    (hm : max_score.val ≠ 0) (hs : score.val ≤ max_score.val)
    (hf : fee_bps.val ≤ MAX_PROTOCOL_FEE_BPS.val) :
    ∃ s, compute_task_payout escrow score threshold max_score fee_bps = ok (some s) ∧
      s.payment_amount.val + s.fee_amount.val + s.client_refund.val = escrow.val := by
  rcases spec_iff_exists_ok.mp
    (compute_task_payout_spec escrow score threshold max_score fee_bps) with ⟨o, ho, hspec⟩
  cases o with
  | none => omega
  | some s => exact ⟨s, ho, hspec.2.2.2.1⟩

/-- Below-threshold behavior: 0 payment, 0 fee, 100% client refund. -/
theorem compute_task_payout_below_threshold
    (escrow score threshold max_score fee_bps : Std.U64)
    (hm : max_score.val ≠ 0) (hs : score.val ≤ max_score.val)
    (hf : fee_bps.val ≤ MAX_PROTOCOL_FEE_BPS.val)
    (hbelow : score.val < threshold.val) :
    compute_task_payout escrow score threshold max_score fee_bps =
      ok (some { payment_amount := 0#u64, fee_amount := 0#u64, client_refund := escrow }) := by
  rcases spec_iff_exists_ok.mp
    (compute_task_payout_spec escrow score threshold max_score fee_bps) with ⟨o, ho, hspec⟩
  cases o with
  | none => omega
  | some s =>
    rw [ho]
    have hb := hspec.2.2.2.2
    simp only [hbelow, ↓reduceIte] at hb
    cases s
    simp only at hb
    rcases hb with ⟨rfl, rfl, rfl⟩
    rfl

/-- Zero-score behavior: 0 payment, 0 fee, 100% client refund (for ANY `threshold`, even `0`). -/
theorem compute_task_payout_zero_score
    (escrow threshold max_score fee_bps : Std.U64)
    (hm : max_score.val ≠ 0) (hf : fee_bps.val ≤ MAX_PROTOCOL_FEE_BPS.val) :
    compute_task_payout escrow 0#u64 threshold max_score fee_bps =
      ok (some { payment_amount := 0#u64, fee_amount := 0#u64, client_refund := escrow }) := by
  have hz : (0#u64 : Std.U64).val = 0 := by decide
  rcases spec_iff_exists_ok.mp
    (compute_task_payout_spec escrow 0#u64 threshold max_score fee_bps) with ⟨o, ho, hspec⟩
  cases o with
  | none => omega
  | some s =>
    rw [ho]
    have hb := hspec.2.2.2.2
    cases s with | mk p f r =>
    simp only at hb ⊢
    by_cases hlt : (0#u64 : Std.U64).val < threshold.val
    · simp only [hlt, ↓reduceIte] at hb
      rcases hb with ⟨rfl, rfl, rfl⟩
      rfl
    · simp only [hlt, ↓reduceIte] at hb
      rcases hb with ⟨hf_eq, hp_eq, hr_eq⟩
      simp only [hz, Nat.mul_zero, Nat.zero_mul, Nat.zero_div, Nat.zero_sub, Nat.sub_zero] at hf_eq hp_eq hr_eq
      have hp0 : p = 0#u64 := UScalar.eq_of_val_eq (by omega)
      have hf0 : f = 0#u64 := UScalar.eq_of_val_eq (by omega)
      have hr0 : r = escrow := UScalar.eq_of_val_eq (by omega)
      rw [hp0, hf0, hr0]

/-- Fee bounds for `compute_task_payout`:
    fee is bounded by `⌊escrow * MAX_PROTOCOL_FEE_BPS / BPS_DENOMINATOR⌋`,
    by `escrow`, and is at most 10% of gross payout (`fee * 10 ≤ payment + fee`). -/
theorem compute_task_payout_fee_bounds
    {escrow score threshold max_score fee_bps : Std.U64} {s : TaskPayoutSplit}
    (h : compute_task_payout escrow score threshold max_score fee_bps = ok (some s)) :
    s.fee_amount.val ≤ (escrow.val * MAX_PROTOCOL_FEE_BPS.val) / BPS_DENOMINATOR.val ∧
    s.fee_amount.val ≤ escrow.val ∧
    s.fee_amount.val * 10 ≤ s.payment_amount.val + s.fee_amount.val := by
  have hs := (WP.spec_ok _).mp (h ▸ compute_task_payout_spec escrow score threshold max_score fee_bps)
  rcases hs with ⟨hm_ne, hs_le, hf_le, hcons, hbr⟩
  have hbps := bps_denom_val
  have hmf := max_fee_v1_val
  by_cases hlt : score.val < threshold.val
  · simp only [hlt, ↓reduceIte] at hbr
    rcases hbr with ⟨hp, hf, _⟩
    have hz : (0#u64 : Std.U64).val = 0 := by decide
    rw [hf, hz]
    exact ⟨Nat.zero_le _, Nat.zero_le _, by omega⟩
  · simp only [hlt, ↓reduceIte] at hbr
    rcases hbr with ⟨hf_eq, hp_eq, _⟩
    set gross := (escrow.val * score.val) / max_score.val
    have hgross_le : gross ≤ escrow.val := by
      have hmul : escrow.val * score.val ≤ escrow.val * max_score.val :=
        Nat.mul_le_mul_left escrow.val hs_le
      have hdiv := Nat.div_le_div_right (c := max_score.val) hmul
      rwa [Nat.mul_div_cancel escrow.val (Nat.pos_of_ne_zero hm_ne)] at hdiv
    have hf_bound : s.fee_amount.val ≤ (escrow.val * MAX_PROTOCOL_FEE_BPS.val) / BPS_DENOMINATOR.val := by
      rw [hf_eq]
      exact Nat.div_le_div_right (Nat.mul_le_mul hgross_le hf_le)
    have hf_le_gross : s.fee_amount.val ≤ gross := by
      rw [hf_eq, hbps]
      have : gross * fee_bps.val ≤ gross * 10000 := Nat.mul_le_mul_left gross (by omega)
      have hdiv := Nat.div_le_div_right (c := 10000) this
      rwa [Nat.mul_div_cancel gross (by omega)] at hdiv
    have h10 : s.fee_amount.val * 10 ≤ gross := by
      rw [hf_eq, hbps]
      have hdm : ((gross * fee_bps.val) / 10000) * 10000 ≤ gross * fee_bps.val :=
        Nat.div_mul_le_self (gross * fee_bps.val) 10000
      have hmul : gross * fee_bps.val ≤ gross * 1000 := Nat.mul_le_mul_left gross (by omega)
      omega
    exact ⟨hf_bound, le_trans hf_le_gross hgross_le, by omega⟩

/-- Monotonicity of `compute_task_payout` in `score`:
    higher score yields higher (or equal) gross payout, fee, and worker payment,
    and lower (or equal) client refund. -/
theorem compute_task_payout_mono_score
    {escrow score₁ score₂ threshold max_score fee_bps : Std.U64}
    {s₁ s₂ : TaskPayoutSplit}
    (hle : score₁.val ≤ score₂.val)
    (h1 : compute_task_payout escrow score₁ threshold max_score fee_bps = ok (some s₁))
    (h2 : compute_task_payout escrow score₂ threshold max_score fee_bps = ok (some s₂)) :
    s₁.payment_amount.val + s₁.fee_amount.val ≤ s₂.payment_amount.val + s₂.fee_amount.val ∧
    s₁.fee_amount.val ≤ s₂.fee_amount.val ∧
    s₁.payment_amount.val ≤ s₂.payment_amount.val ∧
    s₂.client_refund.val ≤ s₁.client_refund.val := by
  have hs1 := (WP.spec_ok _).mp (h1 ▸ compute_task_payout_spec escrow score₁ threshold max_score fee_bps)
  have hs2 := (WP.spec_ok _).mp (h2 ▸ compute_task_payout_spec escrow score₂ threshold max_score fee_bps)
  rcases hs1 with ⟨hm_ne, hs1_le, hf_le, hcons1, hbr1⟩
  rcases hs2 with ⟨_, hs2_le, _, hcons2, hbr2⟩
  have hbps := bps_denom_val
  have hmf := max_fee_v1_val
  have hz : (0#u64 : Std.U64).val = 0 := by decide
  by_cases hlt1 : score₁.val < threshold.val
  · simp only [hlt1, ↓reduceIte] at hbr1
    rcases hbr1 with ⟨hp1, hf1, hr1⟩
    rw [hp1, hf1, hr1, hz]
    omega
  · have hlt2 : ¬ (score₂.val < threshold.val) := by omega
    simp only [hlt1, ↓reduceIte] at hbr1
    simp only [hlt2, ↓reduceIte] at hbr2
    rcases hbr1 with ⟨hf1_eq, hp1_eq, hr1_eq⟩
    rcases hbr2 with ⟨hf2_eq, hp2_eq, hr2_eq⟩
    set g₁ := (escrow.val * score₁.val) / max_score.val
    set g₂ := (escrow.val * score₂.val) / max_score.val
    have hg_le : g₁ ≤ g₂ :=
      Nat.div_le_div_right (Nat.mul_le_mul_left escrow.val hle)
    have hf_mono : s₁.fee_amount.val ≤ s₂.fee_amount.val := by
      rw [hf1_eq, hf2_eq]
      exact Nat.div_le_div_right (Nat.mul_le_mul_right fee_bps.val hg_le)
    have hp_mono : s₁.payment_amount.val ≤ s₂.payment_amount.val := by
      rw [hp1_eq, hp2_eq, hf1_eq, hf2_eq]
      exact sub_mul_div_mono hg_le (by omega) (by omega)
    have hf1_le_g1 : s₁.fee_amount.val ≤ g₁ := by
      rw [hf1_eq, hbps]
      have : g₁ * fee_bps.val ≤ g₁ * 10000 := Nat.mul_le_mul_left g₁ (by omega)
      have hdiv := Nat.div_le_div_right (c := 10000) this
      rwa [Nat.mul_div_cancel g₁ (by omega)] at hdiv
    have hf2_le_g2 : s₂.fee_amount.val ≤ g₂ := by
      rw [hf2_eq, hbps]
      have : g₂ * fee_bps.val ≤ g₂ * 10000 := Nat.mul_le_mul_left g₂ (by omega)
      have hdiv := Nat.div_le_div_right (c := 10000) this
      rwa [Nat.mul_div_cancel g₂ (by omega)] at hdiv
    exact ⟨by omega, hf_mono, hp_mono, by omega⟩

/-- Monotonicity of `compute_task_payout` in `escrow`:
    larger escrow yields larger (or equal) gross payout, fee, worker payment, AND client refund. -/
theorem compute_task_payout_mono_escrow
    {escrow₁ escrow₂ score threshold max_score fee_bps : Std.U64}
    {s₁ s₂ : TaskPayoutSplit}
    (hle : escrow₁.val ≤ escrow₂.val)
    (h1 : compute_task_payout escrow₁ score threshold max_score fee_bps = ok (some s₁))
    (h2 : compute_task_payout escrow₂ score threshold max_score fee_bps = ok (some s₂)) :
    s₁.payment_amount.val + s₁.fee_amount.val ≤ s₂.payment_amount.val + s₂.fee_amount.val ∧
    s₁.fee_amount.val ≤ s₂.fee_amount.val ∧
    s₁.payment_amount.val ≤ s₂.payment_amount.val ∧
    s₁.client_refund.val ≤ s₂.client_refund.val := by
  have hs1 := (WP.spec_ok _).mp (h1 ▸ compute_task_payout_spec escrow₁ score threshold max_score fee_bps)
  have hs2 := (WP.spec_ok _).mp (h2 ▸ compute_task_payout_spec escrow₂ score threshold max_score fee_bps)
  rcases hs1 with ⟨hm_ne, hs_le, hf_le, hcons1, hbr1⟩
  rcases hs2 with ⟨_, _, _, hcons2, hbr2⟩
  have hbps := bps_denom_val
  have hmf := max_fee_v1_val
  by_cases hlt : score.val < threshold.val
  · simp only [hlt, ↓reduceIte] at hbr1 hbr2
    rcases hbr1 with ⟨hp1, hf1, hr1⟩
    rcases hbr2 with ⟨hp2, hf2, hr2⟩
    rw [hp1, hf1, hr1, hp2, hf2, hr2]
    exact ⟨le_refl _, le_refl _, le_refl _, hle⟩
  · simp only [hlt, ↓reduceIte] at hbr1 hbr2
    rcases hbr1 with ⟨hf1_eq, hp1_eq, hr1_eq⟩
    rcases hbr2 with ⟨hf2_eq, hp2_eq, hr2_eq⟩
    set g₁ := (escrow₁.val * score.val) / max_score.val
    set g₂ := (escrow₂.val * score.val) / max_score.val
    have hg_le : g₁ ≤ g₂ := Nat.div_le_div_right (Nat.mul_le_mul_right score.val hle)
    have hf_mono : s₁.fee_amount.val ≤ s₂.fee_amount.val := by
      rw [hf1_eq, hf2_eq]; exact Nat.div_le_div_right (Nat.mul_le_mul_right fee_bps.val hg_le)
    have hp_mono : s₁.payment_amount.val ≤ s₂.payment_amount.val := by
      rw [hp1_eq, hp2_eq, hf1_eq, hf2_eq]
      exact sub_mul_div_mono hg_le (by omega) (by omega)
    have hr_mono : s₁.client_refund.val ≤ s₂.client_refund.val := by
      rw [hr1_eq, hr2_eq]
      exact sub_mul_div_mono hle hs_le (Nat.pos_of_ne_zero hm_ne)
    exact ⟨by omega, hf_mono, hp_mono, hr_mono⟩

/-! ## 4. `compute_task_payout_v2` Verification -/

/-- Complete biconditional specification of `compute_task_payout_v2`:
    returns `ok none` iff `score > MAX_SCORE_V2`, `threshold > MAX_SCORE_V2`,
    or `fee_bps > MAX_PROTOCOL_FEE_BPS_V2`; otherwise ALWAYS succeeds without
    underflow or overflow and yields exact closed-form payouts. -/
theorem compute_task_payout_v2_spec
    (reward score threshold fee_bps : Std.U64) :
    compute_task_payout_v2 reward score threshold fee_bps ⦃ o =>
      match o with
      | none =>
          MAX_SCORE_V2.val < score.val ∨ MAX_SCORE_V2.val < threshold.val ∨
            MAX_PROTOCOL_FEE_BPS_V2.val < fee_bps.val
      | some s =>
          score.val ≤ MAX_SCORE_V2.val ∧ threshold.val ≤ MAX_SCORE_V2.val ∧
          fee_bps.val ≤ MAX_PROTOCOL_FEE_BPS_V2.val ∧
          s.payment_amount.val + s.fee_amount.val + s.client_refund.val = reward.val ∧
          (if score.val < threshold.val ∨ threshold.val = MAX_SCORE_V2.val then
            s.payment_amount = 0#u64 ∧ s.fee_amount = 0#u64 ∧ s.client_refund = reward
          else
            let gross :=
              (reward.val * (score.val - threshold.val)) / (MAX_SCORE_V2.val - threshold.val)
            s.fee_amount.val = (gross * fee_bps.val) / BPS_DENOMINATOR.val ∧
            s.payment_amount.val = gross - s.fee_amount.val ∧
            s.client_refund.val = reward.val - gross) ⦄ := by
  unfold compute_task_payout_v2
  by_cases hsgt : score > MAX_SCORE_V2
  · simp only [hsgt, ↓reduceIte, WP.spec_ok]
    left; simpa [gt_iff_lt] using hsgt
  · simp only [hsgt, ↓reduceIte]
    have hs_le : score.val ≤ MAX_SCORE_V2.val := by
      have : ¬ (MAX_SCORE_V2.val < score.val) := by simpa [gt_iff_lt] using hsgt
      omega
    by_cases htgt : threshold > MAX_SCORE_V2
    · simp only [htgt, ↓reduceIte, WP.spec_ok]
      right; left; simpa [gt_iff_lt] using htgt
    · simp only [htgt, ↓reduceIte]
      have ht_le : threshold.val ≤ MAX_SCORE_V2.val := by
        have : ¬ (MAX_SCORE_V2.val < threshold.val) := by simpa [gt_iff_lt] using htgt
        omega
      by_cases hfgt : fee_bps > MAX_PROTOCOL_FEE_BPS_V2
      · simp only [hfgt, ↓reduceIte, WP.spec_ok]
        right; right; simpa [gt_iff_lt] using hfgt
      · simp only [hfgt, ↓reduceIte]
        have hf_le : fee_bps.val ≤ MAX_PROTOCOL_FEE_BPS_V2.val := by
          have : ¬ (MAX_PROTOCOL_FEE_BPS_V2.val < fee_bps.val) := by simpa [gt_iff_lt] using hfgt
          omega
        by_cases hlt : score < threshold
        · have hlt' : score.val < threshold.val := by simpa using hlt
          simp only [hlt, ↓reduceIte, WP.spec_ok, hlt', true_or]
          have hz : (0#u64 : Std.U64).val = 0 := by decide
          exact ⟨hs_le, ht_le, hf_le, by rw [hz]; omega, trivial, trivial, trivial⟩
        · have hge' : threshold.val ≤ score.val := by
            have : ¬ (score.val < threshold.val) := by simpa using hlt
            omega
          simp only [hlt, ↓reduceIte, lift, bind_ok]
          rcases u64_checked_sub_some ht_le with ⟨srange, hsrange_eq, hsrange_val⟩
          rw [hsrange_eq]
          simp only [core.option.Option.Insts.CoreOpsTry_traitTry.branch, bind_ok]
          by_cases hsr0 : srange = 0#u64
          · simp only [hsr0, ↓reduceIte, WP.spec_ok]
            have hz : (0#u64 : Std.U64).val = 0 := by decide
            have hteq : threshold.val = MAX_SCORE_V2.val := by
              have : srange.val = 0 := by rw [hsr0]; exact hz
              omega
            simp only [hteq, or_true, ↓reduceIte]
            exact ⟨hs_le, le_refl _, hf_le, by rw [hz]; omega, trivial, trivial, trivial⟩
          · simp only [hsr0, ↓reduceIte]
            have hsr_ne : srange.val ≠ 0 := by
              intro h; apply hsr0
              have hz : (0#u64 : Std.U64).val = 0 := by decide
              exact UScalar.eq_of_val_eq (h.trans hz.symm)
            have ht_ne : threshold.val ≠ MAX_SCORE_V2.val := by omega
            rcases u64_checked_sub_some hge' with ⟨sabove, hsabove_eq, hsabove_val⟩
            rw [hsabove_eq]
            simp only [bind_ok]
            have hsa_le_sr : sabove.val ≤ srange.val := by omega
            rcases mul_div_u64_le_left reward sabove srange hsr_ne hsa_le_sr with
              ⟨gross, hgross_eq, hgross_val, hgross_le⟩
            rw [hgross_eq]
            simp only [bind_ok]
            have hbps_ne : BPS_DENOMINATOR.val ≠ 0 := by rw [bps_denom_val]; omega
            have hf_le_bps : fee_bps.val ≤ BPS_DENOMINATOR.val := by
              rw [bps_denom_val]; rw [max_fee_v2_val] at hf_le; omega
            rcases mul_div_u64_le_left gross fee_bps BPS_DENOMINATOR hbps_ne hf_le_bps with
              ⟨fee, hfee_eq, hfee_val, hfee_le⟩
            rw [hfee_eq]
            simp only [bind_ok]
            rcases u64_checked_sub_some hfee_le with ⟨pay, hpay_eq, hpay_val⟩
            rw [hpay_eq]
            simp only [bind_ok]
            have hgross_max := u64_val_le_max gross
            rcases u64_checked_add_some (a := pay) (b := fee) (by omega) with ⟨tot, htot_eq, htot_val⟩
            rw [htot_eq]
            simp only [bind_ok]
            rcases u64_checked_sub_some (a := reward) (b := tot) (by omega) with
              ⟨ref, href_eq, href_val⟩
            rw [href_eq]
            simp only [bind_ok, WP.spec_ok]
            have hcond : ¬ (score.val < threshold.val ∨ threshold.val = MAX_SCORE_V2.val) := by omega
            simp only [hcond, ↓reduceIte]
            refine ⟨hs_le, ht_le, hf_le, by omega, ?_, ?_, ?_⟩
            · rw [hfee_val, hgross_val, hsabove_val, hsrange_val]
            · rw [hpay_val, hgross_val, hsabove_val, hsrange_val]
            · have hrg : ref.val = reward.val - gross.val := by omega
              rw [hrg, hgross_val, hsabove_val, hsrange_val]

/-- Exact lamport conservation for `compute_task_payout_v2`. -/
theorem compute_task_payout_v2_conservation
    {reward score threshold fee_bps : Std.U64} {s : TaskPayoutSplit}
    (h : compute_task_payout_v2 reward score threshold fee_bps = ok (some s)) :
    s.payment_amount.val + s.fee_amount.val + s.client_refund.val = reward.val := by
  have hs := (WP.spec_ok _).mp (h ▸ compute_task_payout_v2_spec reward score threshold fee_bps)
  exact hs.2.2.2.1

/-- Totality of `compute_task_payout_v2` on all valid inputs (including `u64::MAX`). -/
theorem compute_task_payout_v2_total_valid
    (reward score threshold fee_bps : Std.U64)
    (hs : score.val ≤ MAX_SCORE_V2.val) (ht : threshold.val ≤ MAX_SCORE_V2.val)
    (hf : fee_bps.val ≤ MAX_PROTOCOL_FEE_BPS_V2.val) :
    ∃ s, compute_task_payout_v2 reward score threshold fee_bps = ok (some s) ∧
      s.payment_amount.val + s.fee_amount.val + s.client_refund.val = reward.val := by
  rcases spec_iff_exists_ok.mp
    (compute_task_payout_v2_spec reward score threshold fee_bps) with ⟨o, ho, hspec⟩
  cases o with
  | none => omega
  | some s => exact ⟨s, ho, hspec.2.2.2.1⟩

/-- Below or at threshold (`score ≤ threshold`), `compute_task_payout_v2` pays 0 and refunds 100%. -/
theorem compute_task_payout_v2_at_or_below_threshold
    (reward score threshold fee_bps : Std.U64)
    (hs : score.val ≤ MAX_SCORE_V2.val) (ht : threshold.val ≤ MAX_SCORE_V2.val)
    (hf : fee_bps.val ≤ MAX_PROTOCOL_FEE_BPS_V2.val)
    (hle : score.val ≤ threshold.val) :
    compute_task_payout_v2 reward score threshold fee_bps =
      ok (some { payment_amount := 0#u64, fee_amount := 0#u64, client_refund := reward }) := by
  rcases spec_iff_exists_ok.mp
    (compute_task_payout_v2_spec reward score threshold fee_bps) with ⟨o, ho, hspec⟩
  cases o with
  | none => omega
  | some s =>
    rw [ho]
    have hbr := hspec.2.2.2.2
    cases s with | mk p f r =>
    simp only at hbr ⊢
    by_cases hc : score.val < threshold.val ∨ threshold.val = MAX_SCORE_V2.val
    · simp only [hc, ↓reduceIte] at hbr
      rcases hbr with ⟨rfl, rfl, rfl⟩; rfl
    · simp only [hc, ↓reduceIte] at hbr
      rcases hbr with ⟨hf_eq, hp_eq, hr_eq⟩
      have hsub0 : score.val - threshold.val = 0 := by omega
      simp only [hsub0, Nat.mul_zero, Nat.zero_mul, Nat.zero_div, Nat.zero_sub, Nat.sub_zero] at hf_eq hp_eq hr_eq
      have hz : (0#u64 : Std.U64).val = 0 := by decide
      rw [UScalar.eq_of_val_eq (by omega : p.val = (0#u64 : Std.U64).val),
          UScalar.eq_of_val_eq (by omega : f.val = (0#u64 : Std.U64).val),
          UScalar.eq_of_val_eq (by omega : r.val = reward.val)]

/-- At `score = MAX_SCORE_V2` with `threshold < MAX_SCORE_V2`, `client_refund = 0` and 100% is disbursed. -/
theorem compute_task_payout_v2_max_score_full_disbursement
    (reward threshold fee_bps : Std.U64)
    (ht : threshold.val < MAX_SCORE_V2.val)
    (hf : fee_bps.val ≤ MAX_PROTOCOL_FEE_BPS_V2.val) :
    ∃ s, compute_task_payout_v2 reward MAX_SCORE_V2 threshold fee_bps = ok (some s) ∧
      s.client_refund = 0#u64 ∧ s.payment_amount.val + s.fee_amount.val = reward.val := by
  rcases spec_iff_exists_ok.mp
    (compute_task_payout_v2_spec reward MAX_SCORE_V2 threshold fee_bps) with ⟨o, ho, hspec⟩
  cases o with
  | none => omega
  | some s =>
    have hbr := hspec.2.2.2.2
    have hnc : ¬ (MAX_SCORE_V2.val < threshold.val ∨ threshold.val = MAX_SCORE_V2.val) := by omega
    simp only [hnc, ↓reduceIte] at hbr
    rcases hbr with ⟨_, _, hr_eq⟩
    have hdiv : (reward.val * (MAX_SCORE_V2.val - threshold.val)) /
        (MAX_SCORE_V2.val - threshold.val) = reward.val :=
      Nat.mul_div_cancel reward.val (by omega)
    rw [hdiv, Nat.sub_self] at hr_eq
    have hz : (0#u64 : Std.U64).val = 0 := by decide
    have hr0 : s.client_refund = 0#u64 := UScalar.eq_of_val_eq (by omega)
    exact ⟨s, ho, hr0, by have hcons := hspec.2.2.2.1; omega⟩

/-- Fee bounds for `compute_task_payout_v2`:
    fee ≤ `⌊reward * 2500 / 10000⌋`, fee ≤ `reward`, and `fee * 4 ≤ payment + fee` (≤ 25% of gross). -/
theorem compute_task_payout_v2_fee_bounds
    {reward score threshold fee_bps : Std.U64} {s : TaskPayoutSplit}
    (h : compute_task_payout_v2 reward score threshold fee_bps = ok (some s)) :
    s.fee_amount.val ≤ (reward.val * MAX_PROTOCOL_FEE_BPS_V2.val) / BPS_DENOMINATOR.val ∧
    s.fee_amount.val ≤ reward.val ∧
    s.fee_amount.val * 4 ≤ s.payment_amount.val + s.fee_amount.val := by
  have hs := (WP.spec_ok _).mp (h ▸ compute_task_payout_v2_spec reward score threshold fee_bps)
  rcases hs with ⟨hs_le, ht_le, hf_le, hcons, hbr⟩
  have hbps := bps_denom_val
  have hmf := max_fee_v2_val
  by_cases hc : score.val < threshold.val ∨ threshold.val = MAX_SCORE_V2.val
  · simp only [hc, ↓reduceIte] at hbr
    rcases hbr with ⟨_, hf, _⟩
    have hz : (0#u64 : Std.U64).val = 0 := by decide
    rw [hf, hz]
    exact ⟨Nat.zero_le _, Nat.zero_le _, by omega⟩
  · simp only [hc, ↓reduceIte] at hbr
    rcases hbr with ⟨hf_eq, hp_eq, _⟩
    set gross := (reward.val * (score.val - threshold.val)) / (MAX_SCORE_V2.val - threshold.val)
    have hgross_le : gross ≤ reward.val := by
      have hmul : reward.val * (score.val - threshold.val) ≤
          reward.val * (MAX_SCORE_V2.val - threshold.val) :=
        Nat.mul_le_mul_left reward.val (by omega)
      have hdiv := Nat.div_le_div_right (c := MAX_SCORE_V2.val - threshold.val) hmul
      rwa [Nat.mul_div_cancel reward.val (by omega)] at hdiv
    have hf_bound : s.fee_amount.val ≤ (reward.val * MAX_PROTOCOL_FEE_BPS_V2.val) / BPS_DENOMINATOR.val := by
      rw [hf_eq]
      exact Nat.div_le_div_right (Nat.mul_le_mul hgross_le hf_le)
    have hf_le_gross : s.fee_amount.val ≤ gross := by
      rw [hf_eq, hbps]
      have : gross * fee_bps.val ≤ gross * 10000 := Nat.mul_le_mul_left gross (by omega)
      have hdiv := Nat.div_le_div_right (c := 10000) this
      rwa [Nat.mul_div_cancel gross (by omega)] at hdiv
    have h4 : s.fee_amount.val * 4 ≤ gross := by
      rw [hf_eq, hbps]
      have hdm : ((gross * fee_bps.val) / 10000) * 10000 ≤ gross * fee_bps.val :=
        Nat.div_mul_le_self (gross * fee_bps.val) 10000
      have hmul : gross * fee_bps.val ≤ gross * 2500 := Nat.mul_le_mul_left gross (by omega)
      omega
    exact ⟨hf_bound, le_trans hf_le_gross hgross_le, by omega⟩

/-- Monotonicity of `compute_task_payout_v2` in `score`:
    higher score yields higher (or equal) gross payout, fee, and worker payment,
    and lower (or equal) client refund. -/
theorem compute_task_payout_v2_mono_score
    {reward score₁ score₂ threshold fee_bps : Std.U64}
    {s₁ s₂ : TaskPayoutSplit}
    (hle : score₁.val ≤ score₂.val)
    (h1 : compute_task_payout_v2 reward score₁ threshold fee_bps = ok (some s₁))
    (h2 : compute_task_payout_v2 reward score₂ threshold fee_bps = ok (some s₂)) :
    s₁.payment_amount.val + s₁.fee_amount.val ≤ s₂.payment_amount.val + s₂.fee_amount.val ∧
    s₁.fee_amount.val ≤ s₂.fee_amount.val ∧
    s₁.payment_amount.val ≤ s₂.payment_amount.val ∧
    s₂.client_refund.val ≤ s₁.client_refund.val := by
  have hs1 := (WP.spec_ok _).mp (h1 ▸ compute_task_payout_v2_spec reward score₁ threshold fee_bps)
  have hs2 := (WP.spec_ok _).mp (h2 ▸ compute_task_payout_v2_spec reward score₂ threshold fee_bps)
  rcases hs1 with ⟨hs1_le, ht_le, hf_le, hcons1, hbr1⟩
  rcases hs2 with ⟨hs2_le, _, _, hcons2, hbr2⟩
  have hbps := bps_denom_val
  have hmf := max_fee_v2_val
  have hz : (0#u64 : Std.U64).val = 0 := by decide
  by_cases hc1 : score₁.val < threshold.val ∨ threshold.val = MAX_SCORE_V2.val
  · simp only [hc1, ↓reduceIte] at hbr1
    rcases hbr1 with ⟨hp1, hf1, hr1⟩
    rw [hp1, hf1, hr1, hz]; omega
  · have hc2 : ¬ (score₂.val < threshold.val ∨ threshold.val = MAX_SCORE_V2.val) := by omega
    simp only [hc1, ↓reduceIte] at hbr1
    simp only [hc2, ↓reduceIte] at hbr2
    rcases hbr1 with ⟨hf1_eq, hp1_eq, hr1_eq⟩
    rcases hbr2 with ⟨hf2_eq, hp2_eq, hr2_eq⟩
    set g₁ := (reward.val * (score₁.val - threshold.val)) / (MAX_SCORE_V2.val - threshold.val)
    set g₂ := (reward.val * (score₂.val - threshold.val)) / (MAX_SCORE_V2.val - threshold.val)
    have hg_le : g₁ ≤ g₂ :=
      Nat.div_le_div_right (Nat.mul_le_mul_left reward.val (by omega))
    have hf_mono : s₁.fee_amount.val ≤ s₂.fee_amount.val := by
      rw [hf1_eq, hf2_eq]
      exact Nat.div_le_div_right (Nat.mul_le_mul_right fee_bps.val hg_le)
    have hp_mono : s₁.payment_amount.val ≤ s₂.payment_amount.val := by
      rw [hp1_eq, hp2_eq, hf1_eq, hf2_eq]
      exact sub_mul_div_mono hg_le (by omega) (by omega)
    have hf1_le_g1 : s₁.fee_amount.val ≤ g₁ := by
      rw [hf1_eq, hbps]
      have : g₁ * fee_bps.val ≤ g₁ * 10000 := Nat.mul_le_mul_left g₁ (by omega)
      have hdiv := Nat.div_le_div_right (c := 10000) this
      rwa [Nat.mul_div_cancel g₁ (by omega)] at hdiv
    have hf2_le_g2 : s₂.fee_amount.val ≤ g₂ := by
      rw [hf2_eq, hbps]
      have : g₂ * fee_bps.val ≤ g₂ * 10000 := Nat.mul_le_mul_left g₂ (by omega)
      have hdiv := Nat.div_le_div_right (c := 10000) this
      rwa [Nat.mul_div_cancel g₂ (by omega)] at hdiv
    exact ⟨by omega, hf_mono, hp_mono, by omega⟩

/-- Monotonicity of `compute_task_payout_v2` in `reward`:
    larger reward yields larger (or equal) gross payout, fee, worker payment, AND client refund. -/
theorem compute_task_payout_v2_mono_reward
    {reward₁ reward₂ score threshold fee_bps : Std.U64}
    {s₁ s₂ : TaskPayoutSplit}
    (hle : reward₁.val ≤ reward₂.val)
    (h1 : compute_task_payout_v2 reward₁ score threshold fee_bps = ok (some s₁))
    (h2 : compute_task_payout_v2 reward₂ score threshold fee_bps = ok (some s₂)) :
    s₁.payment_amount.val + s₁.fee_amount.val ≤ s₂.payment_amount.val + s₂.fee_amount.val ∧
    s₁.fee_amount.val ≤ s₂.fee_amount.val ∧
    s₁.payment_amount.val ≤ s₂.payment_amount.val ∧
    s₁.client_refund.val ≤ s₂.client_refund.val := by
  have hs1 := (WP.spec_ok _).mp (h1 ▸ compute_task_payout_v2_spec reward₁ score threshold fee_bps)
  have hs2 := (WP.spec_ok _).mp (h2 ▸ compute_task_payout_v2_spec reward₂ score threshold fee_bps)
  rcases hs1 with ⟨hs_le, ht_le, hf_le, hcons1, hbr1⟩
  rcases hs2 with ⟨_, _, _, hcons2, hbr2⟩
  have hbps := bps_denom_val
  have hmf := max_fee_v2_val
  by_cases hc : score.val < threshold.val ∨ threshold.val = MAX_SCORE_V2.val
  · simp only [hc, ↓reduceIte] at hbr1 hbr2
    rcases hbr1 with ⟨hp1, hf1, hr1⟩
    rcases hbr2 with ⟨hp2, hf2, hr2⟩
    rw [hp1, hf1, hr1, hp2, hf2, hr2]
    exact ⟨le_refl _, le_refl _, le_refl _, hle⟩
  · simp only [hc, ↓reduceIte] at hbr1 hbr2
    rcases hbr1 with ⟨hf1_eq, hp1_eq, hr1_eq⟩
    rcases hbr2 with ⟨hf2_eq, hp2_eq, hr2_eq⟩
    set g₁ := (reward₁.val * (score.val - threshold.val)) / (MAX_SCORE_V2.val - threshold.val)
    set g₂ := (reward₂.val * (score.val - threshold.val)) / (MAX_SCORE_V2.val - threshold.val)
    have hg_le : g₁ ≤ g₂ := Nat.div_le_div_right (Nat.mul_le_mul_right _ hle)
    have hf_mono : s₁.fee_amount.val ≤ s₂.fee_amount.val := by
      rw [hf1_eq, hf2_eq]; exact Nat.div_le_div_right (Nat.mul_le_mul_right fee_bps.val hg_le)
    have hp_mono : s₁.payment_amount.val ≤ s₂.payment_amount.val := by
      rw [hp1_eq, hp2_eq, hf1_eq, hf2_eq]
      exact sub_mul_div_mono hg_le (by omega) (by omega)
    have hr_mono : s₁.client_refund.val ≤ s₂.client_refund.val := by
      rw [hr1_eq, hr2_eq]
      exact sub_mul_div_mono hle (by omega) (by omega)
    exact ⟨by omega, hf_mono, hp_mono, hr_mono⟩

/-! ## 5. `compute_route_and_recoup` and `compute_mark_default` Verification -/

/-- Complete biconditional specification of `compute_route_and_recoup`. -/
theorem compute_route_and_recoup_spec
    (balance rent_floor advance_lamports recouped_lamports : Std.U64) :
    compute_route_and_recoup balance rent_floor advance_lamports recouped_lamports ⦃ o =>
      match o with
      | none => advance_lamports.val < recouped_lamports.val
      | some s =>
          recouped_lamports.val ≤ advance_lamports.val ∧
          s.to_backer.val = min (balance.val - rent_floor.val) (advance_lamports.val - recouped_lamports.val) ∧
          s.to_recipient.val = (balance.val - rent_floor.val) - s.to_backer.val ∧
          s.new_recouped.val = recouped_lamports.val + s.to_backer.val ∧
          s.remaining_balance.val = min balance.val rent_floor.val ∧
          s.to_backer.val + s.to_recipient.val + s.remaining_balance.val = balance.val ⦄ := by
  unfold compute_route_and_recoup
  simp only [lift, bind_ok]
  have hav_val := u64_saturating_sub_val balance rent_floor
  by_cases hlt : advance_lamports.val < recouped_lamports.val
  · rw [u64_checked_sub_none hlt]
    simp only [core.option.Option.Insts.CoreOpsTry_traitTry.branch, bind_ok,
      core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual, WP.spec_ok]
    exact hlt
  · have hle : recouped_lamports.val ≤ advance_lamports.val := by omega
    rcases u64_checked_sub_some hle with ⟨out, hout_eq, hout_val⟩
    rw [hout_eq]
    simp only [core.option.Option.Insts.CoreOpsTry_traitTry.branch, bind_ok]
    set avail := core.num.U64.saturating_sub balance rent_floor
    set tb := core.cmp.impls.OrdU64.min avail out
    have htb_val : tb.val = min avail.val out.val := core.cmp.impls.OrdU64.min_val avail out
    rcases u64_checked_sub_some (a := avail) (b := tb) (by omega) with ⟨tr, htr_eq, htr_val⟩
    rw [htr_eq]
    simp only [bind_ok]
    have hadv_max := u64_val_le_max advance_lamports
    rcases u64_checked_add_some (a := recouped_lamports) (b := tb) (by omega) with
      ⟨nr, hnr_eq, hnr_val⟩
    rw [hnr_eq]
    simp only [bind_ok]
    rcases u64_checked_sub_some (a := balance) (b := tb) (by omega) with ⟨ab, hab_eq, hab_val⟩
    rw [hab_eq]
    simp only [bind_ok]
    rcases u64_checked_sub_some (a := ab) (b := tr) (by omega) with ⟨rem, hrem_eq, hrem_val⟩
    rw [hrem_eq]
    simp only [bind_ok, WP.spec_ok]
    refine ⟨hle, ?_, ?_, ?_, ?_, ?_⟩ <;> omega

/-- Exact conservation, non-over-recoupment, rent-floor preservation, and backer-first priority
    for `compute_route_and_recoup`. -/
theorem compute_route_and_recoup_conservation_and_bounds
    {balance rent_floor advance_lamports recouped_lamports : Std.U64} {s : AdvanceSplit}
    (h : compute_route_and_recoup balance rent_floor advance_lamports recouped_lamports = ok (some s)) :
    s.to_backer.val + s.to_recipient.val + s.remaining_balance.val = balance.val ∧
    s.to_backer.val + s.to_recipient.val = balance.val - rent_floor.val ∧
    s.to_backer.val ≤ advance_lamports.val - recouped_lamports.val ∧
    recouped_lamports.val ≤ s.new_recouped.val ∧
    s.new_recouped.val ≤ advance_lamports.val ∧
    (rent_floor.val ≤ balance.val → s.remaining_balance = rent_floor) ∧
    (0 < s.to_recipient.val → s.new_recouped = advance_lamports) := by
  have hs := (WP.spec_ok _).mp
    (h ▸ compute_route_and_recoup_spec balance rent_floor advance_lamports recouped_lamports)
  rcases hs with ⟨hle, htb, htr, hnr, hrem, hcons⟩
  refine ⟨hcons, by omega, by omega, by omega, by omega, ?_, ?_⟩
  · intro hrf; exact UScalar.eq_of_val_eq (by omega)
  · intro hpos; exact UScalar.eq_of_val_eq (by omega)

/-- Already-recouped routing: when `recouped = advance`, 100% of available earnings route to recipient. -/
theorem compute_route_and_recoup_already_recouped
    (balance rent_floor advance_lamports : Std.U64) :
    ∃ s,
      compute_route_and_recoup balance rent_floor advance_lamports advance_lamports = ok (some s) ∧
      s.to_backer = 0#u64 ∧
      s.to_recipient.val = balance.val - rent_floor.val ∧
      s.new_recouped = advance_lamports ∧
      s.remaining_balance.val = min balance.val rent_floor.val := by
  rcases spec_iff_exists_ok.mp
    (compute_route_and_recoup_spec balance rent_floor advance_lamports advance_lamports) with
    ⟨o, ho, hspec⟩
  cases o with
  | none => omega
  | some s =>
    rcases hspec with ⟨_, htb, htr, hnr, hrem, _⟩
    have hz : (0#u64 : Std.U64).val = 0 := by decide
    exact ⟨s, ho, UScalar.eq_of_val_eq (by omega), by omega,
      UScalar.eq_of_val_eq (by omega), hrem⟩

/-- Complete biconditional specification of `compute_mark_default`. -/
theorem compute_mark_default_spec
    (balance rent_floor advance_lamports recouped_lamports : Std.U64) :
    compute_mark_default balance rent_floor advance_lamports recouped_lamports ⦃ o =>
      match o with
      | none =>
          advance_lamports.val ≤ recouped_lamports.val ∨
          advance_lamports.val - recouped_lamports.val ≤ balance.val - rent_floor.val
      | some s =>
          recouped_lamports.val < advance_lamports.val ∧
          balance.val - rent_floor.val < advance_lamports.val - recouped_lamports.val ∧
          s.to_backer.val = balance.val - rent_floor.val ∧
          s.to_recipient = 0#u64 ∧
          s.new_recouped.val = recouped_lamports.val + s.to_backer.val ∧
          s.new_recouped.val < advance_lamports.val ∧
          s.remaining_balance.val = min balance.val rent_floor.val ∧
          s.to_backer.val + s.to_recipient.val + s.remaining_balance.val = balance.val ⦄ := by
  unfold compute_mark_default
  simp only [lift, bind_ok]
  have hav_val := u64_saturating_sub_val balance rent_floor
  by_cases hlt : advance_lamports.val < recouped_lamports.val
  · rw [u64_checked_sub_none hlt]
    simp only [core.option.Option.Insts.CoreOpsTry_traitTry.branch, bind_ok,
      core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual, WP.spec_ok]
    left; omega
  · have hle : recouped_lamports.val ≤ advance_lamports.val := by omega
    rcases u64_checked_sub_some hle with ⟨out, hout_eq, hout_val⟩
    rw [hout_eq]
    simp only [core.option.Option.Insts.CoreOpsTry_traitTry.branch, bind_ok]
    have hz : (0#u64 : Std.U64).val = 0 := by decide
    by_cases hout0 : out = 0#u64
    · simp only [hout0, ↓reduceIte, WP.spec_ok]
      have : out.val = 0 := by rw [hout0]; exact hz
      left; omega
    · simp only [hout0, ↓reduceIte]
      have hout_ne : out.val ≠ 0 := by
        intro h; apply hout0; exact UScalar.eq_of_val_eq (h.trans hz.symm)
      set avail := core.num.U64.saturating_sub balance rent_floor
      by_cases hcov : avail ≥ out
      · simp only [hcov, ↓reduceIte, WP.spec_ok]
        have hcov' : out.val ≤ avail.val := by simpa [ge_iff_le] using hcov
        right; omega
      · simp only [hcov, ↓reduceIte]
        have hlt_cov : avail.val < out.val := by
          have : ¬ (out.val ≤ avail.val) := by simpa [ge_iff_le] using hcov
          omega
        rcases u64_checked_sub_some (a := avail) (b := avail) (le_refl _) with ⟨tr, htr_eq, htr_val⟩
        rw [htr_eq]
        simp only [bind_ok]
        have hadv_max := u64_val_le_max advance_lamports
        rcases u64_checked_add_some (a := recouped_lamports) (b := avail) (by omega) with
          ⟨nr, hnr_eq, hnr_val⟩
        rw [hnr_eq]
        simp only [bind_ok]
        rcases u64_checked_sub_some (a := balance) (b := avail) (by omega) with ⟨ab, hab_eq, hab_val⟩
        rw [hab_eq]
        simp only [bind_ok]
        rcases u64_checked_sub_some (a := ab) (b := tr) (by omega) with ⟨rem, hrem_eq, hrem_val⟩
        rw [hrem_eq]
        simp only [bind_ok, WP.spec_ok]
        have htr0 : tr = 0#u64 := UScalar.eq_of_val_eq (by omega)
        refine ⟨by omega, by omega, hav_val, htr0, by omega, by omega, by omega, by omega⟩

/-- Exact conservation and bounds for `compute_mark_default`. -/
theorem compute_mark_default_conservation_and_bounds
    {balance rent_floor advance_lamports recouped_lamports : Std.U64} {s : AdvanceSplit}
    (h : compute_mark_default balance rent_floor advance_lamports recouped_lamports = ok (some s)) :
    s.to_backer.val + s.to_recipient.val + s.remaining_balance.val = balance.val ∧
    s.to_recipient = 0#u64 ∧
    s.to_backer.val < advance_lamports.val - recouped_lamports.val ∧
    s.new_recouped.val < advance_lamports.val ∧
    (rent_floor.val ≤ balance.val → s.remaining_balance = rent_floor) := by
  have hs := (WP.spec_ok _).mp
    (h ▸ compute_mark_default_spec balance rent_floor advance_lamports recouped_lamports)
  rcases hs with ⟨hlt, hcov, htb, htr, hnr, hnr_lt, hrem, hcons⟩
  refine ⟨hcons, htr, by omega, hnr_lt, fun hrf => UScalar.eq_of_val_eq (by omega)⟩

/-- `SOL-02`/`LOW-03`: vaults whose available balance already covers remaining principal
    cannot default. -/
theorem compute_mark_default_rejects_covered
    (balance rent_floor advance_lamports recouped_lamports : Std.U64)
    (hcov : advance_lamports.val - recouped_lamports.val ≤ balance.val - rent_floor.val) :
    compute_mark_default balance rent_floor advance_lamports recouped_lamports = ok none := by
  rcases spec_iff_exists_ok.mp
    (compute_mark_default_spec balance rent_floor advance_lamports recouped_lamports) with
    ⟨o, ho, hspec⟩
  cases o with
  | none => exact ho
  | some s => omega

/-! ## 6. `compute_xleg_split` (v1) and `compute_xleg_split_v2` (v2) Verification -/

/-- Complete specification and per-leg conservation of `compute_xleg_split` (v1). -/
theorem compute_xleg_split_spec
    (stake tranche fee_bps : Std.U64) (seat_is_p1 : Bool) (outcome : XOutcome) :
    compute_xleg_split stake tranche fee_bps seat_is_p1 outcome ⦃ o =>
      match o with
      | none =>
          MAX_PROTOCOL_FEE_BPS.val < fee_bps.val ∨
          (2 ^ 64 - 1 < stake.val + tranche.val ∧
            ((outcome = .P1Wins ∧ seat_is_p1 = true) ∨
             (outcome = .P2Wins ∧ seat_is_p1 = false)))
      | some s =>
          fee_bps.val ≤ MAX_PROTOCOL_FEE_BPS.val ∧
          s.to_player.val + s.to_fee.val + s.to_prize.val +
            s.to_pool_reimburse.val + s.tranche_released.val =
            stake.val + tranche.val ∧
          s.to_fee.val ≤ (stake.val * MAX_PROTOCOL_FEE_BPS.val) / BPS_DENOMINATOR.val ∧
          s.to_fee.val ≤ stake.val ⦄ := by
  unfold compute_xleg_split
  by_cases hfgt : fee_bps > MAX_PROTOCOL_FEE_BPS
  · simp only [hfgt, ↓reduceIte, WP.spec_ok]
    left; simpa [gt_iff_lt] using hfgt
  · simp only [hfgt, ↓reduceIte]
    have hf_le : fee_bps.val ≤ MAX_PROTOCOL_FEE_BPS.val := by
      have : ¬ (MAX_PROTOCOL_FEE_BPS.val < fee_bps.val) := by simpa [gt_iff_lt] using hfgt
      omega
    have hbps := bps_denom_val
    have hmf := max_fee_v1_val
    have hbps_ne : BPS_DENOMINATOR.val ≠ 0 := by omega
    have hf_le_bps : fee_bps.val ≤ BPS_DENOMINATOR.val := by omega
    rcases mul_div_u64_le_left stake fee_bps BPS_DENOMINATOR hbps_ne hf_le_bps with
      ⟨fee_cut, hfc_eq, hfc_val, hfc_le⟩
    rw [hfc_eq]
    simp only [bind_ok, core.option.Option.Insts.CoreOpsTry_traitTry.branch, lift]
    rcases u64_checked_sub_some hfc_le with ⟨net_stake, hns_eq, hns_val⟩
    rw [hns_eq]
    simp only [bind_ok]
    have hfc_bound : fee_cut.val ≤ (stake.val * MAX_PROTOCOL_FEE_BPS.val) / BPS_DENOMINATOR.val := by
      rw [hfc_val]
      exact Nat.div_le_div_right (Nat.mul_le_mul_left stake.val hf_le)
    have hz : (0#u64 : Std.U64).val = 0 := by decide
    cases outcome with
    | BothWin =>
      simp only [WP.spec_ok, hz]
      exact ⟨hf_le, by omega, by omega, by omega⟩
    | BothLose =>
      simp only [WP.spec_ok, hz]
      exact ⟨hf_le, by omega, hfc_bound, hfc_le⟩
    | P1Wins =>
      cases seat_is_p1 with
      | true =>
        simp only [↓reduceIte]
        by_cases hovf : 2 ^ 64 - 1 < stake.val + tranche.val
        · rw [u64_checked_add_none hovf]
          simp only [bind_ok,
            core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual, WP.spec_ok]
          right; exact ⟨hovf, Or.inl ⟨trivial, trivial⟩⟩
        · rcases u64_checked_add_some (a := stake) (b := tranche) (by omega) with
            ⟨tot, htot_eq, htot_val⟩
          rw [htot_eq]
          simp only [bind_ok, WP.spec_ok, hz]
          exact ⟨hf_le, by omega, by omega, by omega⟩
      | false =>
        simp only [Bool.false_eq_true, ↓reduceIte, WP.spec_ok, hz]
        exact ⟨hf_le, by omega, hfc_bound, hfc_le⟩
    | P2Wins =>
      cases seat_is_p1 with
      | true =>
        simp only [↓reduceIte, WP.spec_ok, hz]
        exact ⟨hf_le, by omega, hfc_bound, hfc_le⟩
      | false =>
        simp only [Bool.false_eq_true, ↓reduceIte]
        by_cases hovf : 2 ^ 64 - 1 < stake.val + tranche.val
        · rw [u64_checked_add_none hovf]
          simp only [bind_ok,
            core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual, WP.spec_ok]
          right; exact ⟨hovf, Or.inr ⟨trivial, trivial⟩⟩
        · rcases u64_checked_add_some (a := stake) (b := tranche) (by omega) with
            ⟨tot, htot_eq, htot_val⟩
          rw [htot_eq]
          simp only [bind_ok, WP.spec_ok, hz]
          exact ⟨hf_le, by omega, by omega, by omega⟩

/-- Exact lamport conservation for `compute_xleg_split` (v1). -/
theorem compute_xleg_split_conservation
    {stake tranche fee_bps : Std.U64} {seat_is_p1 : Bool} {outcome : XOutcome} {s : XLegSplit}
    (h : compute_xleg_split stake tranche fee_bps seat_is_p1 outcome = ok (some s)) :
    s.to_player.val + s.to_fee.val + s.to_prize.val +
      s.to_pool_reimburse.val + s.tranche_released.val =
      stake.val + tranche.val := by
  have hs := (WP.spec_ok _).mp (h ▸ compute_xleg_split_spec stake tranche fee_bps seat_is_p1 outcome)
  exact hs.2.1

/-- Swap P1/P2 perspective for `XOutcome`. -/
def swapXOutcome : XOutcome → XOutcome
  | .BothWin => .BothWin
  | .P1Wins => .P2Wins
  | .P2Wins => .P1Wins
  | .BothLose => .BothLose

/-- Exact P1/P2 seat symmetry of `compute_xleg_split`. -/
theorem compute_xleg_split_symmetry
    (stake tranche fee_bps : Std.U64) (seat_is_p1 : Bool) (outcome : XOutcome) :
    compute_xleg_split stake tranche fee_bps (!seat_is_p1) (swapXOutcome outcome) =
      compute_xleg_split stake tranche fee_bps seat_is_p1 outcome := by
  unfold compute_xleg_split swapXOutcome
  by_cases hfgt : fee_bps > MAX_PROTOCOL_FEE_BPS
  · simp [hfgt]
  · simp only [hfgt, ↓reduceIte]
    have hf_le : fee_bps.val ≤ MAX_PROTOCOL_FEE_BPS.val := by
      have : ¬ (MAX_PROTOCOL_FEE_BPS.val < fee_bps.val) := by simpa [gt_iff_lt] using hfgt
      omega
    have hbps := bps_denom_val
    have hmf := max_fee_v1_val
    rcases mul_div_u64_le_left stake fee_bps BPS_DENOMINATOR (by omega) (by omega) with
      ⟨fee_cut, hfc_eq, _, hfc_le⟩
    rw [hfc_eq]
    simp only [bind_ok, core.option.Option.Insts.CoreOpsTry_traitTry.branch, lift]
    rcases u64_checked_sub_some hfc_le with ⟨net_stake, hns_eq, _⟩
    rw [hns_eq]
    simp only [bind_ok]
    cases outcome <;> cases seat_is_p1 <;> rfl

/-- Exact per-leg specification, conservation, and treasury-split bounds of `compute_xleg_split_v2`. -/
theorem compute_xleg_split_v2_spec
    (stake tranche treasury_split_bps : Std.U64) (local_is_p1 : Bool) (outcome : XOutcomeKind) :
    compute_xleg_split_v2 stake tranche treasury_split_bps local_is_p1 outcome ⦃ o =>
      match o with
      | none =>
          stake.val = 0 ∨
          treasury_split_bps.val < MIN_TREASURY_SPLIT_BPS_V2.val ∨
          MAX_TREASURY_SPLIT_BPS_V2.val < treasury_split_bps.val ∨
          2 ^ 64 - 1 < stake.val + tranche.val
      | some s =>
          stake.val ≠ 0 ∧
          MIN_TREASURY_SPLIT_BPS_V2.val ≤ treasury_split_bps.val ∧
          treasury_split_bps.val ≤ MAX_TREASURY_SPLIT_BPS_V2.val ∧
          stake.val + tranche.val ≤ 2 ^ 64 - 1 ∧
          s.to_player.val + s.to_treasury.val + s.to_prize.val +
            s.to_pool_reimburse.val + s.tranche_released.val =
            stake.val + tranche.val ∧
          s.to_treasury.val =
            ((s.to_treasury.val + s.to_prize.val) * treasury_split_bps.val) / BPS_DENOMINATOR.val ∧
          s.to_treasury.val * 5 ≥
            (s.to_treasury.val + s.to_prize.val) - 4 ∧
          s.to_treasury.val * 5 ≤ (s.to_treasury.val + s.to_prize.val) * 4 ⦄ := by
  unfold compute_xleg_split_v2
  have hz : (0#u64 : Std.U64).val = 0 := by decide
  have h2 : (2#u64 : Std.U64).val = 2 := by decide
  by_cases hs0 : stake = 0#u64
  · simp only [hs0, ↓reduceIte, WP.spec_ok]
    left; exact hz
  · simp only [hs0, ↓reduceIte]
    have hs_ne : stake.val ≠ 0 := by
      intro h; apply hs0; exact UScalar.eq_of_val_eq (h.trans hz.symm)
    by_cases hlt_min : treasury_split_bps < MIN_TREASURY_SPLIT_BPS_V2
    · simp only [hlt_min, ↓reduceIte, WP.spec_ok]
      right; left; simpa using hlt_min
    · simp only [hlt_min, ↓reduceIte]
      have hge_min : MIN_TREASURY_SPLIT_BPS_V2.val ≤ treasury_split_bps.val := by
        have : ¬ (treasury_split_bps.val < MIN_TREASURY_SPLIT_BPS_V2.val) := by simpa using hlt_min
        omega
      by_cases hgt_max : treasury_split_bps > MAX_TREASURY_SPLIT_BPS_V2
      · simp only [hgt_max, ↓reduceIte, WP.spec_ok]
        right; right; left; simpa [gt_iff_lt] using hgt_max
      · simp only [hgt_max, ↓reduceIte, lift, bind_ok]
        have hle_max : treasury_split_bps.val ≤ MAX_TREASURY_SPLIT_BPS_V2.val := by
          have : ¬ (MAX_TREASURY_SPLIT_BPS_V2.val < treasury_split_bps.val) := by
            simpa [gt_iff_lt] using hgt_max
          omega
        by_cases hovf : 2 ^ 64 - 1 < stake.val + tranche.val
        · rw [u64_checked_add_none hovf]
          simp only [core.option.Option.Insts.CoreOpsTry_traitTry.branch, bind_ok,
            core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual, WP.spec_ok]
          right; right; right; exact hovf
        · have hsum_le : stake.val + tranche.val ≤ 2 ^ 64 - 1 := by omega
          rcases u64_checked_add_some hsum_le with ⟨tot_win, htw_eq, htw_val⟩
          rw [htw_eq]
          simp only [core.option.Option.Insts.CoreOpsTry_traitTry.branch, bind_ok]
          rcases u64_checked_div_some (a := stake) (b := 2#u64) (by rw [h2]; omega) with
            ⟨half, hhalf_eq, hhalf_val⟩
          rw [hhalf_eq]
          simp only [bind_ok]
          have hhalf_le : half.val ≤ stake.val := by
            rw [hhalf_val, h2]; exact Nat.div_le_self stake.val 2
          rcases u64_checked_sub_some hhalf_le with ⟨hf, hhf_eq, hhf_val⟩
          rw [hhf_eq]
          simp only [bind_ok]
          have hbps := bps_denom_val
          have hmin := min_split_v2_val
          have hmax := max_split_v2_val
          rcases mul_div_u64_le_left hf treasury_split_bps BPS_DENOMINATOR (by omega) (by omega) with
            ⟨ht, hht_eq, hht_val, hht_le⟩
          rw [hht_eq]
          simp only [bind_ok]
          rcases u64_checked_sub_some hht_le with ⟨hp, hhp_eq, hhp_val⟩
          rw [hhp_eq]
          simp only [bind_ok]
          rcases mul_div_u64_le_left stake treasury_split_bps BPS_DENOMINATOR (by omega) (by omega) with
            ⟨ft, hft_eq, hft_val, hft_le⟩
          rw [hft_eq]
          simp only [bind_ok]
          rcases u64_checked_sub_some hft_le with ⟨fp, hfp_eq, hfp_val⟩
          rw [hfp_eq]
          simp only [bind_ok]
          -- Helper bounds for half/full treasury splits
          have h_split_bounds : ∀ (base t p : Std.U64),
              t.val = (base.val * treasury_split_bps.val) / BPS_DENOMINATOR.val →
              t.val ≤ base.val →
              p.val = base.val - t.val →
              t.val = ((t.val + p.val) * treasury_split_bps.val) / BPS_DENOMINATOR.val ∧
              t.val * 5 ≥ (t.val + p.val) - 4 ∧
              t.val * 5 ≤ (t.val + p.val) * 4 := by
            intro base t p ht_eq ht_le hp_eq
            have htp : t.val + p.val = base.val := by omega
            rw [htp]
            refine ⟨ht_eq, ?_, ?_⟩
            · -- t * 5 ≥ base - 4 since bps ≥ 2000 = 10000 / 5
              have hmul : base.val * 2000 ≤ base.val * treasury_split_bps.val :=
                Nat.mul_le_mul_left base.val (by omega)
              have hdiv_ge : base.val / 5 ≤ t.val := by
                rw [ht_eq, hbps]
                have hdiv := Nat.div_le_div_right (c := 10000) hmul
                have h5 : (base.val * 2000) / 10000 = base.val / 5 := by
                  have : 10000 = 5 * 2000 := by norm_num
                  rw [this, Nat.mul_div_mul_right _ _ (by omega)]
                rwa [h5] at hdiv
              omega
            · -- t * 5 ≤ base * 4 since bps ≤ 8000 = 4 * 2000
              have hmul : base.val * treasury_split_bps.val ≤ base.val * 8000 :=
                Nat.mul_le_mul_left base.val (by omega)
              have hdm : ((base.val * treasury_split_bps.val) / 10000) * 10000 ≤
                  base.val * treasury_split_bps.val :=
                Nat.div_mul_le_self _ 10000
              rw [ht_eq, hbps]
              omega
          have hb_half := h_split_bounds hf ht hp hht_val hht_le hhp_val
          have hb_full := h_split_bounds stake ft fp hft_val hft_le hfp_val
          have hz_zero : (0#u64 : Std.U64).val =
              (((0#u64 : Std.U64).val + (0#u64 : Std.U64).val) * treasury_split_bps.val) /
                BPS_DENOMINATOR.val := by
            simp [hz]
          cases outcome with
          | HomogBothCorrect =>
            simp only [WP.spec_ok]
            exact ⟨hs_ne, hge_min, hle_max, hsum_le, by omega, hz_zero, by omega, by omega⟩
          | HomogP1Correct =>
            cases local_is_p1 with
            | true =>
              simp only [↓reduceIte, WP.spec_ok]
              exact ⟨hs_ne, hge_min, hle_max, hsum_le, by omega, hb_half.1, hb_half.2.1, hb_half.2.2⟩
            | false =>
              simp only [Bool.false_eq_true, ↓reduceIte, WP.spec_ok]
              exact ⟨hs_ne, hge_min, hle_max, hsum_le, by omega, hb_full.1, hb_full.2.1, hb_full.2.2⟩
          | HomogP2Correct =>
            cases local_is_p1 with
            | true =>
              simp only [↓reduceIte, WP.spec_ok]
              exact ⟨hs_ne, hge_min, hle_max, hsum_le, by omega, hb_full.1, hb_full.2.1, hb_full.2.2⟩
            | false =>
              simp only [Bool.false_eq_true, ↓reduceIte, WP.spec_ok]
              exact ⟨hs_ne, hge_min, hle_max, hsum_le, by omega, hb_half.1, hb_half.2.1, hb_half.2.2⟩
          | BothWrong =>
            simp only [WP.spec_ok]
            exact ⟨hs_ne, hge_min, hle_max, hsum_le, by omega, hb_full.1, hb_full.2.1, hb_full.2.2⟩
          | HeteroP1Wins =>
            cases local_is_p1 with
            | true =>
              simp only [↓reduceIte, WP.spec_ok]
              exact ⟨hs_ne, hge_min, hle_max, hsum_le, by omega, hz_zero, by omega, by omega⟩
            | false =>
              simp only [Bool.false_eq_true, ↓reduceIte, WP.spec_ok]
              exact ⟨hs_ne, hge_min, hle_max, hsum_le, by omega, hz_zero, by omega, by omega⟩
          | HeteroP2Wins =>
            cases local_is_p1 with
            | true =>
              simp only [↓reduceIte, WP.spec_ok]
              exact ⟨hs_ne, hge_min, hle_max, hsum_le, by omega, hz_zero, by omega, by omega⟩
            | false =>
              simp only [Bool.false_eq_true, ↓reduceIte, WP.spec_ok]
              exact ⟨hs_ne, hge_min, hle_max, hsum_le, by omega, hz_zero, by omega, by omega⟩
          | TimeoutP1Wins =>
            cases local_is_p1 with
            | true =>
              simp only [↓reduceIte, WP.spec_ok]
              exact ⟨hs_ne, hge_min, hle_max, hsum_le, by omega, hz_zero, by omega, by omega⟩
            | false =>
              simp only [Bool.false_eq_true, ↓reduceIte, WP.spec_ok]
              exact ⟨hs_ne, hge_min, hle_max, hsum_le, by omega, hz_zero, by omega, by omega⟩
          | TimeoutP2Wins =>
            cases local_is_p1 with
            | true =>
              simp only [↓reduceIte, WP.spec_ok]
              exact ⟨hs_ne, hge_min, hle_max, hsum_le, by omega, hz_zero, by omega, by omega⟩
            | false =>
              simp only [Bool.false_eq_true, ↓reduceIte, WP.spec_ok]
              exact ⟨hs_ne, hge_min, hle_max, hsum_le, by omega, hz_zero, by omega, by omega⟩
          | TimeoutBothForfeit =>
            simp only [WP.spec_ok]
            exact ⟨hs_ne, hge_min, hle_max, hsum_le, by omega, hb_full.1, hb_full.2.1, hb_full.2.2⟩

/-- Exact lamport conservation for `compute_xleg_split_v2`. -/
theorem compute_xleg_split_v2_conservation
    {stake tranche bps : Std.U64} {local_is_p1 : Bool} {outcome : XOutcomeKind} {s : XLegSplitV2}
    (h : compute_xleg_split_v2 stake tranche bps local_is_p1 outcome = ok (some s)) :
    s.to_player.val + s.to_treasury.val + s.to_prize.val +
      s.to_pool_reimburse.val + s.tranche_released.val =
      stake.val + tranche.val := by
  have hs := (WP.spec_ok _).mp (h ▸ compute_xleg_split_v2_spec stake tranche bps local_is_p1 outcome)
  exact hs.2.2.2.2.1

/-- Totality of `compute_xleg_split_v2` on all valid inputs. -/
theorem compute_xleg_split_v2_total_valid
    (stake tranche bps : Std.U64) (local_is_p1 : Bool) (outcome : XOutcomeKind)
    (hs : stake.val ≠ 0)
    (hmin : MIN_TREASURY_SPLIT_BPS_V2.val ≤ bps.val)
    (hmax : bps.val ≤ MAX_TREASURY_SPLIT_BPS_V2.val)
    (hsum : stake.val + tranche.val ≤ 2 ^ 64 - 1) :
    ∃ s, compute_xleg_split_v2 stake tranche bps local_is_p1 outcome = ok (some s) ∧
      s.to_player.val + s.to_treasury.val + s.to_prize.val +
        s.to_pool_reimburse.val + s.tranche_released.val =
        stake.val + tranche.val := by
  rcases spec_iff_exists_ok.mp
    (compute_xleg_split_v2_spec stake tranche bps local_is_p1 outcome) with ⟨o, ho, hspec⟩
  cases o with
  | none => omega
  | some s => exact ⟨s, ho, hspec.2.2.2.2.1⟩

/-- Swap P1/P2 perspective for `XOutcomeKind`. -/
def swapXOutcomeKind : XOutcomeKind → XOutcomeKind
  | .HomogBothCorrect => .HomogBothCorrect
  | .HomogP1Correct => .HomogP2Correct
  | .HomogP2Correct => .HomogP1Correct
  | .BothWrong => .BothWrong
  | .HeteroP1Wins => .HeteroP2Wins
  | .HeteroP2Wins => .HeteroP1Wins
  | .TimeoutP1Wins => .TimeoutP2Wins
  | .TimeoutP2Wins => .TimeoutP1Wins
  | .TimeoutBothForfeit => .TimeoutBothForfeit

/-- Exact P1/P2 seat symmetry of `compute_xleg_split_v2` across all 9 canonical outcomes. -/
theorem compute_xleg_split_v2_symmetry
    (stake tranche bps : Std.U64) (local_is_p1 : Bool) (outcome : XOutcomeKind) :
    compute_xleg_split_v2 stake tranche bps (!local_is_p1) (swapXOutcomeKind outcome) =
      compute_xleg_split_v2 stake tranche bps local_is_p1 outcome := by
  unfold compute_xleg_split_v2 swapXOutcomeKind
  by_cases hs0 : stake = 0#u64
  · simp [hs0]
  · simp only [hs0, ↓reduceIte]
    by_cases hlt : bps < MIN_TREASURY_SPLIT_BPS_V2
    · simp [hlt]
    · simp only [hlt, ↓reduceIte]
      by_cases hgt : bps > MAX_TREASURY_SPLIT_BPS_V2
      · simp [hgt]
      · simp only [hgt, ↓reduceIte, lift, bind_ok]
        cases hadd : U64.checked_add stake tranche with
        | none =>
          simp [core.option.Option.Insts.CoreOpsTry_traitTry.branch,
            core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual]
        | some tot_win =>
          simp only [core.option.Option.Insts.CoreOpsTry_traitTry.branch, bind_ok]
          have h2 : (2#u64 : Std.U64).val = 2 := by decide
          rcases u64_checked_div_some (a := stake) (b := 2#u64) (by omega) with
            ⟨half, hhalf_eq, hhalf_val⟩
          rw [hhalf_eq]
          simp only [bind_ok]
          have hhalf_le : half.val ≤ stake.val := by rw [hhalf_val, h2]; exact Nat.div_le_self _ 2
          rcases u64_checked_sub_some hhalf_le with ⟨hf, hhf_eq, _⟩
          rw [hhf_eq]
          simp only [bind_ok]
          have hbps := bps_denom_val
          have hmax := max_split_v2_val
          have hle_max : bps.val ≤ MAX_TREASURY_SPLIT_BPS_V2.val := by
            have : ¬ (MAX_TREASURY_SPLIT_BPS_V2.val < bps.val) := by simpa [gt_iff_lt] using hgt
            omega
          rcases mul_div_u64_le_left hf bps BPS_DENOMINATOR (by omega) (by omega) with
            ⟨ht, hht_eq, _, hht_le⟩
          rw [hht_eq]
          simp only [bind_ok]
          rcases u64_checked_sub_some hht_le with ⟨hp, hhp_eq, _⟩
          rw [hhp_eq]
          simp only [bind_ok]
          rcases mul_div_u64_le_left stake bps BPS_DENOMINATOR (by omega) (by omega) with
            ⟨ft, hft_eq, _, hft_le⟩
          rw [hft_eq]
          simp only [bind_ok]
          rcases u64_checked_sub_some hft_le with ⟨fp, hfp_eq, _⟩
          rw [hfp_eq]
          simp only [bind_ok]
          cases outcome <;> cases local_is_p1 <;> rfl

/-- Tier 2 Cross-Chain Invariant:
    For ANY matched two-leg cross-chain game (`tranche = stake`, `2 * stake ≤ U64.max`,
    `bps ∈ [2000, 8000]`) across ALL 9 canonical outcomes:
    1. Operator pool float drift is EXACTLY ZERO:
       total tranche consumed across both legs equals total pool reimbursement across both legs.
    2. Global external conservation across both legs holds:
       `(p1.to_player + p2.to_player) + (p1.to_treasury + p2.to_treasury) + (p1.to_prize + p2.to_prize) = 2 * stake`.
    3. On WinAll/LoseAll outcomes (`HeteroP1Wins`, `HeteroP2Wins`, `TimeoutP1Wins`, `TimeoutP2Wins`),
       both legs have `to_treasury = 0` and `p1.to_player + p2.to_player = 2 * stake`. -/
theorem compute_xleg_split_v2_two_leg_zero_float_drift_and_conservation
    (stake bps : Std.U64) (outcome : XOutcomeKind)
    (hs : stake.val ≠ 0)
    (hmin : MIN_TREASURY_SPLIT_BPS_V2.val ≤ bps.val)
    (hmax : bps.val ≤ MAX_TREASURY_SPLIT_BPS_V2.val)
    (h2s : stake.val + stake.val ≤ 2 ^ 64 - 1) :
    ∃ p1 p2,
      compute_xleg_split_v2 stake stake bps true outcome = ok (some p1) ∧
      compute_xleg_split_v2 stake stake bps false outcome = ok (some p2) ∧
      -- Zero-net operator float drift across chains:
      (stake.val - p1.tranche_released.val) + (stake.val - p2.tranche_released.val) =
        p1.to_pool_reimburse.val + p2.to_pool_reimburse.val ∧
      -- Exact global two-leg external payout conservation:
      (p1.to_player.val + p2.to_player.val) +
        (p1.to_treasury.val + p2.to_treasury.val) +
        (p1.to_prize.val + p2.to_prize.val) = 2 * stake.val ∧
      -- WinAll/LoseAll outcomes take zero treasury cut and pay 2*stake to the winner:
      ((outcome = .HeteroP1Wins ∨ outcome = .HeteroP2Wins ∨
        outcome = .TimeoutP1Wins ∨ outcome = .TimeoutP2Wins) →
        p1.to_treasury = 0#u64 ∧ p2.to_treasury = 0#u64 ∧
        p1.to_player.val + p2.to_player.val = 2 * stake.val) := by
  unfold compute_xleg_split_v2
  have hz : (0#u64 : Std.U64).val = 0 := by decide
  have h2 : (2#u64 : Std.U64).val = 2 := by decide
  have hs0 : ¬ (stake = 0#u64) := by
    intro h; apply hs; rw [h]; exact hz
  have hlt_min : ¬ (bps < MIN_TREASURY_SPLIT_BPS_V2) := by
    intro h; have : bps.val < MIN_TREASURY_SPLIT_BPS_V2.val := by simpa using h
    omega
  have hgt_max : ¬ (bps > MAX_TREASURY_SPLIT_BPS_V2) := by
    intro h; have : MAX_TREASURY_SPLIT_BPS_V2.val < bps.val := by simpa [gt_iff_lt] using h
    omega
  simp only [hs0, hlt_min, hgt_max, ↓reduceIte, lift, bind_ok]
  rcases u64_checked_add_some h2s with ⟨tot_win, htw_eq, htw_val⟩
  rw [htw_eq]
  simp only [core.option.Option.Insts.CoreOpsTry_traitTry.branch, bind_ok]
  rcases u64_checked_div_some (a := stake) (b := 2#u64) (by omega) with
    ⟨half, hhalf_eq, hhalf_val⟩
  rw [hhalf_eq]
  simp only [bind_ok]
  have hhalf_le : half.val ≤ stake.val := by rw [hhalf_val, h2]; exact Nat.div_le_self _ 2
  rcases u64_checked_sub_some hhalf_le with ⟨hf, hhf_eq, hhf_val⟩
  rw [hhf_eq]
  simp only [bind_ok]
  have hbps := bps_denom_val
  have hmaxv := max_split_v2_val
  rcases mul_div_u64_le_left hf bps BPS_DENOMINATOR (by omega) (by omega) with
    ⟨ht, hht_eq, _, hht_le⟩
  rw [hht_eq]
  simp only [bind_ok]
  rcases u64_checked_sub_some hht_le with ⟨hp, hhp_eq, hhp_val⟩
  rw [hhp_eq]
  simp only [bind_ok]
  rcases mul_div_u64_le_left stake bps BPS_DENOMINATOR (by omega) (by omega) with
    ⟨ft, hft_eq, _, hft_le⟩
  rw [hft_eq]
  simp only [bind_ok]
  rcases u64_checked_sub_some hft_le with ⟨fp, hfp_eq, hfp_val⟩
  rw [hfp_eq]
  simp only [bind_ok]
  cases outcome with
  | HomogBothCorrect | HomogP1Correct | HomogP2Correct | BothWrong | TimeoutBothForfeit =>
    simp only [↓reduceIte, Bool.false_eq_true]
    exact ⟨_, _, rfl, rfl, by simp only [hz]; omega, by simp only [hz]; omega, fun hwin => by
      rcases hwin with h | h | h | h <;> cases h⟩
  | HeteroP1Wins | HeteroP2Wins | TimeoutP1Wins | TimeoutP2Wins =>
    simp only [↓reduceIte, Bool.false_eq_true]
    exact ⟨_, _, rfl, rfl, by simp only [hz]; omega, by simp only [hz]; omega,
      fun _ => ⟨rfl, rfl, by simp only [hz]; omega⟩⟩

/-- Split-bps bounds for `compute_xleg_split_v2`:
    rejects any `bps ∉ [MIN_TREASURY_SPLIT_BPS_V2, MAX_TREASURY_SPLIT_BPS_V2]`, and whenever
    `compute_xleg_split_v2` succeeds, `bps ∈ [2000, 8000]` and the treasury/prize split
    stays within the `[20%, 80%]` band (modulo integer truncation of at most 1 lamport). -/
theorem compute_xleg_split_v2_bps_bounds
    (stake tranche bps : Std.U64) (local_is_p1 : Bool) (outcome : XOutcomeKind) :
    (bps.val < MIN_TREASURY_SPLIT_BPS_V2.val ∨ MAX_TREASURY_SPLIT_BPS_V2.val < bps.val →
      compute_xleg_split_v2 stake tranche bps local_is_p1 outcome = ok none) ∧
    (∀ s, compute_xleg_split_v2 stake tranche bps local_is_p1 outcome = ok (some s) →
      MIN_TREASURY_SPLIT_BPS_V2.val ≤ bps.val ∧
      bps.val ≤ MAX_TREASURY_SPLIT_BPS_V2.val ∧
      s.to_treasury.val * 5 ≥ (s.to_treasury.val + s.to_prize.val) - 4 ∧
      s.to_treasury.val * 5 ≤ (s.to_treasury.val + s.to_prize.val) * 4) := by
  constructor
  · intro hbad
    rcases spec_iff_exists_ok.mp
      (compute_xleg_split_v2_spec stake tranche bps local_is_p1 outcome) with ⟨o, ho, hspec⟩
    cases o with
    | none => exact ho
    | some _ => omega
  · intro s hs
    have hsp := (WP.spec_ok _).mp (hs ▸ compute_xleg_split_v2_spec stake tranche bps local_is_p1 outcome)
    exact ⟨hsp.2.1, hsp.2.2.1, hsp.2.2.2.2.2.2.1, hsp.2.2.2.2.2.2.2⟩

end ProtocolMathSoundness
