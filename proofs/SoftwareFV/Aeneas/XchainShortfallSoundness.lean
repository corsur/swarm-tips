/-
Copyright (c) 2026 Swarm Tips Research. All rights reserved.
Authors: Swarm Tips Research

End-to-end formal verification of all 9 newly extracted shortfall companion-PDA
and bit-flag functions in `XchainCore.lean`, complete 5-bit flag algebra,
exact clamped mirror-lock characterization, and multi-match shortfall solvency,
ring-fencing, non-starvation, and creditor redemption liveness.

## Soundness & Trusted Computing Base
- Zero `sorry`, zero `admit`, zero custom `axiom`, zero `unsafe`, zero `opaque`,
  zero `native_decide`, zero `bv_decide`.
- Every top-level theorem depends ONLY on standard Lean 4 axioms
  (`{propext, Classical.choice, Quot.sound}` or empty).
- Verifies the Aeneas-extracted Lean 4 model (`XchainCore.lean`) directly,
  building on `XchainCoreSoundness.lean`.
-/
import Aeneas
import XchainCore
import XchainCoreSoundness

open Aeneas Aeneas.Std Result ControlFlow Error
open xchain_core
open XchainCoreSoundness

namespace XchainShortfallSoundness

/-! ============================================================================
    SECTION 1: COMPLETE 5-BIT FLAG ALGEBRA & CLAMPED MIRROR-LOCK SPECIFICATION
    ============================================================================ -/

/-- Bit-4 projection corresponding to `FUNDED_COUNT_TRACKED_FLAG` (`0x10`). -/
def bitFundedTracked (flags : Std.U8) : Bool := flags.bv.getLsbD 4

private theorem u8_and_mask_ne_zero_iff_5 (flags : Std.U8) (k : Nat) (hk : k < 8)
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

/-- Exact specification of extracted `flag_is_mirror_lock_clamped` (bit 3, mask `0x08`). -/
theorem flag_is_mirror_lock_clamped_spec (flags : Std.U8) :
    flag_is_mirror_lock_clamped flags = ok (bitMirrorClamped flags) := by
  unfold flag_is_mirror_lock_clamped bitMirrorClamped
  simp only [lift, bind_ok]
  congr 1
  exact u8_and_mask_ne_zero_iff_5 flags 3 (by omega) MIRROR_LOCK_CLAMPED_FLAG
    (by unfold MIRROR_LOCK_CLAMPED_FLAG; decide)

/-- Exact equivalence between extracted `flag_is_mirror_lock_clamped` and the
    helper `flagIsMirrorLockClamped` in `XchainCoreSoundness`. -/
theorem flag_is_mirror_lock_clamped_eq_helper (flags : Std.U8) :
    flag_is_mirror_lock_clamped flags = ok (flagIsMirrorLockClamped flags) := by
  rw [flag_is_mirror_lock_clamped_spec, flagIsMirrorLockClamped_eq]

/-- Exact specification of extracted `set_mirror_lock_clamped_flag` (bit 3, mask `0x08`). -/
theorem set_mirror_lock_clamped_flag_spec (flags : Std.U8) :
    set_mirror_lock_clamped_flag flags = ok (flags ||| MIRROR_LOCK_CLAMPED_FLAG) := rfl

/-- Exact specification of extracted `flag_is_funded_count_tracked` (bit 4, mask `0x10`). -/
theorem flag_is_funded_count_tracked_spec (flags : Std.U8) :
    flag_is_funded_count_tracked flags = ok (bitFundedTracked flags) := by
  unfold flag_is_funded_count_tracked bitFundedTracked
  simp only [lift, bind_ok]
  congr 1
  exact u8_and_mask_ne_zero_iff_5 flags 4 (by omega) FUNDED_COUNT_TRACKED_FLAG
    (by unfold FUNDED_COUNT_TRACKED_FLAG; decide)

/-- Exact specification of extracted `set_funded_count_tracked_flag` (bit 4, mask `0x10`). -/
theorem set_funded_count_tracked_flag_spec (flags : Std.U8) :
    set_funded_count_tracked_flag flags = ok (flags ||| FUNDED_COUNT_TRACKED_FLAG) := rfl

/-- Complete 5-bit round-trip of `pack_initial_flags`: sets bit 0 to `player_is_p1`
    and clears all four orthogonal flags (`claim_extended`, `late_mirror_claim`,
    `mirror_lock_clamped`, `funded_count_tracked`). -/
theorem pack_initial_flags_roundtrip_5bit (player_is_p1 : Bool) :
    ∃ f, pack_initial_flags player_is_p1 = ok f ∧
      flag_is_p1 f = ok player_is_p1 ∧
      flag_claim_extended f = ok false ∧
      flag_is_late_mirror_claim f = ok false ∧
      flag_is_mirror_lock_clamped f = ok false ∧
      flag_is_funded_count_tracked f = ok false := by
  cases player_is_p1 with
  | false =>
    refine ⟨0#u8, by simp [pack_initial_flags], ?_, ?_, ?_, ?_, ?_⟩ <;>
      simp [flag_is_p1_spec, flag_claim_extended_spec, flag_is_late_mirror_claim_spec,
        flag_is_mirror_lock_clamped_spec, flag_is_funded_count_tracked_spec,
        bitIsP1, bitClaimExtended, bitLateMirror, bitMirrorClamped, bitFundedTracked]
  | true =>
    refine ⟨PLAYER_IS_P1_MASK, by simp [pack_initial_flags], ?_, ?_, ?_, ?_, ?_⟩ <;>
      simp [flag_is_p1_spec, flag_claim_extended_spec, flag_is_late_mirror_claim_spec,
        flag_is_mirror_lock_clamped_spec, flag_is_funded_count_tracked_spec,
        bitIsP1, bitClaimExtended, bitLateMirror, bitMirrorClamped, bitFundedTracked,
        PLAYER_IS_P1_MASK]

/-- Complete 5-bit independence for `set_claim_extended_flag` (bit 1). -/
theorem set_claim_extended_flag_5bit_independence (flags : Std.U8) :
    ∃ f', set_claim_extended_flag flags = ok f' ∧
      flag_claim_extended f' = ok true ∧
      flag_is_p1 f' = flag_is_p1 flags ∧
      flag_is_late_mirror_claim f' = flag_is_late_mirror_claim flags ∧
      flag_is_mirror_lock_clamped f' = flag_is_mirror_lock_clamped flags ∧
      flag_is_funded_count_tracked f' = flag_is_funded_count_tracked flags := by
  refine ⟨flags ||| CLAIM_EXTENDED_FLAG, rfl, ?_, ?_, ?_, ?_, ?_⟩
  · rw [flag_claim_extended_spec]; unfold bitClaimExtended; simp [CLAIM_EXTENDED_FLAG]
  · rw [flag_is_p1_spec, flag_is_p1_spec]; congr 1; unfold bitIsP1; simp [CLAIM_EXTENDED_FLAG]
  · rw [flag_is_late_mirror_claim_spec, flag_is_late_mirror_claim_spec]; congr 1
    unfold bitLateMirror; simp [CLAIM_EXTENDED_FLAG]
  · rw [flag_is_mirror_lock_clamped_spec, flag_is_mirror_lock_clamped_spec]; congr 1
    unfold bitMirrorClamped; simp [CLAIM_EXTENDED_FLAG]
  · rw [flag_is_funded_count_tracked_spec, flag_is_funded_count_tracked_spec]; congr 1
    unfold bitFundedTracked; simp [CLAIM_EXTENDED_FLAG]

/-- Complete 5-bit independence for `set_late_mirror_claim_flag` (bit 2). -/
theorem set_late_mirror_claim_flag_5bit_independence (flags : Std.U8) :
    ∃ f', set_late_mirror_claim_flag flags = ok f' ∧
      flag_is_late_mirror_claim f' = ok true ∧
      flag_is_p1 f' = flag_is_p1 flags ∧
      flag_claim_extended f' = flag_claim_extended flags ∧
      flag_is_mirror_lock_clamped f' = flag_is_mirror_lock_clamped flags ∧
      flag_is_funded_count_tracked f' = flag_is_funded_count_tracked flags := by
  refine ⟨flags ||| LATE_MIRROR_CLAIM_FLAG, rfl, ?_, ?_, ?_, ?_, ?_⟩
  · rw [flag_is_late_mirror_claim_spec]; unfold bitLateMirror; simp [LATE_MIRROR_CLAIM_FLAG]
  · rw [flag_is_p1_spec, flag_is_p1_spec]; congr 1; unfold bitIsP1; simp [LATE_MIRROR_CLAIM_FLAG]
  · rw [flag_claim_extended_spec, flag_claim_extended_spec]; congr 1
    unfold bitClaimExtended; simp [LATE_MIRROR_CLAIM_FLAG]
  · rw [flag_is_mirror_lock_clamped_spec, flag_is_mirror_lock_clamped_spec]; congr 1
    unfold bitMirrorClamped; simp [LATE_MIRROR_CLAIM_FLAG]
  · rw [flag_is_funded_count_tracked_spec, flag_is_funded_count_tracked_spec]; congr 1
    unfold bitFundedTracked; simp [LATE_MIRROR_CLAIM_FLAG]

/-- Complete 5-bit independence for `clear_late_mirror_claim_flag` (bit 2). -/
theorem clear_late_mirror_claim_flag_5bit_independence (flags : Std.U8) :
    ∃ f', clear_late_mirror_claim_flag flags = ok f' ∧
      flag_is_late_mirror_claim f' = ok false ∧
      flag_is_p1 f' = flag_is_p1 flags ∧
      flag_claim_extended f' = flag_claim_extended flags ∧
      flag_is_mirror_lock_clamped f' = flag_is_mirror_lock_clamped flags ∧
      flag_is_funded_count_tracked f' = flag_is_funded_count_tracked flags := by
  refine ⟨flags &&& (~~~ LATE_MIRROR_CLAIM_FLAG), clear_late_mirror_claim_flag_spec flags,
    ?_, ?_, ?_, ?_, ?_⟩
  · rw [flag_is_late_mirror_claim_spec]; unfold bitLateMirror; simp [LATE_MIRROR_CLAIM_FLAG]
  · rw [flag_is_p1_spec, flag_is_p1_spec]; congr 1; unfold bitIsP1; simp [LATE_MIRROR_CLAIM_FLAG]
  · rw [flag_claim_extended_spec, flag_claim_extended_spec]; congr 1
    unfold bitClaimExtended; simp [LATE_MIRROR_CLAIM_FLAG]
  · rw [flag_is_mirror_lock_clamped_spec, flag_is_mirror_lock_clamped_spec]; congr 1
    unfold bitMirrorClamped; simp [LATE_MIRROR_CLAIM_FLAG]
  · rw [flag_is_funded_count_tracked_spec, flag_is_funded_count_tracked_spec]; congr 1
    unfold bitFundedTracked; simp [LATE_MIRROR_CLAIM_FLAG]

/-- Complete 5-bit independence for `set_mirror_lock_clamped_flag` (bit 3). -/
theorem set_mirror_lock_clamped_flag_5bit_independence (flags : Std.U8) :
    ∃ f', set_mirror_lock_clamped_flag flags = ok f' ∧
      flag_is_mirror_lock_clamped f' = ok true ∧
      flag_is_p1 f' = flag_is_p1 flags ∧
      flag_claim_extended f' = flag_claim_extended flags ∧
      flag_is_late_mirror_claim f' = flag_is_late_mirror_claim flags ∧
      flag_is_funded_count_tracked f' = flag_is_funded_count_tracked flags := by
  refine ⟨flags ||| MIRROR_LOCK_CLAMPED_FLAG, rfl, ?_, ?_, ?_, ?_, ?_⟩
  · rw [flag_is_mirror_lock_clamped_spec]; unfold bitMirrorClamped; simp [MIRROR_LOCK_CLAMPED_FLAG]
  · rw [flag_is_p1_spec, flag_is_p1_spec]; congr 1; unfold bitIsP1; simp [MIRROR_LOCK_CLAMPED_FLAG]
  · rw [flag_claim_extended_spec, flag_claim_extended_spec]; congr 1
    unfold bitClaimExtended; simp [MIRROR_LOCK_CLAMPED_FLAG]
  · rw [flag_is_late_mirror_claim_spec, flag_is_late_mirror_claim_spec]; congr 1
    unfold bitLateMirror; simp [MIRROR_LOCK_CLAMPED_FLAG]
  · rw [flag_is_funded_count_tracked_spec, flag_is_funded_count_tracked_spec]; congr 1
    unfold bitFundedTracked; simp [MIRROR_LOCK_CLAMPED_FLAG]

/-- Complete 5-bit independence for `set_funded_count_tracked_flag` (bit 4). -/
theorem set_funded_count_tracked_flag_5bit_independence (flags : Std.U8) :
    ∃ f', set_funded_count_tracked_flag flags = ok f' ∧
      flag_is_funded_count_tracked f' = ok true ∧
      flag_is_p1 f' = flag_is_p1 flags ∧
      flag_claim_extended f' = flag_claim_extended flags ∧
      flag_is_late_mirror_claim f' = flag_is_late_mirror_claim flags ∧
      flag_is_mirror_lock_clamped f' = flag_is_mirror_lock_clamped flags := by
  refine ⟨flags ||| FUNDED_COUNT_TRACKED_FLAG, rfl, ?_, ?_, ?_, ?_, ?_⟩
  · rw [flag_is_funded_count_tracked_spec]; unfold bitFundedTracked
    simp [FUNDED_COUNT_TRACKED_FLAG]
  · rw [flag_is_p1_spec, flag_is_p1_spec]; congr 1; unfold bitIsP1; simp [FUNDED_COUNT_TRACKED_FLAG]
  · rw [flag_claim_extended_spec, flag_claim_extended_spec]; congr 1
    unfold bitClaimExtended; simp [FUNDED_COUNT_TRACKED_FLAG]
  · rw [flag_is_late_mirror_claim_spec, flag_is_late_mirror_claim_spec]; congr 1
    unfold bitLateMirror; simp [FUNDED_COUNT_TRACKED_FLAG]
  · rw [flag_is_mirror_lock_clamped_spec, flag_is_mirror_lock_clamped_spec]; congr 1
    unfold bitMirrorClamped; simp [FUNDED_COUNT_TRACKED_FLAG]

/-- Complete 5-bit flag commutativity and idempotence across ALL 5 flag mutators
    (`set_claim_extended_flag`, `set_late_mirror_claim_flag`, `clear_late_mirror_claim_flag`,
    `set_mirror_lock_clamped_flag`, `set_funded_count_tracked_flag`). -/
theorem flags_5bit_comm_idemp (flags : Std.U8) :
    -- Pairwise commutativity among all 4 setters (6 pairs)
    (Std.bind (set_claim_extended_flag flags) set_late_mirror_claim_flag =
      Std.bind (set_late_mirror_claim_flag flags) set_claim_extended_flag) ∧
    (Std.bind (set_claim_extended_flag flags) set_mirror_lock_clamped_flag =
      Std.bind (set_mirror_lock_clamped_flag flags) set_claim_extended_flag) ∧
    (Std.bind (set_claim_extended_flag flags) set_funded_count_tracked_flag =
      Std.bind (set_funded_count_tracked_flag flags) set_claim_extended_flag) ∧
    (Std.bind (set_late_mirror_claim_flag flags) set_mirror_lock_clamped_flag =
      Std.bind (set_mirror_lock_clamped_flag flags) set_late_mirror_claim_flag) ∧
    (Std.bind (set_late_mirror_claim_flag flags) set_funded_count_tracked_flag =
      Std.bind (set_funded_count_tracked_flag flags) set_late_mirror_claim_flag) ∧
    (Std.bind (set_mirror_lock_clamped_flag flags) set_funded_count_tracked_flag =
      Std.bind (set_funded_count_tracked_flag flags) set_mirror_lock_clamped_flag) ∧
    -- Commutativity of `clear_late_mirror_claim_flag` with all 3 orthogonal setters
    (Std.bind (clear_late_mirror_claim_flag flags) set_claim_extended_flag =
      Std.bind (set_claim_extended_flag flags) clear_late_mirror_claim_flag) ∧
    (Std.bind (clear_late_mirror_claim_flag flags) set_mirror_lock_clamped_flag =
      Std.bind (set_mirror_lock_clamped_flag flags) clear_late_mirror_claim_flag) ∧
    (Std.bind (clear_late_mirror_claim_flag flags) set_funded_count_tracked_flag =
      Std.bind (set_funded_count_tracked_flag flags) clear_late_mirror_claim_flag) ∧
    -- Idempotence of all 5 flag mutators
    (Std.bind (set_claim_extended_flag flags) set_claim_extended_flag =
      set_claim_extended_flag flags) ∧
    (Std.bind (set_late_mirror_claim_flag flags) set_late_mirror_claim_flag =
      set_late_mirror_claim_flag flags) ∧
    (Std.bind (clear_late_mirror_claim_flag flags) clear_late_mirror_claim_flag =
      clear_late_mirror_claim_flag flags) ∧
    (Std.bind (set_mirror_lock_clamped_flag flags) set_mirror_lock_clamped_flag =
      set_mirror_lock_clamped_flag flags) ∧
    (Std.bind (set_funded_count_tracked_flag flags) set_funded_count_tracked_flag =
      set_funded_count_tracked_flag flags) := by
  simp only [set_claim_extended_flag, set_late_mirror_claim_flag, clear_late_mirror_claim_flag_spec,
    set_mirror_lock_clamped_flag, set_funded_count_tracked_flag, bind_ok]
  unfold CLAIM_EXTENDED_FLAG LATE_MIRROR_CLAIM_FLAG MIRROR_LOCK_CLAMPED_FLAG
    FUNDED_COUNT_TRACKED_FLAG
  refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩ <;>
    (congr 1; apply uscalar_eq_of_bv)
  · exact (by decide : ∀ v : BitVec 8, (v ||| 2#8) ||| 4#8 = (v ||| 4#8) ||| 2#8) flags.bv
  · exact (by decide : ∀ v : BitVec 8, (v ||| 2#8) ||| 8#8 = (v ||| 8#8) ||| 2#8) flags.bv
  · exact (by decide : ∀ v : BitVec 8, (v ||| 2#8) ||| 16#8 = (v ||| 16#8) ||| 2#8) flags.bv
  · exact (by decide : ∀ v : BitVec 8, (v ||| 4#8) ||| 8#8 = (v ||| 8#8) ||| 4#8) flags.bv
  · exact (by decide : ∀ v : BitVec 8, (v ||| 4#8) ||| 16#8 = (v ||| 16#8) ||| 4#8) flags.bv
  · exact (by decide : ∀ v : BitVec 8, (v ||| 8#8) ||| 16#8 = (v ||| 16#8) ||| 8#8) flags.bv
  · exact (by decide : ∀ v : BitVec 8, (v &&& ~~~4#8) ||| 2#8 = (v ||| 2#8) &&& ~~~4#8) flags.bv
  · exact (by decide : ∀ v : BitVec 8, (v &&& ~~~4#8) ||| 8#8 = (v ||| 8#8) &&& ~~~4#8) flags.bv
  · exact (by decide : ∀ v : BitVec 8, (v &&& ~~~4#8) ||| 16#8 = (v ||| 16#8) &&& ~~~4#8) flags.bv
  · exact (by decide : ∀ v : BitVec 8, (v ||| 2#8) ||| 2#8 = v ||| 2#8) flags.bv
  · exact (by decide : ∀ v : BitVec 8, (v ||| 4#8) ||| 4#8 = v ||| 4#8) flags.bv
  · exact (by decide : ∀ v : BitVec 8, (v &&& ~~~4#8) &&& ~~~4#8 = v &&& ~~~4#8) flags.bv
  · exact (by decide : ∀ v : BitVec 8, (v ||| 8#8) ||| 8#8 = v ||| 8#8) flags.bv
  · exact (by decide : ∀ v : BitVec 8, (v ||| 16#8) ||| 16#8 = v ||| 16#8) flags.bv

/-- All 5 flag mutators strictly preserve upper reserved bits (`k ∈ {5, 6, 7}`). -/
theorem flags_5bit_upper_bits_preserved (flags : Std.U8) (k : ℕ) (hk5 : 5 ≤ k) (hk8 : k < 8) :
    (∀ f', set_claim_extended_flag flags = ok f' → f'.bv.getLsbD k = flags.bv.getLsbD k) ∧
    (∀ f', set_late_mirror_claim_flag flags = ok f' → f'.bv.getLsbD k = flags.bv.getLsbD k) ∧
    (∀ f', clear_late_mirror_claim_flag flags = ok f' → f'.bv.getLsbD k = flags.bv.getLsbD k) ∧
    (∀ f', set_mirror_lock_clamped_flag flags = ok f' → f'.bv.getLsbD k = flags.bv.getLsbD k) ∧
    (∀ f', set_funded_count_tracked_flag flags = ok f' → f'.bv.getLsbD k = flags.bv.getLsbD k) := by
  have hk_cases : k = 5 ∨ k = 6 ∨ k = 7 := by omega
  simp only [set_claim_extended_flag, set_late_mirror_claim_flag, clear_late_mirror_claim_flag_spec,
    set_mirror_lock_clamped_flag, set_funded_count_tracked_flag]
  refine ⟨?_, ?_, ?_, ?_, ?_⟩
  · intro f' hf'; rw [← ok_inj hf']; unfold CLAIM_EXTENDED_FLAG
    rcases hk_cases with rfl | rfl | rfl <;> simp
  · intro f' hf'; rw [← ok_inj hf']; unfold LATE_MIRROR_CLAIM_FLAG
    rcases hk_cases with rfl | rfl | rfl <;> simp
  · intro f' hf'; rw [← ok_inj hf']; unfold LATE_MIRROR_CLAIM_FLAG
    rcases hk_cases with rfl | rfl | rfl <;> simp
  · intro f' hf'; rw [← ok_inj hf']; unfold MIRROR_LOCK_CLAMPED_FLAG
    rcases hk_cases with rfl | rfl | rfl <;> simp
  · intro f' hf'; rw [← ok_inj hf']; unfold FUNDED_COUNT_TRACKED_FLAG
    rcases hk_cases with rfl | rfl | rfl <;> simp

/-- Exact clamped mirror-lock characterization of `plan_lock_tranche`:
    every successful lock sets `plan.xmatch.tranche_lamports = min(signed_tranche, pool.free)`,
    sets `MIRROR_LOCK_CLAMPED_FLAG` iff clamped (starting from an unclamped `Funded` match),
    never clamps outside the exclusive operator grace window, and always preserves
    `FUNDED_COUNT_TRACKED_FLAG`. -/
theorem plan_lock_tranche_clamp_exact
    (m : CoreXMatch) (pool : CoreXPool)
    (daily_window : Option DailyTrancheWindow)
    (tranche_lamports : Std.U64) (claim_window_secs : Std.U32)
    (quote_timestamp : Std.U64) (quote_max_age_secs : Std.U32)
    (now : Std.I64) (is_operator : Bool) :
    plan_lock_tranche m pool daily_window tranche_lamports claim_window_secs
      quote_timestamp quote_max_age_secs now is_operator
      ⦃ resPost fun plan =>
        plan.xmatch.tranche_lamports.val = min tranche_lamports.val pool.free_lamports.val ∧
        plan.xmatch.tranche_lamports.val ≤ tranche_lamports.val ∧
        bitFundedTracked plan.xmatch.flags = bitFundedTracked m.flags ∧
        (plan.xmatch.tranche_lamports.val < tranche_lamports.val →
          is_operator = true ∧
          m.fund_deadline.val < now.val + 2 * (pool.skew_margin_secs.val : ℤ) ∧
          plan.xmatch.tranche_lamports = pool.free_lamports ∧
          plan.pool.free_lamports = 0#u64 ∧
          flag_is_mirror_lock_clamped plan.xmatch.flags = ok true ∧
          bitMirrorClamped plan.xmatch.flags = true) ∧
        (plan.xmatch.tranche_lamports = tranche_lamports →
          plan.xmatch.flags = m.flags) ⦄ := by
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
      step_ok_or (i64_checked_mul_opt 2#i64 (UScalar.hcast .I64 pool.skew_margin_secs))
      intro v2s hv2s
      have h2i : (2#i64 : Std.I64).val = 2 := by decide
      rw [h2i, u32_hcast_i64_val] at hv2s
      step_ok_or (i64_checked_add_opt now v2s)
      intro vlim hvlim
      cases is_operator with
      | true =>
        simp only [↓reduceIte]
        by_cases hfd : now > m.fund_deadline
        · simp [hfd]
        · simp only [hfd, ↓reduceIte]
          by_cases hmd : now >= m.match_deadline
          · simp [hmd]
          · simp only [hmd, ↓reduceIte]
            by_cases ht0 : tranche_lamports = 0#u64
            · simp [ht0]
            · simp only [ht0, ↓reduceIte]
              by_cases htmax : tranche_lamports > pool.max_tranche_lamports
              · simp [htmax]
              · simp only [htmax, ↓reduceIte]
                by_cases hle_free : tranche_lamports <= pool.free_lamports
                · simp only [hle_free, ↓reduceIte]
                  have ht_le_free : tranche_lamports.val ≤ pool.free_lamports.val := by
                    simpa using hle_free
                  step_ok_or (u32_checked_mul_opt pool.skew_margin_secs 2#u32)
                  intro v2u _
                  by_cases hcw : claim_window_secs <= v2u
                  · simp [hcw]
                  · simp only [hcw, ↓reduceIte]
                    cases hdw : daily_window with
                    | none =>
                      step_res (claim_window_end_spec m.match_deadline claim_window_secs pool.max_claim_window_secs)
                      intro _ _
                      step_ok_or (u64_checked_sub_opt pool.free_lamports tranche_lamports)
                      intro _ _
                      step_ok_or (u64_checked_add_opt pool.locked_lamports tranche_lamports)
                      intro _ _
                      open_res
                      exact ⟨by omega, le_refl _, rfl, fun hlt => by omega, fun _ => rfl⟩
                    | some w =>
                      by_cases hexcl : vlim > m.fund_deadline
                      · simp only [hexcl, ↓reduceIte]
                        step_res (plan_daily_tranche_rollover_operator_spec w tranche_lamports now)
                        intro _ _
                        step_res (claim_window_end_spec m.match_deadline claim_window_secs pool.max_claim_window_secs)
                        intro _ _
                        step_ok_or (u64_checked_sub_opt pool.free_lamports tranche_lamports)
                        intro _ _
                        step_ok_or (u64_checked_add_opt pool.locked_lamports tranche_lamports)
                        intro _ _
                        open_res
                        exact ⟨by omega, le_refl _, rfl, fun hlt => by omega, fun _ => rfl⟩
                      · simp only [hexcl, ↓reduceIte]
                        step_res (plan_daily_tranche_rollover_spec w tranche_lamports now)
                        intro _ _
                        step_res (claim_window_end_spec m.match_deadline claim_window_secs pool.max_claim_window_secs)
                        intro _ _
                        step_ok_or (u64_checked_sub_opt pool.free_lamports tranche_lamports)
                        intro _ _
                        step_ok_or (u64_checked_add_opt pool.locked_lamports tranche_lamports)
                        intro _ _
                        open_res
                        exact ⟨by omega, le_refl _, rfl, fun hlt => by omega, fun _ => rfl⟩
                · simp only [hle_free, ↓reduceIte]
                  have hfree_lt : pool.free_lamports.val < tranche_lamports.val := by
                    have h1 : ¬ (tranche_lamports.val ≤ pool.free_lamports.val) := by
                      simpa using hle_free
                    omega
                  by_cases hcl : vlim > m.fund_deadline
                  · simp only [hcl, ↓reduceIte]
                    have hcl_gt : m.fund_deadline.val < now.val + 2 * (pool.skew_margin_secs.val : ℤ) := by
                      have h1 : m.fund_deadline.val < vlim.val := by simpa [gt_iff_lt] using hcl
                      omega
                    step_ok_or (u32_checked_mul_opt pool.skew_margin_secs 2#u32)
                    intro v2u _
                    by_cases hcw : claim_window_secs <= v2u
                    · simp [hcw]
                    · simp only [hcw, ↓reduceIte]
                      obtain ⟨f', hf'_eq, hf'_cl, _, _, _, hf'_ft⟩ :=
                        set_mirror_lock_clamped_flag_5bit_independence m.flags
                      have hbit_cl : bitMirrorClamped f' = true := by
                        rw [flag_is_mirror_lock_clamped_spec] at hf'_cl
                        exact ok_inj hf'_cl
                      have hbit_ft : bitFundedTracked f' = bitFundedTracked m.flags := by
                        rw [flag_is_funded_count_tracked_spec, flag_is_funded_count_tracked_spec] at hf'_ft
                        exact ok_inj hf'_ft
                      cases hdw : daily_window with
                      | none =>
                        step_res (claim_window_end_spec m.match_deadline claim_window_secs pool.max_claim_window_secs)
                        intro _ _
                        step_ok_or (u64_checked_sub_opt pool.free_lamports pool.free_lamports)
                        intro nf ⟨_, hnf⟩
                        have hnf0 : nf = 0#u64 := UScalar.eq_of_val_eq (by simp; omega)
                        step_ok_or (u64_checked_add_opt pool.locked_lamports pool.free_lamports)
                        intro _ _
                        rw [hf'_eq]
                        simp only [bind_ok]; open_res
                        exact ⟨by omega, by omega, hbit_ft,
                          fun _ => ⟨trivial, hcl_gt, rfl, hnf0, hf'_cl, hbit_cl⟩,
                          fun heq => False.elim (by
                            have : pool.free_lamports.val = tranche_lamports.val := by rw [heq]
                            omega)⟩
                      | some w =>
                        step_res (plan_daily_tranche_rollover_operator_spec w pool.free_lamports now)
                        intro _ _
                        step_res (claim_window_end_spec m.match_deadline claim_window_secs pool.max_claim_window_secs)
                        intro _ _
                        step_ok_or (u64_checked_sub_opt pool.free_lamports pool.free_lamports)
                        intro nf ⟨_, hnf⟩
                        have hnf0 : nf = 0#u64 := UScalar.eq_of_val_eq (by simp; omega)
                        step_ok_or (u64_checked_add_opt pool.locked_lamports pool.free_lamports)
                        intro _ _
                        rw [hf'_eq]
                        simp only [bind_ok]; open_res
                        exact ⟨by omega, by omega, hbit_ft,
                          fun _ => ⟨trivial, hcl_gt, rfl, hnf0, hf'_cl, hbit_cl⟩,
                          fun heq => False.elim (by
                            have : pool.free_lamports.val = tranche_lamports.val := by rw [heq]
                            omega)⟩
                  · simp [hcl]
      | false =>
        simp only [Bool.false_eq_true, ↓reduceIte]
        step_res (check_quote_freshness_spec quote_timestamp quote_max_age_secs now)
        intro _ _
        step_ok_or (u128_checked_add_opt (UScalar.cast .U128 quote_timestamp)
          (UScalar.cast .U128 quote_max_age_secs))
        intro qvu _
        by_cases hfd : now > m.fund_deadline
        · simp [hfd]
        · simp only [hfd, ↓reduceIte]
          by_cases hlim : vlim > m.fund_deadline
          · simp [hlim]
          · simp only [hlim, ↓reduceIte]
            by_cases hqgt : qvu > IScalar.hcast .U128 m.fund_deadline
            · simp [hqgt]
            · simp only [hqgt, ↓reduceIte]
              by_cases hmd : now >= m.match_deadline
              · simp [hmd]
              · simp only [hmd, ↓reduceIte]
                by_cases ht0 : tranche_lamports = 0#u64
                · simp [ht0]
                · simp only [ht0, ↓reduceIte]
                  by_cases htmax : tranche_lamports > pool.max_tranche_lamports
                  · simp [htmax]
                  · simp only [htmax, ↓reduceIte]
                    by_cases hle_free : tranche_lamports <= pool.free_lamports
                    · simp only [hle_free, ↓reduceIte]
                      have ht_le_free : tranche_lamports.val ≤ pool.free_lamports.val := by
                        simpa using hle_free
                      step_ok_or (u32_checked_mul_opt pool.skew_margin_secs 2#u32)
                      intro v2u _
                      by_cases hcw : claim_window_secs <= v2u
                      · simp [hcw]
                      · simp only [hcw, ↓reduceIte]
                        cases hdw : daily_window with
                        | none =>
                          step_res (claim_window_end_spec m.match_deadline claim_window_secs pool.max_claim_window_secs)
                          intro _ _
                          step_ok_or (u64_checked_sub_opt pool.free_lamports tranche_lamports)
                          intro _ _
                          step_ok_or (u64_checked_add_opt pool.locked_lamports tranche_lamports)
                          intro _ _
                          open_res
                          exact ⟨by omega, le_refl _, rfl, fun hlt => by omega, fun _ => rfl⟩
                        | some w =>
                          step_res (plan_daily_tranche_rollover_spec w tranche_lamports now)
                          intro _ _
                          step_res (claim_window_end_spec m.match_deadline claim_window_secs pool.max_claim_window_secs)
                          intro _ _
                          step_ok_or (u64_checked_sub_opt pool.free_lamports tranche_lamports)
                          intro _ _
                          step_ok_or (u64_checked_add_opt pool.locked_lamports tranche_lamports)
                          intro _ _
                          open_res
                          exact ⟨by omega, le_refl _, rfl, fun hlt => by omega, fun _ => rfl⟩
                    · simp [hle_free]

/-! ============================================================================
    SECTION 2: TIER 1 — EXACT SPECIFICATIONS FOR ALL 6 SHORTFALL FUNCTIONS
    ============================================================================ -/

/-! ### 2.1 `check_pool_withdraw_shortfall_clear` -/

/-- Exact 3-way classification of `check_pool_withdraw_shortfall_clear`:
    - `Ok ()` iff both `total_shortfall_lamports = 0` and `total_pending_shortfall_lamports = 0`;
    - `Err ShortfallOutstanding` iff their sum is in `(0, U64.MAX]`;
    - `Err ArithmeticOverflow` iff their sum overflows `u64`. -/
theorem check_pool_withdraw_shortfall_clear_exact (shortfall : CoreXPoolShortfall) :
    (shortfall.total_shortfall_lamports.val = 0 ∧
      shortfall.total_pending_shortfall_lamports.val = 0 →
      check_pool_withdraw_shortfall_clear shortfall = ok (core.result.Result.Ok ())) ∧
    (0 < shortfall.total_shortfall_lamports.val + shortfall.total_pending_shortfall_lamports.val ∧
      shortfall.total_shortfall_lamports.val + shortfall.total_pending_shortfall_lamports.val ≤ 2 ^ 64 - 1 →
      check_pool_withdraw_shortfall_clear shortfall =
        ok (core.result.Result.Err XChainCoreError.ShortfallOutstanding)) ∧
    (2 ^ 64 - 1 < shortfall.total_shortfall_lamports.val + shortfall.total_pending_shortfall_lamports.val →
      check_pool_withdraw_shortfall_clear shortfall =
        ok (core.result.Result.Err XChainCoreError.ArithmeticOverflow)) := by
  unfold check_pool_withdraw_shortfall_clear
  simp only [lift, bind_ok]
  have hspec := U64.checked_add_bv_spec shortfall.total_shortfall_lamports
    shortfall.total_pending_shortfall_lamports
  have hmax : U64.max = 2 ^ 64 - 1 := by simp [U64.max, U64.numBits]
  refine ⟨?_, ?_, ?_⟩
  · rintro ⟨h1, h2⟩
    obtain ⟨v, hv_eq, hv_val⟩ := u64_checked_add_some
      (a := shortfall.total_shortfall_lamports)
      (b := shortfall.total_pending_shortfall_lamports) (by omega)
    rw [hv_eq]
    simp only [core.option.Option.ok_or, core.result.Result.Insts.CoreOpsTry.branch, bind_ok]
    have hnotgt : ¬ (v > 0#u64) := by simp [gt_iff_lt]; omega
    simp [hnotgt]
  · rintro ⟨hpos, hle⟩
    obtain ⟨v, hv_eq, hv_val⟩ := u64_checked_add_some
      (a := shortfall.total_shortfall_lamports)
      (b := shortfall.total_pending_shortfall_lamports) hle
    rw [hv_eq]
    simp only [core.option.Option.ok_or, core.result.Result.Insts.CoreOpsTry.branch, bind_ok]
    have hgt : v > 0#u64 := by simp [gt_iff_lt]; omega
    simp [hgt]
  · intro hovf
    cases hc : U64.checked_add shortfall.total_shortfall_lamports
        shortfall.total_pending_shortfall_lamports with
    | none =>
      simp [core.option.Option.ok_or, core.result.Result.Insts.CoreOpsTry.branch, bind_ok]
    | some v =>
      rw [hc] at hspec
      have hv_lt := u64_val_lt v
      omega

/-- Exact biconditional for `check_pool_withdraw_shortfall_clear`:
    operator float withdrawal is permitted **if and only if** both pending and
    finalized shortfall totals are zero. -/
theorem check_pool_withdraw_shortfall_clear_ok_iff (shortfall : CoreXPoolShortfall) :
    check_pool_withdraw_shortfall_clear shortfall = ok (core.result.Result.Ok ()) ↔
      shortfall.total_shortfall_lamports.val = 0 ∧
      shortfall.total_pending_shortfall_lamports.val = 0 := by
  have ⟨hok, hout, hovf⟩ := check_pool_withdraw_shortfall_clear_exact shortfall
  constructor
  · intro h
    by_contra hne
    have hpos : 0 < shortfall.total_shortfall_lamports.val +
        shortfall.total_pending_shortfall_lamports.val := by omega
    by_cases hle : shortfall.total_shortfall_lamports.val +
        shortfall.total_pending_shortfall_lamports.val ≤ 2 ^ 64 - 1
    · have herr := hout ⟨hpos, hle⟩
      rw [h] at herr
      cases ok_inj herr
    · have herr := hovf (by omega)
      rw [h] at herr
      cases ok_inj herr
  · exact hok

/-- Exact withdrawal-blocking biconditional: whenever ANY pending or finalized
    shortfall exists (`total_pending > 0 ∨ total_shortfall > 0`), operator withdrawal
    is unconditionally blocked with an error (`ShortfallOutstanding` or `ArithmeticOverflow`). -/
theorem check_pool_withdraw_shortfall_blocked_iff (shortfall : CoreXPoolShortfall) :
    (∃ e, check_pool_withdraw_shortfall_clear shortfall = ok (core.result.Result.Err e)) ↔
      0 < shortfall.total_pending_shortfall_lamports.val ∨
      0 < shortfall.total_shortfall_lamports.val := by
  have ⟨hok, hout, hovf⟩ := check_pool_withdraw_shortfall_clear_exact shortfall
  constructor
  · rintro ⟨e, he⟩
    by_contra hzero
    have h1 : shortfall.total_shortfall_lamports.val = 0 := by omega
    have h2 : shortfall.total_pending_shortfall_lamports.val = 0 := by omega
    have hok' := hok ⟨h1, h2⟩
    rw [he] at hok'
    cases ok_inj hok'
  · intro hpos
    by_cases hle : shortfall.total_shortfall_lamports.val +
        shortfall.total_pending_shortfall_lamports.val ≤ 2 ^ 64 - 1
    · exact ⟨XChainCoreError.ShortfallOutstanding, hout ⟨by omega, hle⟩⟩
    · exact ⟨XChainCoreError.ArithmeticOverflow, hovf (by omega)⟩

/-! ### 2.2 `available_pool_free_for_lock` -/

/-- Exact complete specification of `available_pool_free_for_lock`:
    - Operators always get `Ok (pool.free.saturating_sub shortfall.total_shortfall)`.
    - Non-operators get `Err PoolInsufficient` iff `pool.free < total_shortfall`,
      and otherwise get `Ok (pool.free.saturating_sub shortfall.total_shortfall)`. -/
theorem available_pool_free_for_lock_exact
    (pool : CoreXPool) (shortfall : CoreXPoolShortfall) (is_operator : Bool) :
    (is_operator = true →
      available_pool_free_for_lock pool shortfall is_operator =
        ok (core.result.Result.Ok
          (core.num.U64.saturating_sub pool.free_lamports shortfall.total_shortfall_lamports))) ∧
    (is_operator = false → pool.free_lamports.val < shortfall.total_shortfall_lamports.val →
      available_pool_free_for_lock pool shortfall is_operator =
        ok (core.result.Result.Err XChainCoreError.PoolInsufficient)) ∧
    (is_operator = false → shortfall.total_shortfall_lamports.val ≤ pool.free_lamports.val →
      available_pool_free_for_lock pool shortfall is_operator =
        ok (core.result.Result.Ok
          (core.num.U64.saturating_sub pool.free_lamports shortfall.total_shortfall_lamports))) := by
  unfold available_pool_free_for_lock
  refine ⟨?_, ?_, ?_⟩
  · intro hop; subst hop; simp [lift, bind_ok]
  · intro hno hlt; subst hno
    have hlt' : pool.free_lamports < shortfall.total_shortfall_lamports := by simpa using hlt
    simp [hlt']
  · intro hno hle; subst hno
    have hnotlt : ¬ (pool.free_lamports < shortfall.total_shortfall_lamports) := by
      simp; omega
    simp [hnotlt, lift, bind_ok]

/-- Exact ring-fencing theorem for `available_pool_free_for_lock`:
    for ANY caller (operator or non-operator), every returned `avail` equals
    `pool.free.saturating_sub total_shortfall`, so locking any tranche `locked ≤ avail`
    NEVER touches even 1 lamport of the earmarked shortfall reserve `min(pool.free, total_shortfall)`. -/
theorem available_pool_free_for_lock_ringfence
    (pool : CoreXPool) (shortfall : CoreXPoolShortfall) (is_operator : Bool)
    {avail : Std.U64}
    (h : available_pool_free_for_lock pool shortfall is_operator = ok (core.result.Result.Ok avail)) :
    avail = core.num.U64.saturating_sub pool.free_lamports shortfall.total_shortfall_lamports ∧
    avail.val = pool.free_lamports.val - shortfall.total_shortfall_lamports.val ∧
    avail.val ≤ pool.free_lamports.val ∧
    (is_operator = false → shortfall.total_shortfall_lamports.val ≤ pool.free_lamports.val) ∧
    (∀ locked : ℕ, locked ≤ avail.val →
      min (pool.free_lamports.val - locked) shortfall.total_shortfall_lamports.val =
        min pool.free_lamports.val shortfall.total_shortfall_lamports.val ∧
      (shortfall.total_shortfall_lamports.val ≤ pool.free_lamports.val →
        shortfall.total_shortfall_lamports.val ≤ pool.free_lamports.val - locked)) := by
  have ⟨hop, hno_lt, hno_ge⟩ := available_pool_free_for_lock_exact pool shortfall is_operator
  have heq : avail = core.num.U64.saturating_sub pool.free_lamports shortfall.total_shortfall_lamports := by
    cases is_operator with
    | true =>
      have h1 := hop rfl
      rw [h] at h1
      cases ok_inj h1; rfl
    | false =>
      by_cases hlt : pool.free_lamports.val < shortfall.total_shortfall_lamports.val
      · have h1 := hno_lt rfl hlt
        rw [h] at h1
        cases ok_inj h1
      · have h1 := hno_ge rfl (by omega)
        rw [h] at h1
        cases ok_inj h1; rfl
  have hval : avail.val = pool.free_lamports.val - shortfall.total_shortfall_lamports.val := by
    rw [heq, u64_saturating_sub_val]
  refine ⟨heq, hval, by omega, ?_, ?_⟩
  · intro hno
    by_contra hlt
    have h1 := hno_lt hno (by omega)
    rw [h] at h1
    cases ok_inj h1
  · intro locked hlocked
    exact ⟨by omega, fun hge => by omega⟩

/-! ### 2.3 `plan_accrue_pending_shortfall` & `plan_clear_pending_shortfall` -/

/-- Exact complete specification of `plan_accrue_pending_shortfall` covering both
    success (zero and positive delta) and exact overflow / underflow rejection. -/
theorem plan_accrue_pending_shortfall_exact
    (pool_shortfall : CoreXPoolShortfall) (signed_tranche locked_tranche : Std.U64) :
    ((signed_tranche.val < locked_tranche.val ∨
        2 ^ 64 - 1 < pool_shortfall.total_pending_shortfall_lamports.val +
          (signed_tranche.val - locked_tranche.val)) →
      plan_accrue_pending_shortfall pool_shortfall signed_tranche locked_tranche =
        ok (core.result.Result.Err XChainCoreError.ArithmeticOverflow)) ∧
    (locked_tranche.val ≤ signed_tranche.val →
      pool_shortfall.total_pending_shortfall_lamports.val +
        (signed_tranche.val - locked_tranche.val) ≤ 2 ^ 64 - 1 →
      ∃ psf' msf' delta,
        plan_accrue_pending_shortfall pool_shortfall signed_tranche locked_tranche =
          ok (core.result.Result.Ok (psf', msf', delta)) ∧
        delta.val = signed_tranche.val - locked_tranche.val ∧
        psf'.total_shortfall_lamports = pool_shortfall.total_shortfall_lamports ∧
        psf'.total_pending_shortfall_lamports.val =
          pool_shortfall.total_pending_shortfall_lamports.val + delta.val ∧
        msf'.pending_shortfall_lamports = delta ∧
        msf'.owed_shortfall_lamports = 0#u64) := by
  unfold plan_accrue_pending_shortfall
  simp only [lift, bind_ok]
  have hsub_spec := U64.checked_sub_bv_spec signed_tranche locked_tranche
  have hmax : U64.max = 2 ^ 64 - 1 := by simp [U64.max, U64.numBits]
  refine ⟨?_, ?_⟩
  · intro herr
    rcases herr with hlt | hovf
    · cases hc : U64.checked_sub signed_tranche locked_tranche with
      | none =>
        simp [core.option.Option.ok_or, core.result.Result.Insts.CoreOpsTry.branch, bind_ok]
      | some d =>
        rw [hc] at hsub_spec; omega
    · by_cases hle : locked_tranche.val ≤ signed_tranche.val
      · obtain ⟨d, hd_eq, hd_val⟩ := u64_checked_sub_some hle
        rw [hd_eq]
        simp only [core.option.Option.ok_or, core.result.Result.Insts.CoreOpsTry.branch, bind_ok]
        have hd_ne0 : d ≠ 0#u64 := by
          intro h0
          have htp := u64_val_lt pool_shortfall.total_pending_shortfall_lamports
          have hd0 : d.val = 0 := by rw [h0]; decide
          omega
        simp only [hd_ne0, ↓reduceIte]
        have hadd_spec := U64.checked_add_bv_spec pool_shortfall.total_pending_shortfall_lamports d
        cases ha : U64.checked_add pool_shortfall.total_pending_shortfall_lamports d with
        | none =>
          simp [bind_ok]
        | some v =>
          rw [ha] at hadd_spec
          have hv_lt := u64_val_lt v
          omega
      · cases hc : U64.checked_sub signed_tranche locked_tranche with
        | none =>
          simp [core.option.Option.ok_or, core.result.Result.Insts.CoreOpsTry.branch, bind_ok]
        | some d =>
          rw [hc] at hsub_spec; omega
  · intro hle hsum
    obtain ⟨d, hd_eq, hd_val⟩ := u64_checked_sub_some hle
    rw [hd_eq]
    simp only [core.option.Option.ok_or, core.result.Result.Insts.CoreOpsTry.branch, bind_ok]
    by_cases hd0 : d = 0#u64
    · subst hd0
      have h0val : (0#u64 : Std.U64).val = 0 := by decide
      simp only [↓reduceIte]
      exact ⟨pool_shortfall,
        { pending_shortfall_lamports := 0#u64, owed_shortfall_lamports := 0#u64 },
        0#u64, rfl, hd_val, rfl, by rw [h0val, Nat.add_zero], rfl, rfl⟩
    · simp only [hd0, ↓reduceIte]
      obtain ⟨v1, hv1_eq, hv1_val⟩ := u64_checked_add_some
        (a := pool_shortfall.total_pending_shortfall_lamports) (b := d) (by omega)
      rw [hv1_eq]
      simp only [bind_ok]
      exact ⟨{ pool_shortfall with total_pending_shortfall_lamports := v1 },
        { pending_shortfall_lamports := d, owed_shortfall_lamports := 0#u64 },
        d, rfl, hd_val, rfl, hv1_val, rfl, rfl⟩

/-- WP-style postcondition specification for `plan_accrue_pending_shortfall`. -/
theorem plan_accrue_pending_shortfall_spec
    (pool_shortfall : CoreXPoolShortfall) (signed_tranche locked_tranche : Std.U64) :
    plan_accrue_pending_shortfall pool_shortfall signed_tranche locked_tranche
      ⦃ resPost fun t =>
        let (psf', msf', delta) := t
        locked_tranche.val ≤ signed_tranche.val ∧
        delta.val = signed_tranche.val - locked_tranche.val ∧
        psf'.total_shortfall_lamports = pool_shortfall.total_shortfall_lamports ∧
        psf'.total_pending_shortfall_lamports.val =
          pool_shortfall.total_pending_shortfall_lamports.val + delta.val ∧
        msf'.pending_shortfall_lamports = delta ∧
        msf'.owed_shortfall_lamports = 0#u64 ⦄ := by
  have ⟨herr, hok⟩ := plan_accrue_pending_shortfall_exact pool_shortfall signed_tranche locked_tranche
  by_cases hcond : locked_tranche.val ≤ signed_tranche.val ∧
      pool_shortfall.total_pending_shortfall_lamports.val +
        (signed_tranche.val - locked_tranche.val) ≤ 2 ^ 64 - 1
  · obtain ⟨psf', msf', delta, heq, h1, h2, h3, h4, h5⟩ := hok hcond.1 hcond.2
    rw [heq]; open_res
    exact ⟨hcond.1, h1, h2, h3, h4, h5⟩
  · have hbad : signed_tranche.val < locked_tranche.val ∨
        2 ^ 64 - 1 < pool_shortfall.total_pending_shortfall_lamports.val +
          (signed_tranche.val - locked_tranche.val) := by omega
    rw [herr hbad]; simp

/-- Exact total specification of `plan_clear_pending_shortfall`:
    always succeeds without panic or overflow, zeros `match_shortfall.pending_shortfall_lamports`,
    subtracts it from `pool_shortfall.total_pending_shortfall_lamports`, and preserves both
    `total_shortfall_lamports` and `owed_shortfall_lamports`. -/
theorem plan_clear_pending_shortfall_exact
    (pool_shortfall : CoreXPoolShortfall) (match_shortfall : CoreXMatchShortfall) :
    ∃ psf' msf',
      plan_clear_pending_shortfall pool_shortfall match_shortfall = ok (psf', msf') ∧
      psf'.total_shortfall_lamports = pool_shortfall.total_shortfall_lamports ∧
      psf'.total_pending_shortfall_lamports.val =
        pool_shortfall.total_pending_shortfall_lamports.val -
          match_shortfall.pending_shortfall_lamports.val ∧
      msf'.pending_shortfall_lamports = 0#u64 ∧
      msf'.owed_shortfall_lamports = match_shortfall.owed_shortfall_lamports := by
  unfold plan_clear_pending_shortfall
  simp only [lift, bind_ok]
  refine ⟨_, _, rfl, rfl, u64_saturating_sub_val _ _, rfl, rfl⟩

/-- Exact round-trip cancellation: accruing pending shortfall and then clearing it
    restores `pool_shortfall` identically and zeroes `match_shortfall`. -/
theorem accrue_then_clear_pending_shortfall_cancels
    (pool_shortfall : CoreXPoolShortfall) (signed_tranche locked_tranche : Std.U64)
    {psf1 : CoreXPoolShortfall} {msf1 : CoreXMatchShortfall} {delta : Std.U64}
    (hacc : plan_accrue_pending_shortfall pool_shortfall signed_tranche locked_tranche =
      ok (core.result.Result.Ok (psf1, msf1, delta))) :
    plan_clear_pending_shortfall psf1 msf1 =
      ok (pool_shortfall,
        { pending_shortfall_lamports := 0#u64, owed_shortfall_lamports := 0#u64 }) := by
  obtain ⟨_, _, hts, htp, hmp, hmo⟩ :=
    ok_val_of_res_spec (plan_accrue_pending_shortfall_spec pool_shortfall signed_tranche locked_tranche) hacc
  obtain ⟨psf2, msf2, hcl_eq, hts2, htp2, hmp2, hmo2⟩ := plan_clear_pending_shortfall_exact psf1 msf1
  rw [hcl_eq]
  congr 1
  apply Prod.ext
  · cases psf2; cases pool_shortfall; dsimp only at *
    simp only [CoreXPoolShortfall.mk.injEq]
    exact ⟨by rw [hts2, hts], UScalar.eq_of_val_eq (by rw [htp2, hmp, htp]; omega)⟩
  · cases msf2; dsimp only at *
    simp only [CoreXMatchShortfall.mk.injEq]
    exact ⟨hmp2, by rw [hmo2, hmo]⟩

/-- Clearing pending shortfall is idempotent. -/
theorem plan_clear_pending_shortfall_idempotent
    (pool_shortfall : CoreXPoolShortfall) (match_shortfall : CoreXMatchShortfall) :
    Std.bind (plan_clear_pending_shortfall pool_shortfall match_shortfall)
      (fun p => plan_clear_pending_shortfall p.1 p.2) =
    plan_clear_pending_shortfall pool_shortfall match_shortfall := by
  obtain ⟨psf1, msf1, h1, _, _, hmp1, _⟩ :=
    plan_clear_pending_shortfall_exact pool_shortfall match_shortfall
  obtain ⟨psf2, msf2, h2, hts2, htp2, hmp2, hmo2⟩ :=
    plan_clear_pending_shortfall_exact psf1 msf1
  rw [h1, bind_ok, h2]
  congr 1
  apply Prod.ext
  · cases psf1; cases psf2; dsimp only at *
    simp only [CoreXPoolShortfall.mk.injEq]
    have h0 : (0#u64 : Std.U64).val = 0 := by decide
    exact ⟨hts2, UScalar.eq_of_val_eq (by rw [htp2, hmp1]; omega)⟩
  · cases msf1; cases msf2; dsimp only at *
    simp only [CoreXMatchShortfall.mk.injEq]
    exact ⟨by rw [hmp2, hmp1], hmo2⟩

/-! ### 2.4 `plan_settle_shortfall` -/

/-- Exact complete specification of `plan_settle_shortfall`:
    - Always clears `match_shortfall.pending_shortfall_lamports` to `0` and subtracts it
      from `pool_shortfall.total_pending_shortfall_lamports`.
    - On non-`WinAll` (or `pending = 0`), ALWAYS succeeds with `newly_owed = 0` and
      leaves `total_shortfall` and `owed_shortfall` unchanged.
    - On `WinAll` with `pending > 0`, fails with `Err ArithmeticOverflow` iff either
      `total_shortfall + pending` or `owed + pending` overflows `u64`, and otherwise
      promotes `pending` 1-for-1 into `total_shortfall` and `owed_shortfall`,
      strictly conserving total shortfall commitments! -/
theorem plan_settle_shortfall_exact
    (pool_shortfall : CoreXPoolShortfall) (match_shortfall : CoreXMatchShortfall)
    (outcome : XOutcomeCore) (local_is_p1 : Bool) :
    ((match_shortfall.pending_shortfall_lamports.val = 0 ∨
        isWinAllBool outcome local_is_p1 = false) →
      ∃ psf' msf',
        plan_settle_shortfall pool_shortfall match_shortfall outcome local_is_p1 =
          ok (core.result.Result.Ok (psf', msf', 0#u64)) ∧
        psf'.total_shortfall_lamports = pool_shortfall.total_shortfall_lamports ∧
        psf'.total_pending_shortfall_lamports.val =
          pool_shortfall.total_pending_shortfall_lamports.val -
            match_shortfall.pending_shortfall_lamports.val ∧
        msf'.pending_shortfall_lamports = 0#u64 ∧
        msf'.owed_shortfall_lamports = match_shortfall.owed_shortfall_lamports) ∧
    (0 < match_shortfall.pending_shortfall_lamports.val →
      isWinAllBool outcome local_is_p1 = true →
      (2 ^ 64 - 1 < pool_shortfall.total_shortfall_lamports.val +
          match_shortfall.pending_shortfall_lamports.val ∨
        2 ^ 64 - 1 < match_shortfall.owed_shortfall_lamports.val +
          match_shortfall.pending_shortfall_lamports.val) →
      plan_settle_shortfall pool_shortfall match_shortfall outcome local_is_p1 =
        ok (core.result.Result.Err XChainCoreError.ArithmeticOverflow)) ∧
    (0 < match_shortfall.pending_shortfall_lamports.val →
      isWinAllBool outcome local_is_p1 = true →
      pool_shortfall.total_shortfall_lamports.val +
        match_shortfall.pending_shortfall_lamports.val ≤ 2 ^ 64 - 1 →
      match_shortfall.owed_shortfall_lamports.val +
        match_shortfall.pending_shortfall_lamports.val ≤ 2 ^ 64 - 1 →
      ∃ psf' msf',
        plan_settle_shortfall pool_shortfall match_shortfall outcome local_is_p1 =
          ok (core.result.Result.Ok (psf', msf', match_shortfall.pending_shortfall_lamports)) ∧
        psf'.total_shortfall_lamports.val =
          pool_shortfall.total_shortfall_lamports.val +
            match_shortfall.pending_shortfall_lamports.val ∧
        psf'.total_pending_shortfall_lamports.val =
          pool_shortfall.total_pending_shortfall_lamports.val -
            match_shortfall.pending_shortfall_lamports.val ∧
        msf'.pending_shortfall_lamports = 0#u64 ∧
        msf'.owed_shortfall_lamports.val =
          match_shortfall.owed_shortfall_lamports.val +
            match_shortfall.pending_shortfall_lamports.val ∧
        -- Exact per-match commitment conservation
        msf'.owed_shortfall_lamports.val + msf'.pending_shortfall_lamports.val =
          match_shortfall.owed_shortfall_lamports.val +
            match_shortfall.pending_shortfall_lamports.val ∧
        -- Exact pool-level commitment conservation when pool_pending ≥ match_pending
        (match_shortfall.pending_shortfall_lamports.val ≤
            pool_shortfall.total_pending_shortfall_lamports.val →
          psf'.total_shortfall_lamports.val + psf'.total_pending_shortfall_lamports.val =
            pool_shortfall.total_shortfall_lamports.val +
              pool_shortfall.total_pending_shortfall_lamports.val)) := by
  unfold plan_settle_shortfall
  obtain ⟨cp, cm, hcl_eq, hcp_ts, hcp_tp, hcm_p, hcm_o⟩ :=
    plan_clear_pending_shortfall_exact pool_shortfall match_shortfall
  rw [hcl_eq]
  simp only [bind_ok, uncurry]
  have hmax : U64.max = 2 ^ 64 - 1 := by simp [U64.max, U64.numBits]
  refine ⟨?_, ?_, ?_⟩
  · intro hcase
    by_cases hp0 : match_shortfall.pending_shortfall_lamports = 0#u64
    · refine ⟨cp, cm, ?_, hcp_ts, hcp_tp, hcm_p, hcm_o⟩
      simp [hp0]
    · refine ⟨cp, cm, ?_, hcp_ts, hcp_tp, hcm_p, hcm_o⟩
      have hnw : isWinAllBool outcome local_is_p1 = false := by
        rcases hcase with hpz | hnw
        · exact False.elim (hp0 (UScalar.eq_of_val_eq (by simp; omega)))
        · exact hnw
      simp [hp0, is_xleg_win_all_spec, hnw]
  · intro hpos hwin hovf
    have hp_ne0 : match_shortfall.pending_shortfall_lamports ≠ 0#u64 := by
      intro h0; have : match_shortfall.pending_shortfall_lamports.val = 0 := by rw [h0]; decide
      omega
    simp only [hp_ne0, ↓reduceIte, is_xleg_win_all_spec, hwin, bind_ok, lift]
    rw [hcp_ts, hcm_o]
    rcases hovf with h1 | h2
    · have hspec := U64.checked_add_bv_spec pool_shortfall.total_shortfall_lamports
        match_shortfall.pending_shortfall_lamports
      cases ha : U64.checked_add pool_shortfall.total_shortfall_lamports
          match_shortfall.pending_shortfall_lamports with
      | none =>
        simp [core.option.Option.ok_or, core.result.Result.Insts.CoreOpsTry.branch, bind_ok]
      | some v =>
        rw [ha] at hspec; have := u64_val_lt v; omega
    · cases ha : U64.checked_add pool_shortfall.total_shortfall_lamports
          match_shortfall.pending_shortfall_lamports with
      | none =>
        simp [core.option.Option.ok_or, core.result.Result.Insts.CoreOpsTry.branch, bind_ok]
      | some v =>
        simp only [core.option.Option.ok_or, core.result.Result.Insts.CoreOpsTry.branch, bind_ok]
        have hspec := U64.checked_add_bv_spec match_shortfall.owed_shortfall_lamports
          match_shortfall.pending_shortfall_lamports
        cases ha1 : U64.checked_add match_shortfall.owed_shortfall_lamports
            match_shortfall.pending_shortfall_lamports with
        | none =>
          simp [bind_ok]
        | some v1 =>
          rw [ha1] at hspec; have := u64_val_lt v1; omega
  · intro hpos hwin hsum1 hsum2
    have hp_ne0 : match_shortfall.pending_shortfall_lamports ≠ 0#u64 := by
      intro h0; have : match_shortfall.pending_shortfall_lamports.val = 0 := by rw [h0]; decide
      omega
    simp only [hp_ne0, ↓reduceIte, is_xleg_win_all_spec, hwin, bind_ok, lift]
    rw [hcp_ts, hcm_o]
    obtain ⟨v, hv_eq, hv_val⟩ := u64_checked_add_some hsum1
    obtain ⟨v1, hv1_eq, hv1_val⟩ := u64_checked_add_some hsum2
    rw [hv_eq]
    simp only [core.option.Option.ok_or, core.result.Result.Insts.CoreOpsTry.branch, bind_ok]
    rw [hv1_eq]
    simp only [bind_ok]
    have h0val : (0#u64 : Std.U64).val = 0 := by decide
    refine ⟨{ cp with total_shortfall_lamports := v },
      { pending_shortfall_lamports := 0#u64, owed_shortfall_lamports := v1 },
      rfl, hv_val, hcp_tp, rfl, hv1_val, ?_, ?_⟩
    · dsimp only; rw [h0val]; omega
    · intro hle; dsimp only; omega

/-- WP-style postcondition specification for `plan_settle_shortfall`. -/
theorem plan_settle_shortfall_spec
    (pool_shortfall : CoreXPoolShortfall) (match_shortfall : CoreXMatchShortfall)
    (outcome : XOutcomeCore) (local_is_p1 : Bool) :
    plan_settle_shortfall pool_shortfall match_shortfall outcome local_is_p1
      ⦃ resPost fun t =>
        let (psf', msf', newly_owed) := t
        msf'.pending_shortfall_lamports = 0#u64 ∧
        psf'.total_pending_shortfall_lamports.val =
          pool_shortfall.total_pending_shortfall_lamports.val -
            match_shortfall.pending_shortfall_lamports.val ∧
        newly_owed.val ≤ match_shortfall.pending_shortfall_lamports.val ∧
        psf'.total_shortfall_lamports.val =
          pool_shortfall.total_shortfall_lamports.val + newly_owed.val ∧
        msf'.owed_shortfall_lamports.val =
          match_shortfall.owed_shortfall_lamports.val + newly_owed.val ∧
        (isWinAllBool outcome local_is_p1 = true →
          newly_owed = match_shortfall.pending_shortfall_lamports) ∧
        (isWinAllBool outcome local_is_p1 = false →
          newly_owed = 0#u64) ⦄ := by
  have ⟨hcase0, hovf, hwin_ok⟩ :=
    plan_settle_shortfall_exact pool_shortfall match_shortfall outcome local_is_p1
  by_cases hp0 : match_shortfall.pending_shortfall_lamports.val = 0
  · obtain ⟨psf', msf', heq, hts, htp, hmp, hmo⟩ := hcase0 (Or.inl hp0)
    rw [heq]; open_res
    have h0v : (0#u64 : Std.U64).val = 0 := by decide
    have hpeq : match_shortfall.pending_shortfall_lamports = 0#u64 :=
      UScalar.eq_of_val_eq (by rw [hp0, h0v])
    exact ⟨hmp, htp, by omega, by rw [hts, h0v, Nat.add_zero],
      by rw [hmo, h0v, Nat.add_zero], fun _ => hpeq.symm, fun _ => rfl⟩
  · cases hw : isWinAllBool outcome local_is_p1 with
    | false =>
      obtain ⟨psf', msf', heq, hts, htp, hmp, hmo⟩ := hcase0 (Or.inr hw)
      rw [heq]; open_res
      have h0v : (0#u64 : Std.U64).val = 0 := by decide
      exact ⟨hmp, htp, by omega, by rw [hts, h0v, Nat.add_zero],
        by rw [hmo, h0v, Nat.add_zero], fun h => Bool.noConfusion h, fun _ => rfl⟩
    | true =>
      by_cases hsum :
          pool_shortfall.total_shortfall_lamports.val +
            match_shortfall.pending_shortfall_lamports.val ≤ 2 ^ 64 - 1 ∧
          match_shortfall.owed_shortfall_lamports.val +
            match_shortfall.pending_shortfall_lamports.val ≤ 2 ^ 64 - 1
      · obtain ⟨psf', msf', heq, hts, htp, hmp, hmo, _, _⟩ :=
          hwin_ok (by omega) hw hsum.1 hsum.2
        rw [heq]; open_res
        exact ⟨hmp, htp, le_refl _, hts, hmo, fun _ => rfl, fun h => Bool.noConfusion h⟩
      · have hbad :
            2 ^ 64 - 1 < pool_shortfall.total_shortfall_lamports.val +
              match_shortfall.pending_shortfall_lamports.val ∨
            2 ^ 64 - 1 < match_shortfall.owed_shortfall_lamports.val +
              match_shortfall.pending_shortfall_lamports.val := by omega
        rw [hovf (by omega) hw hbad]; simp

/-- Accruing pending shortfall and then settling with ANY non-`WinAll` outcome
    identically cancels all pending shortfall and restores `pool_shortfall`. -/
theorem accrue_then_settle_non_win_all_cancels
    (pool_shortfall : CoreXPoolShortfall) (signed_tranche locked_tranche : Std.U64)
    (outcome : XOutcomeCore) (local_is_p1 : Bool)
    (hnw : isWinAllBool outcome local_is_p1 = false)
    {psf1 : CoreXPoolShortfall} {msf1 : CoreXMatchShortfall} {delta : Std.U64}
    (hacc : plan_accrue_pending_shortfall pool_shortfall signed_tranche locked_tranche =
      ok (core.result.Result.Ok (psf1, msf1, delta))) :
    plan_settle_shortfall psf1 msf1 outcome local_is_p1 =
      ok (core.result.Result.Ok
        (pool_shortfall,
          { pending_shortfall_lamports := 0#u64, owed_shortfall_lamports := 0#u64 },
          0#u64)) := by
  obtain ⟨_, _, hts, htp, hmp, hmo⟩ :=
    ok_val_of_res_spec (plan_accrue_pending_shortfall_spec pool_shortfall signed_tranche locked_tranche) hacc
  obtain ⟨psf2, msf2, hset, hts2, htp2, hmp2, hmo2⟩ :=
    (plan_settle_shortfall_exact psf1 msf1 outcome local_is_p1).1 (Or.inr hnw)
  rw [hset]
  congr 1; congr 1
  apply Prod.ext
  · cases psf2; cases pool_shortfall; dsimp only at *
    simp only [CoreXPoolShortfall.mk.injEq]
    exact ⟨by rw [hts2, hts], UScalar.eq_of_val_eq (by rw [htp2, hmp, htp]; omega)⟩
  · apply Prod.ext
    · cases msf2; dsimp only at *
      simp only [CoreXMatchShortfall.mk.injEq]
      exact ⟨hmp2, by rw [hmo2, hmo]⟩
    · rfl

/-- Accruing `delta` pending shortfall and settling with a `WinAll` outcome converts `delta`
    1-for-1 into `owed_shortfall = delta` and `total_shortfall + delta`, restoring
    `total_pending_shortfall_lamports` to its exact pre-accrual value! -/
theorem accrue_then_settle_win_all_conserves_commitment
    (pool_shortfall : CoreXPoolShortfall) (signed_tranche locked_tranche : Std.U64)
    (outcome : XOutcomeCore) (local_is_p1 : Bool)
    (hwin : isWinAllBool outcome local_is_p1 = true)
    {psf1 psf2 : CoreXPoolShortfall} {msf1 msf2 : CoreXMatchShortfall} {delta newly_owed : Std.U64}
    (hacc : plan_accrue_pending_shortfall pool_shortfall signed_tranche locked_tranche =
      ok (core.result.Result.Ok (psf1, msf1, delta)))
    (hset : plan_settle_shortfall psf1 msf1 outcome local_is_p1 =
      ok (core.result.Result.Ok (psf2, msf2, newly_owed))) :
    newly_owed = delta ∧
    psf2.total_pending_shortfall_lamports = pool_shortfall.total_pending_shortfall_lamports ∧
    psf2.total_shortfall_lamports.val = pool_shortfall.total_shortfall_lamports.val + delta.val ∧
    msf2.pending_shortfall_lamports = 0#u64 ∧
    msf2.owed_shortfall_lamports = delta ∧
    psf2.total_shortfall_lamports.val + psf2.total_pending_shortfall_lamports.val =
      psf1.total_shortfall_lamports.val + psf1.total_pending_shortfall_lamports.val := by
  obtain ⟨_, _, hts1, htp1, hmp1, hmo1⟩ :=
    ok_val_of_res_spec (plan_accrue_pending_shortfall_spec pool_shortfall signed_tranche locked_tranche) hacc
  obtain ⟨hmp2, htp2, _, hts2, hmo2, hno_win, _⟩ :=
    ok_val_of_res_spec (plan_settle_shortfall_spec psf1 msf1 outcome local_is_p1) hset
  have hno_eq : newly_owed = delta := by rw [hno_win hwin, hmp1]
  have hmo1_0 : msf1.owed_shortfall_lamports.val = 0 := by rw [hmo1]; decide
  have htp2_eq : psf2.total_pending_shortfall_lamports =
      pool_shortfall.total_pending_shortfall_lamports :=
    UScalar.eq_of_val_eq (by rw [htp2, hmp1, htp1]; omega)
  have hmo2_eq : msf2.owed_shortfall_lamports = delta :=
    UScalar.eq_of_val_eq (by rw [hmo2, hmo1_0, hno_eq, Nat.zero_add])
  refine ⟨hno_eq, htp2_eq, by rw [hts2, hts1, hno_eq], hmp2, hmo2_eq, ?_⟩
  rw [hts2, hts1, hno_eq, htp2_eq]; omega

/-! ### 2.5 `plan_claim_xshortfall` -/

/-- Exact complete 4-way classification of `plan_claim_xshortfall`:
    1. `owed = 0` → `Err NothingToClaim`;
    2. `owed > 0 ∧ avail = 0` (including `pool.free = 0` or `pool_lamports ≤ pool_rent_floor`)
       → `Err PoolInsufficient`;
    3. `owed > 0 ∧ avail > 0 ∧ min(player_lamports + pay, U64.MAX) < min_player_post_balance`
       → `Err PoolInsufficient` (sub-rent dust protection);
    4. Otherwise ALWAYS succeeds (`Ok plan` — NEVER panics, NEVER overflows!) with
       exact `pay = min(min(pool.free, pool_lamports - pool_rent_floor), owed)`,
       zero over-redemption, and exact pool & shortfall decrements! -/
theorem plan_claim_xshortfall_exact
    (pool : CoreXPool) (pool_shortfall : CoreXPoolShortfall)
    (match_shortfall : CoreXMatchShortfall)
    (pool_lamports pool_rent_floor player_lamports min_player_post_balance : Std.U64) :
    let spendable := pool_lamports.val - pool_rent_floor.val
    let avail := min pool.free_lamports.val spendable
    let owed := match_shortfall.owed_shortfall_lamports.val
    let pay := min avail owed
    (owed = 0 →
      plan_claim_xshortfall pool pool_shortfall match_shortfall
        pool_lamports pool_rent_floor player_lamports min_player_post_balance =
        ok (core.result.Result.Err XChainCoreError.NothingToClaim)) ∧
    (0 < owed → avail = 0 →
      plan_claim_xshortfall pool pool_shortfall match_shortfall
        pool_lamports pool_rent_floor player_lamports min_player_post_balance =
        ok (core.result.Result.Err XChainCoreError.PoolInsufficient)) ∧
    (0 < owed → 0 < avail → min (player_lamports.val + pay) (2 ^ 64 - 1) < min_player_post_balance.val →
      plan_claim_xshortfall pool pool_shortfall match_shortfall
        pool_lamports pool_rent_floor player_lamports min_player_post_balance =
        ok (core.result.Result.Err XChainCoreError.PoolInsufficient)) ∧
    (0 < owed → 0 < avail → min_player_post_balance.val ≤ min (player_lamports.val + pay) (2 ^ 64 - 1) →
      ∃ plan,
        plan_claim_xshortfall pool pool_shortfall match_shortfall
          pool_lamports pool_rent_floor player_lamports min_player_post_balance =
          ok (core.result.Result.Ok plan) ∧
        plan.paid_lamports.val = pay ∧
        0 < plan.paid_lamports.val ∧
        plan.paid_lamports.val ≤ owed ∧
        plan.paid_lamports.val ≤ pool.free_lamports.val ∧
        plan.pool.free_lamports.val + plan.paid_lamports.val = pool.free_lamports.val ∧
        plan.pool.locked_lamports = pool.locked_lamports ∧
        plan.pool.max_tranche_lamports = pool.max_tranche_lamports ∧
        plan.pool.max_claim_window_secs = pool.max_claim_window_secs ∧
        plan.pool.skew_margin_secs = pool.skew_margin_secs ∧
        plan.match_shortfall.owed_shortfall_lamports.val + plan.paid_lamports.val = owed ∧
        plan.match_shortfall.pending_shortfall_lamports =
          match_shortfall.pending_shortfall_lamports ∧
        plan.pool_shortfall.total_shortfall_lamports.val =
          pool_shortfall.total_shortfall_lamports.val - plan.paid_lamports.val ∧
        plan.pool_shortfall.total_pending_shortfall_lamports =
          pool_shortfall.total_pending_shortfall_lamports ∧
        pool_rent_floor.val ≤ pool_lamports.val - plan.paid_lamports.val ∧
        min_player_post_balance.val ≤ min (player_lamports.val + plan.paid_lamports.val) (2 ^ 64 - 1)) := by
  dsimp only
  unfold plan_claim_xshortfall
  set sp_u64 := core.num.U64.saturating_sub pool_lamports pool_rent_floor
  have hsp_val : sp_u64.val = pool_lamports.val - pool_rent_floor.val := u64_saturating_sub_val _ _
  set av_u64 : Std.U64 := if pool.free_lamports < sp_u64 then pool.free_lamports else sp_u64
  have hav_val : av_u64.val = min pool.free_lamports.val (pool_lamports.val - pool_rent_floor.val) := by
    dsimp only [av_u64]
    by_cases hlt : pool.free_lamports < sp_u64
    · have h1 : pool.free_lamports.val < sp_u64.val := by simpa using hlt
      simp only [hlt, ↓reduceIte]; omega
    · have h1 : ¬ (pool.free_lamports.val < sp_u64.val) := by simpa using hlt
      simp only [hlt, ↓reduceIte]; omega
  set pay_u64 : Std.U64 :=
    if av_u64 < match_shortfall.owed_shortfall_lamports then av_u64
    else match_shortfall.owed_shortfall_lamports
  have hpay_val : pay_u64.val =
      min (min pool.free_lamports.val (pool_lamports.val - pool_rent_floor.val))
          match_shortfall.owed_shortfall_lamports.val := by
    dsimp only [pay_u64]
    by_cases hlt : av_u64 < match_shortfall.owed_shortfall_lamports
    · have h1 : av_u64.val < match_shortfall.owed_shortfall_lamports.val := by simpa using hlt
      simp only [hlt, ↓reduceIte]; omega
    · have h1 : ¬ (av_u64.val < match_shortfall.owed_shortfall_lamports.val) := by simpa using hlt
      simp only [hlt, ↓reduceIte]; omega
  have hbind_av :
      (if pool.free_lamports < sp_u64 then ok pool.free_lamports else ok sp_u64) = ok av_u64 := by
    dsimp only [av_u64]; split_ifs <;> rfl
  have hbind_pay :
      (if av_u64 < match_shortfall.owed_shortfall_lamports then ok av_u64
        else ok match_shortfall.owed_shortfall_lamports) = ok pay_u64 := by
    dsimp only [pay_u64]; split_ifs <;> rfl
  refine ⟨?_, ?_, ?_, ?_⟩
  · intro how0
    have heq0 : match_shortfall.owed_shortfall_lamports = 0#u64 :=
      UScalar.eq_of_val_eq (by simp; omega)
    simp [heq0]
  · intro how_pos hav0
    have hne0 : match_shortfall.owed_shortfall_lamports ≠ 0#u64 := by
      intro h0; have : match_shortfall.owed_shortfall_lamports.val = 0 := by rw [h0]; decide
      omega
    have hav_eq0 : av_u64 = 0#u64 := UScalar.eq_of_val_eq (by simp; omega)
    simp only [hne0, ↓reduceIte, lift, bind_ok]
    change (Std.bind (if pool.free_lamports < sp_u64 then ok pool.free_lamports else ok sp_u64) _) = _
    rw [hbind_av, bind_ok, hav_eq0]
    simp
  · intro how_pos hav_pos hdust
    have hne0 : match_shortfall.owed_shortfall_lamports ≠ 0#u64 := by
      intro h0; have : match_shortfall.owed_shortfall_lamports.val = 0 := by rw [h0]; decide
      omega
    have hav_ne0 : av_u64 ≠ 0#u64 := by
      intro h0; have : av_u64.val = 0 := by rw [h0]; decide
      omega
    simp only [hne0, ↓reduceIte, lift, bind_ok]
    change (Std.bind (if pool.free_lamports < sp_u64 then ok pool.free_lamports else ok sp_u64) _) = _
    rw [hbind_av, bind_ok]
    simp only [hav_ne0, ↓reduceIte]
    change (Std.bind (if av_u64 < match_shortfall.owed_shortfall_lamports then ok av_u64
      else ok match_shortfall.owed_shortfall_lamports) _) = _
    rw [hbind_pay, bind_ok]
    have hlt : core.num.U64.saturating_add player_lamports pay_u64 < min_player_post_balance := by
      have h1 : (core.num.U64.saturating_add player_lamports pay_u64).val < min_player_post_balance.val := by
        rw [u64_saturating_add_val, hpay_val]; exact hdust
      simpa using h1
    rw [ite_eq_left hlt]
  · intro how_pos hav_pos hrent_ok
    have hne0 : match_shortfall.owed_shortfall_lamports ≠ 0#u64 := by
      intro h0; have : match_shortfall.owed_shortfall_lamports.val = 0 := by rw [h0]; decide
      omega
    have hav_ne0 : av_u64 ≠ 0#u64 := by
      intro h0; have : av_u64.val = 0 := by rw [h0]; decide
      omega
    have hnotlt : ¬ (core.num.U64.saturating_add player_lamports pay_u64 < min_player_post_balance) := by
      intro hlt
      have h1 : (core.num.U64.saturating_add player_lamports pay_u64).val < min_player_post_balance.val := by
        simpa using hlt
      rw [u64_saturating_add_val, hpay_val] at h1
      omega
    obtain ⟨nf, hnf_eq, hnf_val⟩ := u64_checked_sub_some
      (a := pool.free_lamports) (b := pay_u64) (by omega)
    obtain ⟨no, hno_eq, hno_val⟩ := u64_checked_sub_some
      (a := match_shortfall.owed_shortfall_lamports) (b := pay_u64) (by omega)
    let plan : ClaimShortfallPlan := {
      pool := { pool with free_lamports := nf }
      pool_shortfall := {
        pool_shortfall with
        total_shortfall_lamports :=
          core.num.U64.saturating_sub pool_shortfall.total_shortfall_lamports pay_u64
      }
      match_shortfall := { match_shortfall with owed_shortfall_lamports := no }
      paid_lamports := pay_u64
    }
    refine ⟨plan, ?_, hpay_val,
      by dsimp only [plan]; omega, by dsimp only [plan]; omega, by dsimp only [plan]; omega,
      by dsimp only [plan]; omega, rfl, rfl, rfl, rfl,
      by dsimp only [plan]; omega, rfl, u64_saturating_sub_val _ _, rfl,
      by dsimp only [plan]; omega, by dsimp only [plan]; omega⟩
    simp only [hne0, ↓reduceIte, lift, bind_ok]
    change (Std.bind (if pool.free_lamports < sp_u64 then ok pool.free_lamports else ok sp_u64) _) = _
    rw [hbind_av, bind_ok]
    simp only [hav_ne0, ↓reduceIte]
    change (Std.bind (if av_u64 < match_shortfall.owed_shortfall_lamports then ok av_u64
      else ok match_shortfall.owed_shortfall_lamports) _) = _
    rw [hbind_pay, bind_ok]
    rw [ite_eq_right hnotlt, hnf_eq]
    simp only [core.option.Option.ok_or, core.result.Result.Insts.CoreOpsTry.branch, bind_ok]
    rw [hno_eq]
    simp only [bind_ok]
    rfl

/-- WP-style postcondition specification of `plan_claim_xshortfall`. -/
theorem plan_claim_xshortfall_spec
    (pool : CoreXPool) (pool_shortfall : CoreXPoolShortfall)
    (match_shortfall : CoreXMatchShortfall)
    (pool_lamports pool_rent_floor player_lamports min_player_post_balance : Std.U64) :
    plan_claim_xshortfall pool pool_shortfall match_shortfall
      pool_lamports pool_rent_floor player_lamports min_player_post_balance
      ⦃ resPost fun plan =>
        let spendable := pool_lamports.val - pool_rent_floor.val
        let avail := min pool.free_lamports.val spendable
        let owed := match_shortfall.owed_shortfall_lamports.val
        0 < owed ∧
        0 < avail ∧
        plan.paid_lamports.val = min avail owed ∧
        0 < plan.paid_lamports.val ∧
        plan.paid_lamports.val ≤ owed ∧
        plan.paid_lamports.val ≤ pool.free_lamports.val ∧
        plan.pool.free_lamports.val + plan.paid_lamports.val = pool.free_lamports.val ∧
        plan.pool.locked_lamports = pool.locked_lamports ∧
        plan.pool.max_tranche_lamports = pool.max_tranche_lamports ∧
        plan.pool.max_claim_window_secs = pool.max_claim_window_secs ∧
        plan.pool.skew_margin_secs = pool.skew_margin_secs ∧
        plan.match_shortfall.owed_shortfall_lamports.val + plan.paid_lamports.val = owed ∧
        plan.match_shortfall.pending_shortfall_lamports =
          match_shortfall.pending_shortfall_lamports ∧
        plan.pool_shortfall.total_shortfall_lamports.val =
          pool_shortfall.total_shortfall_lamports.val - plan.paid_lamports.val ∧
        plan.pool_shortfall.total_pending_shortfall_lamports =
          pool_shortfall.total_pending_shortfall_lamports ∧
        pool_rent_floor.val ≤ pool_lamports.val - plan.paid_lamports.val ∧
        min_player_post_balance.val ≤
          min (player_lamports.val + plan.paid_lamports.val) (2 ^ 64 - 1) ⦄ := by
  have ⟨h0, ha0, hdust, hok⟩ := plan_claim_xshortfall_exact pool pool_shortfall match_shortfall
    pool_lamports pool_rent_floor player_lamports min_player_post_balance
  by_cases how0 : match_shortfall.owed_shortfall_lamports.val = 0
  · rw [h0 how0]; simp
  · by_cases hav0 : min pool.free_lamports.val (pool_lamports.val - pool_rent_floor.val) = 0
    · rw [ha0 (by omega) hav0]; simp
    · by_cases hdu : min (player_lamports.val +
          min (min pool.free_lamports.val (pool_lamports.val - pool_rent_floor.val))
              match_shortfall.owed_shortfall_lamports.val) (2 ^ 64 - 1) <
          min_player_post_balance.val
      · rw [hdust (by omega) (by omega) hdu]; simp
      · obtain ⟨plan, heq, h1, h2, h3, h4, h5, h6, h7, h8, h9, h10, h11, h12, h13, h14, h15⟩ :=
          hok (by omega) (by omega) (by omega)
        rw [heq]; open_res
        exact ⟨by omega, by omega, h1, h2, h3, h4, h5, h6, h7, h8, h9, h10, h11, h12, h13, h14, h15⟩

/-- `plan_claim_xshortfall` NEVER returns `ArithmeticOverflow` on any inputs. -/
theorem plan_claim_xshortfall_never_overflows
    (pool : CoreXPool) (pool_shortfall : CoreXPoolShortfall)
    (match_shortfall : CoreXMatchShortfall)
    (pool_lamports pool_rent_floor player_lamports min_player_post_balance : Std.U64) :
    plan_claim_xshortfall pool pool_shortfall match_shortfall
      pool_lamports pool_rent_floor player_lamports min_player_post_balance ≠
    ok (core.result.Result.Err XChainCoreError.ArithmeticOverflow) := by
  have ⟨h0, ha0, hdust, hok⟩ := plan_claim_xshortfall_exact pool pool_shortfall match_shortfall
    pool_lamports pool_rent_floor player_lamports min_player_post_balance
  intro hcontra
  by_cases how0 : match_shortfall.owed_shortfall_lamports.val = 0
  · rw [h0 how0] at hcontra; cases ok_inj hcontra
  · by_cases hav0 : min pool.free_lamports.val (pool_lamports.val - pool_rent_floor.val) = 0
    · rw [ha0 (by omega) hav0] at hcontra; cases ok_inj hcontra
    · by_cases hdu : min (player_lamports.val +
          min (min pool.free_lamports.val (pool_lamports.val - pool_rent_floor.val))
              match_shortfall.owed_shortfall_lamports.val) (2 ^ 64 - 1) <
          min_player_post_balance.val
      · rw [hdust (by omega) (by omega) hdu] at hcontra; cases ok_inj hcontra
      · obtain ⟨_, heq, _⟩ := hok (by omega) (by omega) (by omega)
        rw [heq] at hcontra; cases ok_inj hcontra

/-- Exact rejection when `owed = 0` or `pool.free = 0`. -/
theorem plan_claim_xshortfall_rejects_zero_owed_or_empty_pool
    (pool : CoreXPool) (pool_shortfall : CoreXPoolShortfall)
    (match_shortfall : CoreXMatchShortfall)
    (pool_lamports pool_rent_floor player_lamports min_player_post_balance : Std.U64) :
    (match_shortfall.owed_shortfall_lamports = 0#u64 →
      plan_claim_xshortfall pool pool_shortfall match_shortfall
        pool_lamports pool_rent_floor player_lamports min_player_post_balance =
        ok (core.result.Result.Err XChainCoreError.NothingToClaim)) ∧
    (0 < match_shortfall.owed_shortfall_lamports.val →
      pool.free_lamports = 0#u64 →
      plan_claim_xshortfall pool pool_shortfall match_shortfall
        pool_lamports pool_rent_floor player_lamports min_player_post_balance =
        ok (core.result.Result.Err XChainCoreError.PoolInsufficient)) := by
  have ⟨h0, ha0, _, _⟩ := plan_claim_xshortfall_exact pool pool_shortfall match_shortfall
    pool_lamports pool_rent_floor player_lamports min_player_post_balance
  refine ⟨fun h => h0 (by rw [h]; decide), fun hpos hf0 => ?_⟩
  have hf0v : pool.free_lamports.val = 0 := by rw [hf0]; decide
  exact ha0 hpos (by omega)

/-- Single-step full-payoff theorem for `plan_claim_xshortfall`:
    whenever `0 < owed ≤ min(pool.free, pool_lamports - pool_rent_floor)` and the player
    post-balance satisfies `min_player_post_balance`, a single permissionless claim
    pays 100% of `owed`, sets `match_shortfall.owed_shortfall_lamports = 0#u64`, and
    decrements both `pool.free_lamports` and `pool_shortfall.total_shortfall_lamports` by `owed`. -/
theorem plan_claim_xshortfall_full_payoff
    (pool : CoreXPool) (pool_shortfall : CoreXPoolShortfall)
    (match_shortfall : CoreXMatchShortfall)
    (pool_lamports pool_rent_floor player_lamports min_player_post_balance : Std.U64)
    (hpos : 0 < match_shortfall.owed_shortfall_lamports.val)
    (hfree : match_shortfall.owed_shortfall_lamports.val ≤ pool.free_lamports.val)
    (hspend : match_shortfall.owed_shortfall_lamports.val ≤ pool_lamports.val - pool_rent_floor.val)
    (hrent : min_player_post_balance.val ≤
      min (player_lamports.val + match_shortfall.owed_shortfall_lamports.val) (2 ^ 64 - 1)) :
    ∃ plan,
      plan_claim_xshortfall pool pool_shortfall match_shortfall
        pool_lamports pool_rent_floor player_lamports min_player_post_balance =
        ok (core.result.Result.Ok plan) ∧
      plan.paid_lamports = match_shortfall.owed_shortfall_lamports ∧
      plan.match_shortfall.owed_shortfall_lamports = 0#u64 ∧
      plan.pool.free_lamports.val + match_shortfall.owed_shortfall_lamports.val =
        pool.free_lamports.val ∧
      plan.pool_shortfall.total_shortfall_lamports.val =
        pool_shortfall.total_shortfall_lamports.val -
          match_shortfall.owed_shortfall_lamports.val ∧
      plan.pool_shortfall.total_pending_shortfall_lamports =
        pool_shortfall.total_pending_shortfall_lamports := by
  have ⟨_, _, _, hok⟩ := plan_claim_xshortfall_exact pool pool_shortfall match_shortfall
    pool_lamports pool_rent_floor player_lamports min_player_post_balance
  have hpay_eq :
      min (min pool.free_lamports.val (pool_lamports.val - pool_rent_floor.val))
          match_shortfall.owed_shortfall_lamports.val =
      match_shortfall.owed_shortfall_lamports.val := by omega
  obtain ⟨plan, heq, hpaid, _, _, _, hfree', _, _, _, _, howed', _, htot', hpend', _, _⟩ :=
    hok hpos (by omega) (by rw [hpay_eq]; exact hrent)
  have hpaid_eq : plan.paid_lamports = match_shortfall.owed_shortfall_lamports :=
    UScalar.eq_of_val_eq (by omega)
  have howed0 : plan.match_shortfall.owed_shortfall_lamports = 0#u64 :=
    UScalar.eq_of_val_eq (by simp; omega)
  exact ⟨plan, heq, hpaid_eq, howed0, by omega, by rw [htot', hpaid_eq], hpend'⟩

/-- Two-stage partial-then-complete shortfall redemption theorem:
    a partial claim followed by a top-up deposit and a completion claim pays the EXACT
    total `paid_1 + paid_2 = owed_initial` with zero over-redemption and leaves
    `owed_shortfall_lamports = 0#u64`. -/
theorem plan_claim_xshortfall_partial_then_complete
    (pool : CoreXPool) (pool_shortfall : CoreXPoolShortfall)
    (match_shortfall : CoreXMatchShortfall)
    (pl1 pr1 pl2 pr2 player_l1 min_pb1 player_l2 min_pb2 topup : Std.U64)
    {c1 c2 : ClaimShortfallPlan} {pool_mid : CoreXPool}
    (how_le_tot : match_shortfall.owed_shortfall_lamports.val ≤
      pool_shortfall.total_shortfall_lamports.val)
    (hc1 : plan_claim_xshortfall pool pool_shortfall match_shortfall pl1 pr1 player_l1 min_pb1 =
      ok (core.result.Result.Ok c1))
    (hdep : plan_pool_deposit c1.pool topup = ok (core.result.Result.Ok pool_mid))
    (hc2 : plan_claim_xshortfall pool_mid c1.pool_shortfall c1.match_shortfall
      pl2 pr2 player_l2 min_pb2 = ok (core.result.Result.Ok c2))
    (hrem_le_free : c1.match_shortfall.owed_shortfall_lamports.val ≤ pool_mid.free_lamports.val)
    (hrem_le_spend : c1.match_shortfall.owed_shortfall_lamports.val ≤ pl2.val - pr2.val) :
    c1.paid_lamports.val + c2.paid_lamports.val = match_shortfall.owed_shortfall_lamports.val ∧
    c2.match_shortfall.owed_shortfall_lamports = 0#u64 ∧
    c2.pool_shortfall.total_shortfall_lamports.val + match_shortfall.owed_shortfall_lamports.val =
      pool_shortfall.total_shortfall_lamports.val := by
  obtain ⟨_, _, _, _, hle1, _, _, _, _, _, _, how1, _, htot1, _, _, _⟩ :=
    ok_val_of_res_spec (plan_claim_xshortfall_spec pool pool_shortfall match_shortfall
      pl1 pr1 player_l1 min_pb1) hc1
  obtain ⟨_, _, hpay2, _, _, _, _, _, _, _, _, how2, _, htot2, _, _, _⟩ :=
    ok_val_of_res_spec (plan_claim_xshortfall_spec pool_mid c1.pool_shortfall c1.match_shortfall
      pl2 pr2 player_l2 min_pb2) hc2
  have _ := hdep
  have hpaid2_eq : c2.paid_lamports.val = c1.match_shortfall.owed_shortfall_lamports.val := by
    omega
  have how2_0 : c2.match_shortfall.owed_shortfall_lamports = 0#u64 :=
    UScalar.eq_of_val_eq (by simp; omega)
  exact ⟨by omega, how2_0, by omega⟩

/-- **Clamped Match Player Entitlement Conservation (`WinAll`):**
    When an operator mirror-lock clamps `signed_tranche` down to `locked_tranche ≤ signed_tranche`,
    accrues `delta = signed_tranche - locked_tranche` as pending shortfall, and settles with a
    `WinAll` outcome, the player's immediate settlement payout PLUS their finalized shortfall claim
    equals the EXACT full unclamped win entitlement `stake + signed_tranche`! -/
theorem clamped_match_win_all_entitlement_conservation
    (m : CoreXMatch) (pool : CoreXPool) (pool_shortfall : CoreXPoolShortfall)
    (signed_tranche : Std.U64) (outcome : XOutcomeCore)
    (treasury_split_bps : Std.U16) (tournament_finalized : Bool)
    (pool_lamports pool_rent_floor xmatch_lamports xmatch_rent_floor : Std.U64)
    {psf1 psf2 : CoreXPoolShortfall} {msf1 msf2 : CoreXMatchShortfall}
    {delta newly_owed : Std.U64} {splan : SettleXMatchPlan}
    (hwin : isWinAllBool outcome (bitIsP1 m.flags) = true)
    (hacc : plan_accrue_pending_shortfall pool_shortfall signed_tranche m.tranche_lamports =
      ok (core.result.Result.Ok (psf1, msf1, delta)))
    (hset_m : plan_execute_settlement { m with status := XMatchStatusCore.Settled } pool outcome
      treasury_split_bps tournament_finalized
      pool_lamports pool_rent_floor xmatch_lamports xmatch_rent_floor =
      ok (core.result.Result.Ok splan))
    (hset_sf : plan_settle_shortfall psf1 msf1 outcome (bitIsP1 m.flags) =
      ok (core.result.Result.Ok (psf2, msf2, newly_owed))) :
    splan.split.to_player.val + msf2.owed_shortfall_lamports.val =
      m.stake_lamports.val + signed_tranche.val ∧
    newly_owed = delta ∧
    msf2.owed_shortfall_lamports = delta ∧
    msf2.pending_shortfall_lamports = 0#u64 := by
  obtain ⟨hle, hdelta, _, _, hmp1, hmo1⟩ :=
    ok_val_of_res_spec (plan_accrue_pending_shortfall_spec pool_shortfall signed_tranche m.tranche_lamports) hacc
  have hsp_eq := ok_val_of_res_spec
    (plan_execute_settlement_split_spec { m with status := XMatchStatusCore.Settled } pool outcome
      treasury_split_bps tournament_finalized
      pool_lamports pool_rent_floor xmatch_lamports xmatch_rent_floor) hset_m
  have hpay := ok_val_of_res_spec
    (compute_xleg_payoff_spec outcome (bitIsP1 m.flags) m.stake_lamports m.tranche_lamports treasury_split_bps)
    hsp_eq
  have hto_player := (hpay.2.2.2.2.2.1 hwin).1
  obtain ⟨hmp2, _, _, _, hmo2, hno_win, _⟩ :=
    ok_val_of_res_spec (plan_settle_shortfall_spec psf1 msf1 outcome (bitIsP1 m.flags)) hset_sf
  have hno_eq : newly_owed = delta := by rw [hno_win hwin, hmp1]
  have hmo0 : msf1.owed_shortfall_lamports.val = 0 := by rw [hmo1]; decide
  have hmo2_eq : msf2.owed_shortfall_lamports = delta :=
    UScalar.eq_of_val_eq (by rw [hmo2, hmo0, hno_eq, Nat.zero_add])
  exact ⟨by rw [hmo2_eq]; omega, hno_eq, hmo2_eq, hmp2⟩

/-! ============================================================================
    SECTION 3: TIER 2 — MULTI-MATCH CLAMPED MIRROR-LOCK & SHORTFALL PROTOCOL
    TRANSITION SYSTEM, GLOBAL DEBT CONSERVATION, RING-FENCING, NON-STARVATION,
    AND CREDITOR REDEMPTION LIVENESS
    ============================================================================ -/

/-- Match entry combining match ID, `CoreXMatch`, and its companion `CoreXMatchShortfall` PDA. -/
abbrev SFMatchEntry := ℕ × CoreXMatch × CoreXMatchShortfall

def sumSFActiveTranches : List SFMatchEntry → ℕ
  | [] => 0
  | (_, m, _) :: rest => matchActiveTranche m + sumSFActiveTranches rest

def sumSFActiveStakes : List SFMatchEntry → ℕ
  | [] => 0
  | (_, m, _) :: rest => matchActiveStake m + sumSFActiveStakes rest

def sumPendingShortfall : List SFMatchEntry → ℕ
  | [] => 0
  | (_, _, msf) :: rest => msf.pending_shortfall_lamports.val + sumPendingShortfall rest

def sumOwedShortfall : List SFMatchEntry → ℕ
  | [] => 0
  | (_, _, msf) :: rest => msf.owed_shortfall_lamports.val + sumOwedShortfall rest

def countOwedPos : List SFMatchEntry → ℕ
  | [] => 0
  | (_, _, msf) :: rest =>
    (if 0 < msf.owed_shortfall_lamports.val then 1 else 0) + countOwedPos rest

theorem sumSFActiveTranches_append (l1 l2 : List SFMatchEntry) :
    sumSFActiveTranches (l1 ++ l2) = sumSFActiveTranches l1 + sumSFActiveTranches l2 := by
  induction l1 with
  | nil => simp [sumSFActiveTranches]
  | cons p rest ih =>
    rcases p with ⟨_, m, _⟩
    simp [sumSFActiveTranches, ih, Nat.add_assoc]

theorem sumSFActiveStakes_append (l1 l2 : List SFMatchEntry) :
    sumSFActiveStakes (l1 ++ l2) = sumSFActiveStakes l1 + sumSFActiveStakes l2 := by
  induction l1 with
  | nil => simp [sumSFActiveStakes]
  | cons p rest ih =>
    rcases p with ⟨_, m, _⟩
    simp [sumSFActiveStakes, ih, Nat.add_assoc]

theorem sumPendingShortfall_append (l1 l2 : List SFMatchEntry) :
    sumPendingShortfall (l1 ++ l2) = sumPendingShortfall l1 + sumPendingShortfall l2 := by
  induction l1 with
  | nil => simp [sumPendingShortfall]
  | cons p rest ih =>
    rcases p with ⟨_, _, msf⟩
    simp [sumPendingShortfall, ih, Nat.add_assoc]

theorem sumOwedShortfall_append (l1 l2 : List SFMatchEntry) :
    sumOwedShortfall (l1 ++ l2) = sumOwedShortfall l1 + sumOwedShortfall l2 := by
  induction l1 with
  | nil => simp [sumOwedShortfall]
  | cons p rest ih =>
    rcases p with ⟨_, _, msf⟩
    simp [sumOwedShortfall, ih, Nat.add_assoc]

theorem countOwedPos_append (l1 l2 : List SFMatchEntry) :
    countOwedPos (l1 ++ l2) = countOwedPos l1 + countOwedPos l2 := by
  induction l1 with
  | nil => simp [countOwedPos]
  | cons p rest ih =>
    rcases p with ⟨_, _, msf⟩
    simp [countOwedPos, ih, Nat.add_assoc]

theorem sf_activeTranche_le_sum {id : ℕ} {m : CoreXMatch} {msf : CoreXMatchShortfall}
    {ms : List SFMatchEntry} (hmem : (id, m, msf) ∈ ms) :
    matchActiveTranche m ≤ sumSFActiveTranches ms := by
  induction ms with
  | nil => cases hmem
  | cons p rest ih =>
    rcases p with ⟨id0, m0, msf0⟩
    simp only [List.mem_cons] at hmem
    rcases hmem with heq | hmem'
    · injection heq with _ h2; injection h2 with hm _; subst hm
      simp [sumSFActiveTranches]
    · have := ih hmem'; simp [sumSFActiveTranches]; omega

theorem sf_pending_le_sum {id : ℕ} {m : CoreXMatch} {msf : CoreXMatchShortfall}
    {ms : List SFMatchEntry} (hmem : (id, m, msf) ∈ ms) :
    msf.pending_shortfall_lamports.val ≤ sumPendingShortfall ms := by
  induction ms with
  | nil => cases hmem
  | cons p rest ih =>
    rcases p with ⟨id0, m0, msf0⟩
    simp only [List.mem_cons] at hmem
    rcases hmem with heq | hmem'
    · injection heq with _ h2; injection h2 with _ hmsf; subst hmsf
      simp [sumPendingShortfall]
    · have := ih hmem'; simp [sumPendingShortfall]; omega

theorem sf_owed_le_sum {id : ℕ} {m : CoreXMatch} {msf : CoreXMatchShortfall}
    {ms : List SFMatchEntry} (hmem : (id, m, msf) ∈ ms) :
    msf.owed_shortfall_lamports.val ≤ sumOwedShortfall ms := by
  induction ms with
  | nil => cases hmem
  | cons p rest ih =>
    rcases p with ⟨id0, m0, msf0⟩
    simp only [List.mem_cons] at hmem
    rcases hmem with heq | hmem'
    · injection heq with _ h2; injection h2 with _ hmsf; subst hmsf
      simp [sumOwedShortfall]
    · have := ih hmem'; simp [sumOwedShortfall]; omega

private theorem countOwedPos_eq_zero_iff (ms : List SFMatchEntry) :
    countOwedPos ms = 0 ↔
      ∀ id m msf, (id, m, msf) ∈ ms → msf.owed_shortfall_lamports.val = 0 := by
  induction ms with
  | nil =>
    simp [countOwedPos]
  | cons p rest ih =>
    rcases p with ⟨id0, m0, msf0⟩
    simp only [countOwedPos, List.mem_cons]
    constructor
    · intro h id m msf hmem
      have h0 : (if 0 < msf0.owed_shortfall_lamports.val then 1 else 0) = 0 := by omega
      have hrest : countOwedPos rest = 0 := by omega
      have hmsf0 : msf0.owed_shortfall_lamports.val = 0 := by
        by_cases hpos : 0 < msf0.owed_shortfall_lamports.val
        · simp [hpos] at h0
        · omega
      rcases hmem with heq | hmem'
      · injection heq with _ h2; injection h2 with _ hmsf; subst hmsf; exact hmsf0
      · exact ih.mp hrest id m msf hmem'
    · intro hall
      have h0 := hall id0 m0 msf0 (Or.inl rfl)
      have hrest : countOwedPos rest = 0 := ih.mpr (fun id m msf hm => hall id m msf (Or.inr hm))
      simp [h0, hrest]

private theorem exists_split_of_countOwedPos_pos {ms : List SFMatchEntry}
    (hpos : 0 < countOwedPos ms) :
    ∃ pre post id m msf,
      ms = pre ++ (id, m, msf) :: post ∧ 0 < msf.owed_shortfall_lamports.val := by
  induction ms with
  | nil => simp [countOwedPos] at hpos
  | cons p rest ih =>
    rcases p with ⟨id0, m0, msf0⟩
    by_cases h0 : 0 < msf0.owed_shortfall_lamports.val
    · exact ⟨[], rest, id0, m0, msf0, rfl, h0⟩
    · simp only [countOwedPos, h0, ↓reduceIte, Nat.zero_add] at hpos
      obtain ⟨pre, post, id, m, msf, hsplit, hgt⟩ := ih hpos
      exact ⟨(id0, m0, msf0) :: pre, post, id, m, msf, by simp [hsplit], hgt⟩

private theorem sumOwedShortfall_eq_zero_of_all_zero {ms : List SFMatchEntry}
    (hall : ∀ id m msf, (id, m, msf) ∈ ms → msf.owed_shortfall_lamports.val = 0) :
    sumOwedShortfall ms = 0 := by
  induction ms with
  | nil => rfl
  | cons p rest ih =>
    rcases p with ⟨id0, m0, msf0⟩
    have h0 := hall id0 m0 msf0 (List.mem_cons_self ..)
    have hrest := ih (fun id m msf hm => hall id m msf (List.mem_cons_of_mem _ hm))
    simp [sumOwedShortfall, h0, hrest]

private theorem sf_map_replace {pre post : List SFMatchEntry} {id : ℕ}
    {m m' : CoreXMatch} {msf msf' : CoreXMatchShortfall} :
    ((pre ++ (id, m', msf') :: post).map Prod.fst) =
      ((pre ++ (id, m, msf) :: post).map Prod.fst) := by
  simp [List.map_append]

private theorem sf_mem_replace_iff {pre post : List SFMatchEntry} {id id0 : ℕ}
    {m m' m0 : CoreXMatch} {msf msf' msf0 : CoreXMatchShortfall}
    (hnodup : ((pre ++ (id, m, msf) :: post).map Prod.fst).Nodup)
    (hmem : (id0, m0, msf0) ∈ pre ++ (id, m', msf') :: post) :
    (id0 = id ∧ m0 = m' ∧ msf0 = msf') ∨
      (id0 ≠ id ∧ (id0, m0, msf0) ∈ pre ++ (id, m, msf) :: post) := by
  simp only [List.mem_append, List.mem_cons] at hmem
  rcases hmem with hpre | heq | hpost
  · right
    have hne : id0 ≠ id := by
      intro hid; subst hid
      have hin : id0 ∈ pre.map Prod.fst := List.mem_map.mpr ⟨(id0, m0, msf0), hpre, rfl⟩
      rw [List.map_append, List.map_cons, List.nodup_append] at hnodup
      exact hnodup.2.2 id0 hin id0 (List.mem_cons_self ..) rfl
    exact ⟨hne, List.mem_append.mpr (Or.inl hpre)⟩
  · injection heq with hid h2
    injection h2 with hm0 hmsf0
    exact Or.inl ⟨hid, hm0, hmsf0⟩
  · right
    have hne : id0 ≠ id := by
      intro hid; subst hid
      have hin : id0 ∈ post.map Prod.fst := List.mem_map.mpr ⟨(id0, m0, msf0), hpost, rfl⟩
      rw [List.map_append, List.map_cons, List.nodup_append] at hnodup
      exact (List.nodup_cons.mp hnodup.2.1).1 hin
    exact ⟨hne, List.mem_append.mpr (Or.inr (List.mem_cons_of_mem _ hpost))⟩

/-- Complete multi-match protocol state combining `CoreXPool`, `CoreXPoolShortfall`,
    an unbounded list of concurrent `(id, CoreXMatch, CoreXMatchShortfall)` records,
    `Option DailyTrancheWindow`, and exact ghost accounting ledgers. -/
structure ShortfallProtocolState where
  pool : CoreXPool
  pool_shortfall : CoreXPoolShortfall
  xmatches : List SFMatchEntry
  daily_window : Option DailyTrancheWindow
  total_deposited : ℕ
  total_withdrawn : ℕ
  total_stakes_in : ℕ
  total_player_out : ℕ
  total_treasury_out : ℕ
  total_prize_out : ℕ
  total_shortfall_accrued : ℕ
  total_shortfall_cancelled : ℕ
  total_shortfall_finalized : ℕ
  total_shortfall_paid : ℕ
  settled_ids : List ℕ

/-- Initial protocol state created via `plan_initialize_xpool` with zeroed `CoreXPoolShortfall`. -/
inductive ShortfallProtocolInit : ShortfallProtocolState → Prop where
  | mk (max_tranche : Std.U64) (max_cw skew : Std.U32) (pool : CoreXPool)
      (dw : Option DailyTrancheWindow)
      (hinit : plan_initialize_xpool max_tranche max_cw skew = ok (core.result.Result.Ok pool)) :
      ShortfallProtocolInit {
        pool := pool
        pool_shortfall := {
          total_shortfall_lamports := 0#u64
          total_pending_shortfall_lamports := 0#u64
        }
        xmatches := []
        daily_window := dw
        total_deposited := 0
        total_withdrawn := 0
        total_stakes_in := 0
        total_player_out := 0
        total_treasury_out := 0
        total_prize_out := 0
        total_shortfall_accrued := 0
        total_shortfall_cancelled := 0
        total_shortfall_finalized := 0
        total_shortfall_paid := 0
        settled_ids := []
      }

/-- Full multi-match shortfall-aware protocol transition system exercising:
    - `plan_pool_deposit`
    - shortfall-gated `check_pool_withdraw_shortfall_clear` + `plan_pool_withdraw`
    - `plan_daily_tranche_rollover`
    - `plan_create_xmatch`
    - shortfall-ring-fenced `available_pool_free_for_lock` + `plan_lock_tranche`
      (including clamped operator mirror-locks!) + `plan_accrue_pending_shortfall`
    - `plan_open_xclaim`, `plan_supersede_xclaim`, `plan_counter_equivocation`, `plan_local_equivocation`
    - `plan_settle_xmatch` + `plan_settle_shortfall`
    - `plan_settle_xclaim` + `plan_settle_shortfall`
    - `plan_refund_xmatch` + `plan_clear_pending_shortfall`
    - permissionless partial/full `plan_claim_xshortfall` redemptions! -/
inductive ShortfallProtocolStep : ShortfallProtocolState → ShortfallProtocolState → Prop where
  | deposit (s : ShortfallProtocolState) (amount : Std.U64) (p' : CoreXPool)
      (h : plan_pool_deposit s.pool amount = ok (core.result.Result.Ok p')) :
      ShortfallProtocolStep s { s with
        pool := p'
        total_deposited := s.total_deposited + amount.val }
  | withdraw (s : ShortfallProtocolState) (amount pl pr : Std.U64) (p' : CoreXPool)
      (hclear : check_pool_withdraw_shortfall_clear s.pool_shortfall = ok (core.result.Result.Ok ()))
      (h : plan_pool_withdraw s.pool amount pl pr = ok (core.result.Result.Ok p')) :
      ShortfallProtocolStep s { s with
        pool := p'
        total_withdrawn := s.total_withdrawn + amount.val }
  | daily_rollover (s : ShortfallProtocolState) (w w' : DailyTrancheWindow)
      (tr : Std.U64) (now : Std.I64)
      (hw : s.daily_window = some w)
      (h : plan_daily_tranche_rollover w tr now = ok (core.result.Result.Ok w')) :
      ShortfallProtocolStep s { s with daily_window := some w' }
  | create_xmatch (s : ShortfallProtocolState) (id : ℕ) (p1 : Bool) (stake : Std.U64)
      (fd md now : Std.I64) (m' : CoreXMatch)
      (hfresh : id ∉ s.xmatches.map Prod.fst)
      (h : plan_create_xmatch p1 stake fd md now = ok (core.result.Result.Ok m')) :
      ShortfallProtocolStep s { s with
        xmatches := (id, m',
          { pending_shortfall_lamports := 0#u64, owed_shortfall_lamports := 0#u64 }) :: s.xmatches
        total_stakes_in := s.total_stakes_in + stake.val }
  | lock_tranche (s : ShortfallProtocolState) (pre post : List SFMatchEntry)
      (id : ℕ) (m : CoreXMatch) (msf : CoreXMatchShortfall)
      (signed_tranche : Std.U64) (cw : Std.U32)
      (qts : Std.U64) (qage : Std.U32) (now : Std.I64) (is_op : Bool)
      (avail_free next_free delta : Std.U64)
      (plan : LockTranchePlan)
      (next_psf : CoreXPoolShortfall) (next_msf : CoreXMatchShortfall)
      (hsplit : s.xmatches = pre ++ (id, m, msf) :: post)
      (havail : available_pool_free_for_lock s.pool s.pool_shortfall is_op =
            ok (core.result.Result.Ok avail_free))
      (hlock : plan_lock_tranche m { s.pool with free_lamports := avail_free } s.daily_window
            signed_tranche cw qts qage now is_op = ok (core.result.Result.Ok plan))
      (hfree_sub : U64.checked_sub s.pool.free_lamports plan.xmatch.tranche_lamports =
            some next_free)
      (hacc : plan_accrue_pending_shortfall s.pool_shortfall signed_tranche
            plan.xmatch.tranche_lamports = ok (core.result.Result.Ok (next_psf, next_msf, delta))) :
      ShortfallProtocolStep s { s with
        pool := { plan.pool with free_lamports := next_free }
        pool_shortfall := next_psf
        xmatches := pre ++ (id, plan.xmatch, next_msf) :: post
        daily_window := plan.daily_window
        total_shortfall_accrued := s.total_shortfall_accrued + delta.val }
  | open_xclaim (s : ShortfallProtocolState) (pre post : List SFMatchEntry)
      (id : ℕ) (m m' : CoreXMatch) (msf : CoreXMatchShortfall)
      (cp : CoreCheckpoint) (now : Std.I64)
      (hsplit : s.xmatches = pre ++ (id, m, msf) :: post)
      (h : plan_open_xclaim m s.pool cp now = ok (core.result.Result.Ok m')) :
      ShortfallProtocolStep s { s with xmatches := pre ++ (id, m', msf) :: post }
  | supersede_xclaim (s : ShortfallProtocolState) (pre post : List SFMatchEntry)
      (id : ℕ) (m m' : CoreXMatch) (msf : CoreXMatchShortfall)
      (cp : CoreCheckpoint) (now : Std.I64)
      (hsplit : s.xmatches = pre ++ (id, m, msf) :: post)
      (h : plan_supersede_xclaim m cp now = ok (core.result.Result.Ok m')) :
      ShortfallProtocolStep s { s with xmatches := pre ++ (id, m', msf) :: post }
  | counter_equivocation (s : ShortfallProtocolState) (pre post : List SFMatchEntry)
      (id : ℕ) (m m' : CoreXMatch) (msf : CoreXMatchShortfall)
      (sa sb : Std.U8) (dd : Bool) (now : Std.I64)
      (hsplit : s.xmatches = pre ++ (id, m, msf) :: post)
      (h : plan_counter_equivocation m sa sb dd now = ok (core.result.Result.Ok m')) :
      ShortfallProtocolStep s { s with xmatches := pre ++ (id, m', msf) :: post }
  | local_equivocation (s : ShortfallProtocolState) (pre post : List SFMatchEntry)
      (id : ℕ) (m m' : CoreXMatch) (msf : CoreXMatchShortfall)
      (sa sb : Std.U8) (dd : Bool)
      (hsplit : s.xmatches = pre ++ (id, m, msf) :: post)
      (h : plan_local_equivocation m sa sb dd = ok (core.result.Result.Ok m')) :
      ShortfallProtocolStep s { s with xmatches := pre ++ (id, m', msf) :: post }
  | settle_xmatch (s : ShortfallProtocolState) (pre post : List SFMatchEntry)
      (id : ℕ) (m : CoreXMatch) (msf : CoreXMatchShortfall)
      (okind sc : Std.U8) (now : Std.I64)
      (tbps : Std.U16) (tfin : Bool) (pl pr xl xr : Std.U64)
      (plan : SettleXMatchPlan)
      (next_psf : CoreXPoolShortfall) (next_msf : CoreXMatchShortfall) (newly_owed : Std.U64)
      (hsplit : s.xmatches = pre ++ (id, m, msf) :: post)
      (hset : plan_settle_xmatch m s.pool okind sc now tbps tfin pl pr xl xr =
            ok (core.result.Result.Ok plan))
      (hsf : plan_settle_shortfall s.pool_shortfall msf plan.outcome (bitIsP1 m.flags) =
            ok (core.result.Result.Ok (next_psf, next_msf, newly_owed))) :
      ShortfallProtocolStep s { s with
        pool := plan.pool
        pool_shortfall := next_psf
        xmatches := pre ++ (id, plan.xmatch, next_msf) :: post
        total_player_out := s.total_player_out + plan.split.to_player.val
        total_treasury_out := s.total_treasury_out + plan.effective_to_treasury.val
        total_prize_out := s.total_prize_out + plan.effective_to_prize.val
        total_shortfall_finalized := s.total_shortfall_finalized + newly_owed.val
        total_shortfall_cancelled :=
          s.total_shortfall_cancelled + (msf.pending_shortfall_lamports.val - newly_owed.val)
        settled_ids := id :: s.settled_ids }
  | settle_xclaim (s : ShortfallProtocolState) (pre post : List SFMatchEntry)
      (id : ℕ) (m : CoreXMatch) (msf : CoreXMatchShortfall)
      (now : Std.I64) (tbps : Std.U16) (tfin : Bool) (pl pr xl xr : Std.U64)
      (plan : SettleXMatchPlan)
      (next_psf : CoreXPoolShortfall) (next_msf : CoreXMatchShortfall) (newly_owed : Std.U64)
      (hsplit : s.xmatches = pre ++ (id, m, msf) :: post)
      (hset : plan_settle_xclaim m s.pool now tbps tfin pl pr xl xr =
            ok (core.result.Result.Ok plan))
      (hsf : plan_settle_shortfall s.pool_shortfall msf plan.outcome (bitIsP1 m.flags) =
            ok (core.result.Result.Ok (next_psf, next_msf, newly_owed))) :
      ShortfallProtocolStep s { s with
        pool := plan.pool
        pool_shortfall := next_psf
        xmatches := pre ++ (id, plan.xmatch, next_msf) :: post
        total_player_out := s.total_player_out + plan.split.to_player.val
        total_treasury_out := s.total_treasury_out + plan.effective_to_treasury.val
        total_prize_out := s.total_prize_out + plan.effective_to_prize.val
        total_shortfall_finalized := s.total_shortfall_finalized + newly_owed.val
        total_shortfall_cancelled :=
          s.total_shortfall_cancelled + (msf.pending_shortfall_lamports.val - newly_owed.val)
        settled_ids := id :: s.settled_ids }
  | refund_xmatch (s : ShortfallProtocolState) (pre post : List SFMatchEntry)
      (id : ℕ) (m : CoreXMatch) (msf : CoreXMatchShortfall)
      (kind : RefundKindCore) (now : Std.I64) (pl pr xl xr : Std.U64)
      (plan : RefundXMatchPlan)
      (next_psf : CoreXPoolShortfall) (next_msf : CoreXMatchShortfall)
      (hsplit : s.xmatches = pre ++ (id, m, msf) :: post)
      (href : plan_refund_xmatch m s.pool kind now pl pr xl xr =
            ok (core.result.Result.Ok plan))
      (hclr : plan_clear_pending_shortfall s.pool_shortfall msf = ok (next_psf, next_msf)) :
      ShortfallProtocolStep s { s with
        pool := plan.pool
        pool_shortfall := next_psf
        xmatches := pre ++ (id, plan.xmatch, next_msf) :: post
        total_player_out := s.total_player_out + plan.to_player.val
        total_shortfall_cancelled :=
          s.total_shortfall_cancelled + msf.pending_shortfall_lamports.val
        settled_ids := id :: s.settled_ids }
  | claim_xshortfall (s : ShortfallProtocolState) (pre post : List SFMatchEntry)
      (id : ℕ) (m : CoreXMatch) (msf : CoreXMatchShortfall)
      (pl pr player_l min_player_pb : Std.U64) (cplan : ClaimShortfallPlan)
      (hsplit : s.xmatches = pre ++ (id, m, msf) :: post)
      (hclaim : plan_claim_xshortfall s.pool s.pool_shortfall msf pl pr player_l min_player_pb =
            ok (core.result.Result.Ok cplan)) :
      ShortfallProtocolStep s { s with
        pool := cplan.pool
        pool_shortfall := cplan.pool_shortfall
        xmatches := pre ++ (id, m, cplan.match_shortfall) :: post
        total_shortfall_paid := s.total_shortfall_paid + cplan.paid_lamports.val }

/-- Reachability closure of `ShortfallProtocolStep`. -/
inductive ShortfallProtocolReachable : ShortfallProtocolState → Prop where
  | init {s} : ShortfallProtocolInit s → ShortfallProtocolReachable s
  | step {s s'} : ShortfallProtocolReachable s → ShortfallProtocolStep s s' →
      ShortfallProtocolReachable s'

/-- Per-match shortfall phase hygiene predicate:
    - `Funded` matches are unclamped with `pending = 0 ∧ owed = 0`;
    - `Locked | Claiming` matches have `owed = 0` and `(0 < pending ↔ bitMirrorClamped flags = true)`;
    - Terminal matches have `pending = 0` and `(0 < owed → bitMirrorClamped flags = true)`. -/
def MatchShortfallHygiene (m : CoreXMatch) (msf : CoreXMatchShortfall) : Prop :=
  m.status ≠ XMatchStatusCore.None ∧
  (m.status = XMatchStatusCore.Funded →
    bitMirrorClamped m.flags = false ∧
    msf.pending_shortfall_lamports.val = 0 ∧
    msf.owed_shortfall_lamports.val = 0) ∧
  (isActiveLockedStatus m.status = true →
    msf.owed_shortfall_lamports.val = 0 ∧
    (0 < msf.pending_shortfall_lamports.val ↔ bitMirrorClamped m.flags = true)) ∧
  (isTerminalStatus m.status = true →
    msf.pending_shortfall_lamports.val = 0 ∧
    (0 < msf.owed_shortfall_lamports.val → bitMirrorClamped m.flags = true))

/-- Inductive global invariant for `ShortfallProtocolState`. -/
structure ShortfallProtocolInv (s : ShortfallProtocolState) : Prop where
  pool_max_tranche_pos : 0 < s.pool.max_tranche_lamports.val
  pool_skew_pos : 0 < s.pool.skew_margin_secs.val
  pool_window_gt_2skew : 2 * s.pool.skew_margin_secs.val < s.pool.max_claim_window_secs.val
  ids_nodup : (s.xmatches.map Prod.fst).Nodup
  settled_nodup : s.settled_ids.Nodup
  settled_subset : ∀ id, id ∈ s.settled_ids → id ∈ s.xmatches.map Prod.fst
  settled_iff_terminal : ∀ id m msf, (id, m, msf) ∈ s.xmatches →
    (id ∈ s.settled_ids ↔ isTerminalStatus m.status = true)
  match_hygiene : ∀ id m msf, (id, m, msf) ∈ s.xmatches → MatchShortfallHygiene m msf
  locked_exact : s.pool.locked_lamports.val = sumSFActiveTranches s.xmatches
  pending_exact :
    s.pool_shortfall.total_pending_shortfall_lamports.val = sumPendingShortfall s.xmatches
  owed_exact :
    s.pool_shortfall.total_shortfall_lamports.val = sumOwedShortfall s.xmatches
  shortfall_accrual_conservation :
    s.total_shortfall_accrued =
      s.pool_shortfall.total_pending_shortfall_lamports.val +
      s.total_shortfall_cancelled + s.total_shortfall_finalized
  shortfall_redemption_conservation :
    s.total_shortfall_finalized =
      s.pool_shortfall.total_shortfall_lamports.val + s.total_shortfall_paid
  lamport_conservation :
    s.pool.free_lamports.val + s.pool.locked_lamports.val +
      sumSFActiveStakes s.xmatches + s.total_withdrawn +
      s.total_player_out + s.total_treasury_out + s.total_prize_out +
      s.total_shortfall_paid =
    s.total_deposited + s.total_stakes_in

theorem shortfallProtocolInit_inv {s : ShortfallProtocolState}
    (hinit : ShortfallProtocolInit s) : ShortfallProtocolInv s := by
  cases hinit with
  | mk max_tranche max_cw skew pool dw hp =>
    obtain ⟨hfree, hlock, _, _, _, hmt, hsk, h2s⟩ :=
      ok_val_of_res_spec (plan_initialize_xpool_spec max_tranche max_cw skew) hp
    refine ⟨hmt, hsk, h2s, List.nodup_nil, List.nodup_nil, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
    · intro _ h; cases h
    · intro _ _ _ h; cases h
    · intro _ _ _ h; cases h
    · simp [hlock, sumSFActiveTranches]
    · simp [sumPendingShortfall]
    · simp [sumOwedShortfall]
    · simp
    · simp
    · simp [hfree, hlock, sumSFActiveStakes]

theorem shortfallProtocolStep_inv {s s' : ShortfallProtocolState}
    (hinv : ShortfallProtocolInv s) (hstep : ShortfallProtocolStep s s') :
    ShortfallProtocolInv s' := by
  cases hstep with
  | deposit amount p' hp =>
    obtain ⟨_, hfree, hlock, hmt, hmcw, hsk⟩ :=
      ok_val_of_res_spec (plan_pool_deposit_spec s.pool amount) hp
    refine ⟨by rw [hmt]; exact hinv.pool_max_tranche_pos,
      by rw [hsk]; exact hinv.pool_skew_pos,
      by rw [hsk, hmcw]; exact hinv.pool_window_gt_2skew,
      hinv.ids_nodup, hinv.settled_nodup, hinv.settled_subset, hinv.settled_iff_terminal,
      hinv.match_hygiene, by rw [hlock]; exact hinv.locked_exact,
      hinv.pending_exact, hinv.owed_exact,
      hinv.shortfall_accrual_conservation, hinv.shortfall_redemption_conservation, ?_⟩
    dsimp only; rw [hfree, hlock]; have := hinv.lamport_conservation; omega
  | withdraw amount pl pr p' _ hp =>
    obtain ⟨hle, _, hfree, hlock, hmt, hmcw, hsk⟩ :=
      ok_val_of_res_spec (plan_pool_withdraw_spec s.pool amount pl pr) hp
    refine ⟨by rw [hmt]; exact hinv.pool_max_tranche_pos,
      by rw [hsk]; exact hinv.pool_skew_pos,
      by rw [hsk, hmcw]; exact hinv.pool_window_gt_2skew,
      hinv.ids_nodup, hinv.settled_nodup, hinv.settled_subset, hinv.settled_iff_terminal,
      hinv.match_hygiene, by rw [hlock]; exact hinv.locked_exact,
      hinv.pending_exact, hinv.owed_exact,
      hinv.shortfall_accrual_conservation, hinv.shortfall_redemption_conservation, ?_⟩
    dsimp only; rw [hfree, hlock]; have := hinv.lamport_conservation; omega
  | daily_rollover _ _ _ _ _ _ =>
    exact ⟨hinv.pool_max_tranche_pos, hinv.pool_skew_pos, hinv.pool_window_gt_2skew,
      hinv.ids_nodup, hinv.settled_nodup, hinv.settled_subset, hinv.settled_iff_terminal,
      hinv.match_hygiene, hinv.locked_exact, hinv.pending_exact, hinv.owed_exact,
      hinv.shortfall_accrual_conservation, hinv.shortfall_redemption_conservation,
      hinv.lamport_conservation⟩
  | create_xmatch id p1 stake fd md now m' hfresh hm' =>
    obtain ⟨_, hstake, _, _, _, _, _, _, _, _, _, _, hcl_f, _, _, hst⟩ :=
      ok_val_of_res_spec (plan_create_xmatch_spec p1 stake fd md now) hm'
    have hnot_set : id ∉ s.settled_ids := fun hin => hfresh (hinv.settled_subset id hin)
    have h0v : (0#u64 : Std.U64).val = 0 := by decide
    refine ⟨hinv.pool_max_tranche_pos, hinv.pool_skew_pos, hinv.pool_window_gt_2skew,
      List.nodup_cons.mpr ⟨hfresh, hinv.ids_nodup⟩,
      hinv.settled_nodup, ?_, ?_, ?_, ?_, ?_, ?_,
      hinv.shortfall_accrual_conservation, hinv.shortfall_redemption_conservation, ?_⟩
    · intro x hx; exact List.mem_cons_of_mem _ (hinv.settled_subset x hx)
    · intro id0 m0 msf0 hmem
      simp only [List.mem_cons] at hmem
      rcases hmem with heq | hmem'
      · injection heq with hid h2; injection h2 with hm0 hmsf0; subst hid; subst hm0; subst hmsf0
        simp [isTerminalStatus, hst, hnot_set]
      · exact hinv.settled_iff_terminal id0 m0 msf0 hmem'
    · intro id0 m0 msf0 hmem
      simp only [List.mem_cons] at hmem
      rcases hmem with heq | hmem'
      · injection heq with hid h2; injection h2 with hm0 hmsf0; subst hid; subst hm0; subst hmsf0
        refine ⟨(by rw [hst]; intro h; cases h), fun _ => ⟨hcl_f, h0v, h0v⟩, ?_, ?_⟩
        · intro hact; simp [isActiveLockedStatus, hst] at hact
        · intro hterm; simp [isTerminalStatus, hst] at hterm
      · exact hinv.match_hygiene id0 m0 msf0 hmem'
    · dsimp only; simp [sumSFActiveTranches, matchActiveTranche, isActiveLockedStatus, hst]
      exact hinv.locked_exact
    · dsimp only; simp [sumPendingShortfall, h0v]; exact hinv.pending_exact
    · dsimp only; simp [sumOwedShortfall, h0v]; exact hinv.owed_exact
    · dsimp only; simp [sumSFActiveStakes, matchActiveStake, hst, hstake]
      have := hinv.lamport_conservation; omega
  | lock_tranche pre post id m msf signed_tranche cw qts qage now is_op
      avail_free next_free delta plan next_psf next_msf hsplit havail hlock hfree_sub hacc =>
    have hrf := available_pool_free_for_lock_ringfence s.pool s.pool_shortfall is_op havail
    have hlp := ok_val_of_res_spec
      (plan_lock_tranche_spec m { s.pool with free_lamports := avail_free } s.daily_window
        signed_tranche cw qts qage now is_op) hlock
    have hcl := ok_val_of_res_spec
      (plan_lock_tranche_clamp_exact m { s.pool with free_lamports := avail_free } s.daily_window
        signed_tranche cw qts qage now is_op) hlock
    obtain ⟨hle_acc, hdelta_val, hpsf_ts, hpsf_tp, hmsf_p, hmsf_o⟩ :=
      ok_val_of_res_spec
        (plan_accrue_pending_shortfall_spec s.pool_shortfall signed_tranche plan.xmatch.tranche_lamports)
        hacc
    rcases hlp with ⟨hst_m, _, _, _, _, _, _, _, hst', _, _, _, hstake', _, _, _, _, _, _, _, _, _,
      htr_le_av, _, _, hpool_lock, _, hmt, hmcw, hsk, _, _, _, _⟩
    dsimp only at htr_le_av hpool_lock hmt hmcw hsk hcl
    have hsub_opt := u64_checked_sub_opt s.pool.free_lamports plan.xmatch.tranche_lamports
    rw [hfree_sub] at hsub_opt
    obtain ⟨htr_le_free, hnf_val⟩ := hsub_opt
    have hnodup_s := hinv.ids_nodup; rw [hsplit] at hnodup_s
    have hmem_m : (id, m, msf) ∈ s.xmatches := by rw [hsplit]; simp
    have hnot_set : id ∉ s.settled_ids := by
      rw [hinv.settled_iff_terminal id m msf hmem_m]; simp [isTerminalStatus, hst_m]
    have hhyg_m := (hinv.match_hygiene id m msf hmem_m).2.1 hst_m
    have hlock_s := hinv.locked_exact; rw [hsplit, sumSFActiveTranches_append] at hlock_s
    simp only [sumSFActiveTranches, matchActiveTranche, isActiveLockedStatus, hst_m,
      Bool.false_eq_true, ↓reduceIte, Nat.zero_add] at hlock_s
    have hpend_s := hinv.pending_exact; rw [hsplit, sumPendingShortfall_append] at hpend_s
    simp only [sumPendingShortfall, hhyg_m.2.1, Nat.zero_add] at hpend_s
    have howed_s := hinv.owed_exact; rw [hsplit, sumOwedShortfall_append] at howed_s
    simp only [sumOwedShortfall, hhyg_m.2.2, Nat.zero_add] at howed_s
    have hcons := hinv.lamport_conservation; rw [hsplit, sumSFActiveStakes_append] at hcons
    simp only [sumSFActiveStakes, matchActiveStake, hst_m] at hcons
    have h0v : (0#u64 : Std.U64).val = 0 := by decide
    have hcl_iff : 0 < next_msf.pending_shortfall_lamports.val ↔
        bitMirrorClamped plan.xmatch.flags = true := by
      rw [hmsf_p]
      constructor
      · intro hpos
        exact (hcl.2.2.2.1 (by omega)).2.2.2.2.2
      · intro hbt
        by_contra hnotpos
        have heq_tr : plan.xmatch.tranche_lamports = signed_tranche :=
          UScalar.eq_of_val_eq (by omega)
        have hfl := hcl.2.2.2.2 heq_tr
        rw [hfl, hhyg_m.1] at hbt; cases hbt
    refine ⟨by rw [hmt]; exact hinv.pool_max_tranche_pos,
      by rw [hsk]; exact hinv.pool_skew_pos,
      by rw [hsk, hmcw]; exact hinv.pool_window_gt_2skew,
      by dsimp only; rw [sf_map_replace]; exact hnodup_s,
      hinv.settled_nodup, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
    · intro x hx; dsimp only; rw [sf_map_replace, ← hsplit]; exact hinv.settled_subset x hx
    · intro id0 m0 msf0 hmem
      rcases sf_mem_replace_iff hnodup_s hmem with ⟨rfl, rfl, rfl⟩ | ⟨_, hmem_old⟩
      · simp [isTerminalStatus, hst', hnot_set]
      · rw [← hsplit] at hmem_old; exact hinv.settled_iff_terminal id0 m0 msf0 hmem_old
    · intro id0 m0 msf0 hmem
      rcases sf_mem_replace_iff hnodup_s hmem with ⟨rfl, rfl, rfl⟩ | ⟨_, hmem_old⟩
      · refine ⟨(by rw [hst']; intro h; cases h), (fun hf => by rw [hst'] at hf; cases hf),
          fun _ => ⟨by rw [hmsf_o, h0v], hcl_iff⟩,
          fun ht => by simp [isTerminalStatus, hst'] at ht⟩
      · rw [← hsplit] at hmem_old; exact hinv.match_hygiene id0 m0 msf0 hmem_old
    · dsimp only; rw [sumSFActiveTranches_append]
      simp only [sumSFActiveTranches, matchActiveTranche, isActiveLockedStatus, hst', ↓reduceIte]
      omega
    · dsimp only; rw [sumPendingShortfall_append]
      simp only [sumPendingShortfall, hmsf_p]; omega
    · dsimp only; rw [sumOwedShortfall_append]
      simp only [sumOwedShortfall, hmsf_o, h0v, Nat.zero_add, hpsf_ts]; exact howed_s
    · dsimp only; have := hinv.shortfall_accrual_conservation; omega
    · dsimp only; rw [hpsf_ts]; exact hinv.shortfall_redemption_conservation
    · dsimp only; rw [sumSFActiveStakes_append]
      simp only [sumSFActiveStakes, matchActiveStake, hst', hstake']; omega
  | open_xclaim pre post id m m' msf cp now hsplit hopen =>
    obtain ⟨hst_m, _, _, _, hst', _, _, _, _, _, hcl', _, _, hstake', htr', _, _, _, _, _, _, _⟩ :=
      ok_val_of_res_spec (plan_open_xclaim_spec m s.pool cp now) hopen
    have hnodup_s := hinv.ids_nodup; rw [hsplit] at hnodup_s
    have hmem_m : (id, m, msf) ∈ s.xmatches := by rw [hsplit]; simp
    have hnot_set : id ∉ s.settled_ids := by
      rw [hinv.settled_iff_terminal id m msf hmem_m]; simp [isTerminalStatus, hst_m]
    have hhyg_m := (hinv.match_hygiene id m msf hmem_m).2.2.1 (by simp [isActiveLockedStatus, hst_m])
    have hlock_s := hinv.locked_exact; rw [hsplit, sumSFActiveTranches_append] at hlock_s
    simp only [sumSFActiveTranches, matchActiveTranche, isActiveLockedStatus, hst_m, ↓reduceIte] at hlock_s
    have hpend_s := hinv.pending_exact; rw [hsplit, sumPendingShortfall_append] at hpend_s
    have howed_s := hinv.owed_exact; rw [hsplit, sumOwedShortfall_append] at howed_s
    have hcons := hinv.lamport_conservation; rw [hsplit, sumSFActiveStakes_append] at hcons
    simp only [sumSFActiveStakes, matchActiveStake, hst_m] at hcons
    refine ⟨hinv.pool_max_tranche_pos, hinv.pool_skew_pos, hinv.pool_window_gt_2skew,
      by dsimp only; rw [sf_map_replace]; exact hnodup_s,
      hinv.settled_nodup, ?_, ?_, ?_, ?_, ?_, ?_,
      hinv.shortfall_accrual_conservation, hinv.shortfall_redemption_conservation, ?_⟩
    · intro x hx; dsimp only; rw [sf_map_replace, ← hsplit]; exact hinv.settled_subset x hx
    · intro id0 m0 msf0 hmem
      rcases sf_mem_replace_iff hnodup_s hmem with ⟨rfl, rfl, rfl⟩ | ⟨_, hmem_old⟩
      · simp [isTerminalStatus, hst', hnot_set]
      · rw [← hsplit] at hmem_old; exact hinv.settled_iff_terminal id0 m0 msf0 hmem_old
    · intro id0 m0 msf0 hmem
      rcases sf_mem_replace_iff hnodup_s hmem with ⟨rfl, rfl, rfl⟩ | ⟨_, hmem_old⟩
      · refine ⟨(by rw [hst']; intro h; cases h), (fun hf => by rw [hst'] at hf; cases hf),
          fun _ => ⟨hhyg_m.1, by rw [hcl']; exact hhyg_m.2⟩,
          fun ht => by simp [isTerminalStatus, hst'] at ht⟩
      · rw [← hsplit] at hmem_old; exact hinv.match_hygiene id0 m0 msf0 hmem_old
    · dsimp only; rw [sumSFActiveTranches_append]
      simp only [sumSFActiveTranches, matchActiveTranche, isActiveLockedStatus, hst', ↓reduceIte, htr']
      exact hlock_s
    · dsimp only; rw [sumPendingShortfall_append]; exact hpend_s
    · dsimp only; rw [sumOwedShortfall_append]; exact howed_s
    · dsimp only; rw [sumSFActiveStakes_append]
      simp only [sumSFActiveStakes, matchActiveStake, hst', hstake']; exact hcons
  | supersede_xclaim pre post id m m' msf cp now hsplit hsup =>
    obtain ⟨hst_m, _, _, _, _, _, hst', _, _, _, _, hcl', hstake', htr', _, _, _, _, _, _, _⟩ :=
      ok_val_of_res_spec (plan_supersede_xclaim_spec m cp now) hsup
    have hnodup_s := hinv.ids_nodup; rw [hsplit] at hnodup_s
    have hmem_m : (id, m, msf) ∈ s.xmatches := by rw [hsplit]; simp
    have hnot_set : id ∉ s.settled_ids := by
      rw [hinv.settled_iff_terminal id m msf hmem_m]; simp [isTerminalStatus, hst_m]
    have hhyg_m := (hinv.match_hygiene id m msf hmem_m).2.2.1 (by simp [isActiveLockedStatus, hst_m])
    have hlock_s := hinv.locked_exact; rw [hsplit, sumSFActiveTranches_append] at hlock_s
    simp only [sumSFActiveTranches, matchActiveTranche, isActiveLockedStatus, hst_m, ↓reduceIte] at hlock_s
    have hpend_s := hinv.pending_exact; rw [hsplit, sumPendingShortfall_append] at hpend_s
    have howed_s := hinv.owed_exact; rw [hsplit, sumOwedShortfall_append] at howed_s
    have hcons := hinv.lamport_conservation; rw [hsplit, sumSFActiveStakes_append] at hcons
    simp only [sumSFActiveStakes, matchActiveStake, hst_m] at hcons
    refine ⟨hinv.pool_max_tranche_pos, hinv.pool_skew_pos, hinv.pool_window_gt_2skew,
      by dsimp only; rw [sf_map_replace]; exact hnodup_s,
      hinv.settled_nodup, ?_, ?_, ?_, ?_, ?_, ?_,
      hinv.shortfall_accrual_conservation, hinv.shortfall_redemption_conservation, ?_⟩
    · intro x hx; dsimp only; rw [sf_map_replace, ← hsplit]; exact hinv.settled_subset x hx
    · intro id0 m0 msf0 hmem
      rcases sf_mem_replace_iff hnodup_s hmem with ⟨rfl, rfl, rfl⟩ | ⟨_, hmem_old⟩
      · simp [isTerminalStatus, hst', hnot_set]
      · rw [← hsplit] at hmem_old; exact hinv.settled_iff_terminal id0 m0 msf0 hmem_old
    · intro id0 m0 msf0 hmem
      rcases sf_mem_replace_iff hnodup_s hmem with ⟨rfl, rfl, rfl⟩ | ⟨_, hmem_old⟩
      · refine ⟨(by rw [hst']; intro h; cases h), (fun hf => by rw [hst'] at hf; cases hf),
          fun _ => ⟨hhyg_m.1, by rw [hcl']; exact hhyg_m.2⟩,
          fun ht => by simp [isTerminalStatus, hst'] at ht⟩
      · rw [← hsplit] at hmem_old; exact hinv.match_hygiene id0 m0 msf0 hmem_old
    · dsimp only; rw [sumSFActiveTranches_append]
      simp only [sumSFActiveTranches, matchActiveTranche, isActiveLockedStatus, hst', ↓reduceIte, htr']
      exact hlock_s
    · dsimp only; rw [sumPendingShortfall_append]; exact hpend_s
    · dsimp only; rw [sumOwedShortfall_append]; exact howed_s
    · dsimp only; rw [sumSFActiveStakes_append]
      simp only [sumSFActiveStakes, matchActiveStake, hst', hstake']; exact hcons
  | counter_equivocation pre post id m m' msf sa sb dd now hsplit hce =>
    obtain ⟨hact, _, _, _, _, _, hst', _, _, _, _, _, _, _, _, _, hcl', _, hstake', htr', _, _, _, _, _⟩ :=
      ok_val_of_res_spec (plan_counter_equivocation_spec m sa sb dd now) hce
    have hnodup_s := hinv.ids_nodup; rw [hsplit] at hnodup_s
    have hmem_m : (id, m, msf) ∈ s.xmatches := by rw [hsplit]; simp
    have hnterm : isTerminalStatus m.status = false := by
      cases h : m.status <;> simp [isActiveLockedStatus, h] at hact <;> rfl
    have hnot_set : id ∉ s.settled_ids := by
      rw [hinv.settled_iff_terminal id m msf hmem_m, hnterm]; decide
    have hhyg_m := (hinv.match_hygiene id m msf hmem_m).2.2.1 hact
    have has_m : matchActiveStake m = m.stake_lamports.val := by
      cases h : m.status <;> simp [isActiveLockedStatus, h] at hact <;> simp [matchActiveStake, h]
    have hlock_s := hinv.locked_exact; rw [hsplit, sumSFActiveTranches_append] at hlock_s
    simp only [sumSFActiveTranches, matchActiveTranche, hact, ↓reduceIte] at hlock_s
    have hpend_s := hinv.pending_exact; rw [hsplit, sumPendingShortfall_append] at hpend_s
    have howed_s := hinv.owed_exact; rw [hsplit, sumOwedShortfall_append] at howed_s
    have hcons := hinv.lamport_conservation; rw [hsplit, sumSFActiveStakes_append] at hcons
    simp only [sumSFActiveStakes, has_m] at hcons
    refine ⟨hinv.pool_max_tranche_pos, hinv.pool_skew_pos, hinv.pool_window_gt_2skew,
      by dsimp only; rw [sf_map_replace]; exact hnodup_s,
      hinv.settled_nodup, ?_, ?_, ?_, ?_, ?_, ?_,
      hinv.shortfall_accrual_conservation, hinv.shortfall_redemption_conservation, ?_⟩
    · intro x hx; dsimp only; rw [sf_map_replace, ← hsplit]; exact hinv.settled_subset x hx
    · intro id0 m0 msf0 hmem
      rcases sf_mem_replace_iff hnodup_s hmem with ⟨rfl, rfl, rfl⟩ | ⟨_, hmem_old⟩
      · simp [isTerminalStatus, hst', hnot_set]
      · rw [← hsplit] at hmem_old; exact hinv.settled_iff_terminal id0 m0 msf0 hmem_old
    · intro id0 m0 msf0 hmem
      rcases sf_mem_replace_iff hnodup_s hmem with ⟨rfl, rfl, rfl⟩ | ⟨_, hmem_old⟩
      · refine ⟨(by rw [hst']; intro h; cases h), (fun hf => by rw [hst'] at hf; cases hf),
          fun _ => ⟨hhyg_m.1, by rw [hcl']; exact hhyg_m.2⟩,
          fun ht => by simp [isTerminalStatus, hst'] at ht⟩
      · rw [← hsplit] at hmem_old; exact hinv.match_hygiene id0 m0 msf0 hmem_old
    · dsimp only; rw [sumSFActiveTranches_append]
      simp only [sumSFActiveTranches, matchActiveTranche, isActiveLockedStatus, hst', ↓reduceIte, htr']
      exact hlock_s
    · dsimp only; rw [sumPendingShortfall_append]; exact hpend_s
    · dsimp only; rw [sumOwedShortfall_append]; exact howed_s
    · dsimp only; rw [sumSFActiveStakes_append]
      simp only [sumSFActiveStakes, matchActiveStake, hst', hstake']; exact hcons
  | local_equivocation pre post id m m' msf sa sb dd hsplit hle =>
    obtain ⟨hact, _, _, _, _, hst', _, _, _, _, _, _, _, hfl', hstake', htr', _, _, _, _, _⟩ :=
      ok_val_of_res_spec (plan_local_equivocation_spec m sa sb dd) hle
    have hnodup_s := hinv.ids_nodup; rw [hsplit] at hnodup_s
    have hmem_m : (id, m, msf) ∈ s.xmatches := by rw [hsplit]; simp
    have hnterm : isTerminalStatus m.status = false := by
      cases h : m.status <;> simp [isActiveLockedStatus, h] at hact <;> rfl
    have hnot_set : id ∉ s.settled_ids := by
      rw [hinv.settled_iff_terminal id m msf hmem_m, hnterm]; decide
    have hhyg_m := (hinv.match_hygiene id m msf hmem_m).2.2.1 hact
    have has_m : matchActiveStake m = m.stake_lamports.val := by
      cases h : m.status <;> simp [isActiveLockedStatus, h] at hact <;> simp [matchActiveStake, h]
    have hlock_s := hinv.locked_exact; rw [hsplit, sumSFActiveTranches_append] at hlock_s
    simp only [sumSFActiveTranches, matchActiveTranche, hact, ↓reduceIte] at hlock_s
    have hpend_s := hinv.pending_exact; rw [hsplit, sumPendingShortfall_append] at hpend_s
    have howed_s := hinv.owed_exact; rw [hsplit, sumOwedShortfall_append] at howed_s
    have hcons := hinv.lamport_conservation; rw [hsplit, sumSFActiveStakes_append] at hcons
    simp only [sumSFActiveStakes, has_m] at hcons
    refine ⟨hinv.pool_max_tranche_pos, hinv.pool_skew_pos, hinv.pool_window_gt_2skew,
      by dsimp only; rw [sf_map_replace]; exact hnodup_s,
      hinv.settled_nodup, ?_, ?_, ?_, ?_, ?_, ?_,
      hinv.shortfall_accrual_conservation, hinv.shortfall_redemption_conservation, ?_⟩
    · intro x hx; dsimp only; rw [sf_map_replace, ← hsplit]; exact hinv.settled_subset x hx
    · intro id0 m0 msf0 hmem
      rcases sf_mem_replace_iff hnodup_s hmem with ⟨rfl, rfl, rfl⟩ | ⟨_, hmem_old⟩
      · simp [isTerminalStatus, hst', hnot_set]
      · rw [← hsplit] at hmem_old; exact hinv.settled_iff_terminal id0 m0 msf0 hmem_old
    · intro id0 m0 msf0 hmem
      rcases sf_mem_replace_iff hnodup_s hmem with ⟨rfl, rfl, rfl⟩ | ⟨_, hmem_old⟩
      · refine ⟨(by rw [hst']; intro h; cases h), (fun hf => by rw [hst'] at hf; cases hf),
          fun _ => ⟨hhyg_m.1, by rw [hfl']; exact hhyg_m.2⟩,
          fun ht => by simp [isTerminalStatus, hst'] at ht⟩
      · rw [← hsplit] at hmem_old; exact hinv.match_hygiene id0 m0 msf0 hmem_old
    · dsimp only; rw [sumSFActiveTranches_append]
      simp only [sumSFActiveTranches, matchActiveTranche, isActiveLockedStatus, hst', ↓reduceIte, htr']
      exact hlock_s
    · dsimp only; rw [sumPendingShortfall_append]; exact hpend_s
    · dsimp only; rw [sumOwedShortfall_append]; exact howed_s
    · dsimp only; rw [sumSFActiveStakes_append]
      simp only [sumSFActiveStakes, matchActiveStake, hst', hstake']; exact hcons
  | settle_xmatch pre post id m msf okind sc now tbps tfin pl pr xl xr
      plan next_psf next_msf newly_owed hsplit hset hsf =>
    obtain ⟨hact, _, _, _, hsp⟩ :=
      ok_val_of_res_spec (plan_settle_xmatch_spec m s.pool okind sc now tbps tfin pl pr xl xr) hset
    rcases hsp with ⟨hxm, _, _, hplock, _, hmt, hmcw, hsk, _, _, _, _, _, hpcons, _, _, _, _⟩
    dsimp only at hplock hpcons
    obtain ⟨hmp', hptp', hno_le, hpts', hmo', _, _⟩ :=
      ok_val_of_res_spec
        (plan_settle_shortfall_spec s.pool_shortfall msf plan.outcome (bitIsP1 m.flags)) hsf
    have hnodup_s := hinv.ids_nodup; rw [hsplit] at hnodup_s
    have hmem_m : (id, m, msf) ∈ s.xmatches := by rw [hsplit]; simp
    have hnterm : isTerminalStatus m.status = false := by
      cases h : m.status <;> simp [isActiveLockedStatus, h] at hact <;> rfl
    have hnot_set : id ∉ s.settled_ids := by
      rw [hinv.settled_iff_terminal id m msf hmem_m, hnterm]; decide
    have hhyg_m := (hinv.match_hygiene id m msf hmem_m).2.2.1 hact
    have has_m : matchActiveStake m = m.stake_lamports.val := by
      cases h : m.status <;> simp [isActiveLockedStatus, h] at hact <;> simp [matchActiveStake, h]
    have hlock_s := hinv.locked_exact; rw [hsplit, sumSFActiveTranches_append] at hlock_s
    simp only [sumSFActiveTranches, matchActiveTranche, hact, ↓reduceIte] at hlock_s
    have hpend_s := hinv.pending_exact; rw [hsplit, sumPendingShortfall_append] at hpend_s
    simp only [sumPendingShortfall] at hpend_s
    have howed_s := hinv.owed_exact; rw [hsplit, sumOwedShortfall_append] at howed_s
    simp only [sumOwedShortfall] at howed_s
    have hcons := hinv.lamport_conservation; rw [hsplit, sumSFActiveStakes_append] at hcons
    simp only [sumSFActiveStakes, has_m] at hcons
    have h0v : (0#u64 : Std.U64).val = 0 := by decide
    refine ⟨by rw [hmt]; exact hinv.pool_max_tranche_pos,
      by rw [hsk]; exact hinv.pool_skew_pos,
      by rw [hsk, hmcw]; exact hinv.pool_window_gt_2skew,
      by dsimp only; rw [sf_map_replace]; exact hnodup_s,
      List.nodup_cons.mpr ⟨hnot_set, hinv.settled_nodup⟩, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
    · intro x hx
      simp only [List.mem_cons] at hx
      rcases hx with rfl | hx'
      · dsimp only; simp [List.map_append]
      · dsimp only; rw [sf_map_replace, ← hsplit]; exact hinv.settled_subset x hx'
    · intro id0 m0 msf0 hmem
      rcases sf_mem_replace_iff hnodup_s hmem with ⟨rfl, rfl, rfl⟩ | ⟨hne, hmem_old⟩
      · rw [hxm]; simp [isTerminalStatus]
      · rw [← hsplit] at hmem_old
        simp only [List.mem_cons, hne, false_or]
        exact hinv.settled_iff_terminal id0 m0 msf0 hmem_old
    · intro id0 m0 msf0 hmem
      rcases sf_mem_replace_iff hnodup_s hmem with ⟨rfl, rfl, rfl⟩ | ⟨_, hmem_old⟩
      · rw [hxm]
        refine ⟨(by intro h; cases h), (fun hf => by cases hf),
          fun hact' => by simp [isActiveLockedStatus] at hact',
          fun _ => ⟨by rw [hmp', h0v], fun hpos => by
            dsimp only
            exact hhyg_m.2.mp (by omega)⟩⟩
      · rw [← hsplit] at hmem_old; exact hinv.match_hygiene id0 m0 msf0 hmem_old
    · dsimp only; rw [sumSFActiveTranches_append, hxm]
      simp only [sumSFActiveTranches, matchActiveTranche, isActiveLockedStatus,
        Bool.false_eq_true, ↓reduceIte, Nat.zero_add]; omega
    · dsimp only; rw [sumPendingShortfall_append]
      simp only [sumPendingShortfall, hmp', h0v, Nat.zero_add]; omega
    · dsimp only; rw [sumOwedShortfall_append]
      simp only [sumOwedShortfall]; omega
    · dsimp only; have := hinv.shortfall_accrual_conservation; omega
    · dsimp only; have := hinv.shortfall_redemption_conservation; omega
    · dsimp only; rw [sumSFActiveStakes_append, hxm]
      simp only [sumSFActiveStakes, matchActiveStake, Nat.zero_add]; omega
  | settle_xclaim pre post id m msf now tbps tfin pl pr xl xr
      plan next_psf next_msf newly_owed hsplit hset hsf =>
    obtain ⟨hst_m, _, _, hsp⟩ :=
      ok_val_of_res_spec (plan_settle_xclaim_spec m s.pool now tbps tfin pl pr xl xr) hset
    rcases hsp with ⟨hxm, _, _, hplock, _, hmt, hmcw, hsk, _, _, _, _, _, hpcons, _, _, _, _⟩
    dsimp only at hplock hpcons
    obtain ⟨hmp', hptp', hno_le, hpts', hmo', _, _⟩ :=
      ok_val_of_res_spec
        (plan_settle_shortfall_spec s.pool_shortfall msf plan.outcome (bitIsP1 m.flags)) hsf
    have hnodup_s := hinv.ids_nodup; rw [hsplit] at hnodup_s
    have hmem_m : (id, m, msf) ∈ s.xmatches := by rw [hsplit]; simp
    have hnot_set : id ∉ s.settled_ids := by
      rw [hinv.settled_iff_terminal id m msf hmem_m]; simp [isTerminalStatus, hst_m]
    have hhyg_m := (hinv.match_hygiene id m msf hmem_m).2.2.1 (by simp [isActiveLockedStatus, hst_m])
    have hlock_s := hinv.locked_exact; rw [hsplit, sumSFActiveTranches_append] at hlock_s
    simp only [sumSFActiveTranches, matchActiveTranche, isActiveLockedStatus, hst_m, ↓reduceIte] at hlock_s
    have hpend_s := hinv.pending_exact; rw [hsplit, sumPendingShortfall_append] at hpend_s
    simp only [sumPendingShortfall] at hpend_s
    have howed_s := hinv.owed_exact; rw [hsplit, sumOwedShortfall_append] at howed_s
    simp only [sumOwedShortfall] at howed_s
    have hcons := hinv.lamport_conservation; rw [hsplit, sumSFActiveStakes_append] at hcons
    simp only [sumSFActiveStakes, matchActiveStake, hst_m] at hcons
    have h0v : (0#u64 : Std.U64).val = 0 := by decide
    refine ⟨by rw [hmt]; exact hinv.pool_max_tranche_pos,
      by rw [hsk]; exact hinv.pool_skew_pos,
      by rw [hsk, hmcw]; exact hinv.pool_window_gt_2skew,
      by dsimp only; rw [sf_map_replace]; exact hnodup_s,
      List.nodup_cons.mpr ⟨hnot_set, hinv.settled_nodup⟩, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
    · intro x hx
      simp only [List.mem_cons] at hx
      rcases hx with rfl | hx'
      · dsimp only; simp [List.map_append]
      · dsimp only; rw [sf_map_replace, ← hsplit]; exact hinv.settled_subset x hx'
    · intro id0 m0 msf0 hmem
      rcases sf_mem_replace_iff hnodup_s hmem with ⟨rfl, rfl, rfl⟩ | ⟨hne, hmem_old⟩
      · rw [hxm]; simp [isTerminalStatus]
      · rw [← hsplit] at hmem_old
        simp only [List.mem_cons, hne, false_or]
        exact hinv.settled_iff_terminal id0 m0 msf0 hmem_old
    · intro id0 m0 msf0 hmem
      rcases sf_mem_replace_iff hnodup_s hmem with ⟨rfl, rfl, rfl⟩ | ⟨_, hmem_old⟩
      · rw [hxm]
        refine ⟨(by intro h; cases h), (fun hf => by cases hf),
          fun hact' => by simp [isActiveLockedStatus] at hact',
          fun _ => ⟨by rw [hmp', h0v], fun hpos => by
            dsimp only
            exact hhyg_m.2.mp (by omega)⟩⟩
      · rw [← hsplit] at hmem_old; exact hinv.match_hygiene id0 m0 msf0 hmem_old
    · dsimp only; rw [sumSFActiveTranches_append, hxm]
      simp only [sumSFActiveTranches, matchActiveTranche, isActiveLockedStatus,
        Bool.false_eq_true, ↓reduceIte, Nat.zero_add]; omega
    · dsimp only; rw [sumPendingShortfall_append]
      simp only [sumPendingShortfall, hmp', h0v, Nat.zero_add]; omega
    · dsimp only; rw [sumOwedShortfall_append]
      simp only [sumOwedShortfall]; omega
    · dsimp only; have := hinv.shortfall_accrual_conservation; omega
    · dsimp only; have := hinv.shortfall_redemption_conservation; omega
    · dsimp only; rw [sumSFActiveStakes_append, hxm]
      simp only [sumSFActiveStakes, matchActiveStake, Nat.zero_add]; omega
  | refund_xmatch pre post id m msf kind now pl pr xl xr plan next_psf next_msf hsplit href hclr =>
    obtain ⟨htp, _, hnocert, htimeout⟩ :=
      ok_val_of_res_spec (plan_refund_xmatch_spec m s.pool kind now pl pr xl xr) href
    obtain ⟨p0, m0, hcl_eq, hpts', hptp', hmp', hmo'⟩ :=
      plan_clear_pending_shortfall_exact s.pool_shortfall msf
    rw [hclr] at hcl_eq
    have hp0_eq : next_psf = p0 ∧ next_msf = m0 := by
      have hpair := ok_inj hcl_eq
      exact ⟨congrArg Prod.fst hpair, congrArg Prod.snd hpair⟩
    rw [← hp0_eq.1] at hpts' hptp'
    rw [← hp0_eq.2] at hmp' hmo'
    have hnodup_s := hinv.ids_nodup; rw [hsplit] at hnodup_s
    have hmem_m : (id, m, msf) ∈ s.xmatches := by rw [hsplit]; simp
    have hpend_s := hinv.pending_exact; rw [hsplit, sumPendingShortfall_append] at hpend_s
    simp only [sumPendingShortfall] at hpend_s
    have howed_s := hinv.owed_exact; rw [hsplit, sumOwedShortfall_append] at howed_s
    simp only [sumOwedShortfall] at howed_s
    have h0v : (0#u64 : Std.U64).val = 0 := by decide
    cases kind with
    | NoCert =>
      obtain ⟨hst_m, _, hxm, hpool, _⟩ := hnocert rfl
      have hnot_set : id ∉ s.settled_ids := by
        rw [hinv.settled_iff_terminal id m msf hmem_m]; simp [isTerminalStatus, hst_m]
      have hhyg_m := (hinv.match_hygiene id m msf hmem_m).2.1 hst_m
      have hlock_s := hinv.locked_exact; rw [hsplit, sumSFActiveTranches_append] at hlock_s
      simp only [sumSFActiveTranches, matchActiveTranche, isActiveLockedStatus, hst_m,
        Bool.false_eq_true, ↓reduceIte, Nat.zero_add] at hlock_s
      have hcons := hinv.lamport_conservation; rw [hsplit, sumSFActiveStakes_append] at hcons
      simp only [sumSFActiveStakes, matchActiveStake, hst_m] at hcons
      refine ⟨by rw [hpool]; exact hinv.pool_max_tranche_pos,
        by rw [hpool]; exact hinv.pool_skew_pos,
        by rw [hpool]; exact hinv.pool_window_gt_2skew,
        by dsimp only; rw [sf_map_replace]; exact hnodup_s,
        List.nodup_cons.mpr ⟨hnot_set, hinv.settled_nodup⟩, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
      · intro x hx
        simp only [List.mem_cons] at hx
        rcases hx with rfl | hx'
        · dsimp only; simp [List.map_append]
        · dsimp only; rw [sf_map_replace, ← hsplit]; exact hinv.settled_subset x hx'
      · intro id0 m0 msf0 hmem
        rcases sf_mem_replace_iff hnodup_s hmem with ⟨rfl, rfl, rfl⟩ | ⟨hne, hmem_old⟩
        · rw [hxm]; simp [isTerminalStatus]
        · rw [← hsplit] at hmem_old
          simp only [List.mem_cons, hne, false_or]
          exact hinv.settled_iff_terminal id0 m0 msf0 hmem_old
      · intro id0 m0 msf0 hmem
        rcases sf_mem_replace_iff hnodup_s hmem with ⟨rfl, rfl, rfl⟩ | ⟨_, hmem_old⟩
        · rw [hxm]
          refine ⟨(by intro h; cases h), (fun hf => by cases hf),
            fun hact' => by simp [isActiveLockedStatus] at hact',
            fun _ => ⟨by rw [hmp', h0v], fun hpos => by rw [hmo', hhyg_m.2.2] at hpos; omega⟩⟩
        · rw [← hsplit] at hmem_old; exact hinv.match_hygiene id0 m0 msf0 hmem_old
      · dsimp only; rw [hpool, sumSFActiveTranches_append, hxm]
        simp only [sumSFActiveTranches, matchActiveTranche, isActiveLockedStatus,
          Bool.false_eq_true, ↓reduceIte, Nat.zero_add]; exact hlock_s
      · dsimp only; rw [sumPendingShortfall_append]
        simp only [sumPendingShortfall, hmp', h0v, Nat.zero_add]; omega
      · dsimp only; rw [sumOwedShortfall_append, hpts']
        simp only [sumOwedShortfall, hmo']; exact howed_s
      · dsimp only; have := hinv.shortfall_accrual_conservation; omega
      · dsimp only; rw [hpts']; exact hinv.shortfall_redemption_conservation
      · dsimp only; rw [hpool, sumSFActiveStakes_append, hxm, htp]
        simp only [sumSFActiveStakes, matchActiveStake, Nat.zero_add]; omega
    | Timeout =>
      obtain ⟨hst_m, _, hxm, _, _, hplock, _, hpcons, hmt, hmcw, hsk⟩ := htimeout rfl
      have hnot_set : id ∉ s.settled_ids := by
        rw [hinv.settled_iff_terminal id m msf hmem_m]; simp [isTerminalStatus, hst_m]
      have hhyg_m := (hinv.match_hygiene id m msf hmem_m).2.2.1 (by simp [isActiveLockedStatus, hst_m])
      have hlock_s := hinv.locked_exact; rw [hsplit, sumSFActiveTranches_append] at hlock_s
      simp only [sumSFActiveTranches, matchActiveTranche, isActiveLockedStatus, hst_m, ↓reduceIte] at hlock_s
      have hcons := hinv.lamport_conservation; rw [hsplit, sumSFActiveStakes_append] at hcons
      simp only [sumSFActiveStakes, matchActiveStake, hst_m] at hcons
      refine ⟨by rw [hmt]; exact hinv.pool_max_tranche_pos,
        by rw [hsk]; exact hinv.pool_skew_pos,
        by rw [hsk, hmcw]; exact hinv.pool_window_gt_2skew,
        by dsimp only; rw [sf_map_replace]; exact hnodup_s,
        List.nodup_cons.mpr ⟨hnot_set, hinv.settled_nodup⟩, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
      · intro x hx
        simp only [List.mem_cons] at hx
        rcases hx with rfl | hx'
        · dsimp only; simp [List.map_append]
        · dsimp only; rw [sf_map_replace, ← hsplit]; exact hinv.settled_subset x hx'
      · intro id0 m0 msf0 hmem
        rcases sf_mem_replace_iff hnodup_s hmem with ⟨rfl, rfl, rfl⟩ | ⟨hne, hmem_old⟩
        · rw [hxm]; simp [isTerminalStatus]
        · rw [← hsplit] at hmem_old
          simp only [List.mem_cons, hne, false_or]
          exact hinv.settled_iff_terminal id0 m0 msf0 hmem_old
      · intro id0 m0 msf0 hmem
        rcases sf_mem_replace_iff hnodup_s hmem with ⟨rfl, rfl, rfl⟩ | ⟨_, hmem_old⟩
        · rw [hxm]
          refine ⟨(by intro h; cases h), (fun hf => by cases hf),
            fun hact' => by simp [isActiveLockedStatus] at hact',
            fun _ => ⟨by rw [hmp', h0v], fun hpos => by rw [hmo', hhyg_m.1] at hpos; omega⟩⟩
        · rw [← hsplit] at hmem_old; exact hinv.match_hygiene id0 m0 msf0 hmem_old
      · dsimp only; rw [sumSFActiveTranches_append, hxm]
        simp only [sumSFActiveTranches, matchActiveTranche, isActiveLockedStatus,
          Bool.false_eq_true, ↓reduceIte, Nat.zero_add]; omega
      · dsimp only; rw [sumPendingShortfall_append]
        simp only [sumPendingShortfall, hmp', h0v, Nat.zero_add]; omega
      · dsimp only; rw [sumOwedShortfall_append, hpts']
        simp only [sumOwedShortfall, hmo']; exact howed_s
      · dsimp only; have := hinv.shortfall_accrual_conservation; omega
      · dsimp only; rw [hpts']; exact hinv.shortfall_redemption_conservation
      · dsimp only; rw [sumSFActiveStakes_append, hxm, htp]
        simp only [sumSFActiveStakes, matchActiveStake, Nat.zero_add]; omega
  | claim_xshortfall pre post id m msf pl pr player_l min_player_pb cplan hsplit hclaim =>
    obtain ⟨how_pos, _, _, _, hpaid_le_owed, _, hfree', hlock', hmt, hmcw, hsk,
      howed', hmp', hpts', hptp', _, _⟩ :=
      ok_val_of_res_spec
        (plan_claim_xshortfall_spec s.pool s.pool_shortfall msf pl pr player_l min_player_pb) hclaim
    have hnodup_s := hinv.ids_nodup; rw [hsplit] at hnodup_s
    have hmem_m : (id, m, msf) ∈ s.xmatches := by rw [hsplit]; simp
    have hhyg_m := hinv.match_hygiene id m msf hmem_m
    have hlock_s := hinv.locked_exact; rw [hsplit, sumSFActiveTranches_append] at hlock_s
    have hpend_s := hinv.pending_exact; rw [hsplit, sumPendingShortfall_append] at hpend_s
    have howed_s := hinv.owed_exact; rw [hsplit, sumOwedShortfall_append] at howed_s
    simp only [sumOwedShortfall] at howed_s
    have hcons := hinv.lamport_conservation; rw [hsplit, sumSFActiveStakes_append] at hcons
    refine ⟨by rw [hmt]; exact hinv.pool_max_tranche_pos,
      by rw [hsk]; exact hinv.pool_skew_pos,
      by rw [hsk, hmcw]; exact hinv.pool_window_gt_2skew,
      by dsimp only; rw [sf_map_replace]; exact hnodup_s,
      hinv.settled_nodup, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
    · intro x hx; dsimp only; rw [sf_map_replace, ← hsplit]; exact hinv.settled_subset x hx
    · intro id0 m0 msf0 hmem
      rcases sf_mem_replace_iff hnodup_s hmem with ⟨rfl, rfl, rfl⟩ | ⟨_, hmem_old⟩
      · exact hinv.settled_iff_terminal id0 m0 msf hmem_m
      · rw [← hsplit] at hmem_old; exact hinv.settled_iff_terminal id0 m0 msf0 hmem_old
    · intro id0 m0 msf0 hmem
      rcases sf_mem_replace_iff hnodup_s hmem with ⟨rfl, rfl, rfl⟩ | ⟨_, hmem_old⟩
      · refine ⟨hhyg_m.1, fun hf => by have := (hhyg_m.2.1 hf).2.2; omega,
          fun hact => by have := (hhyg_m.2.2.1 hact).1; omega,
          fun ht => ⟨by rw [hmp']; exact (hhyg_m.2.2.2 ht).1,
            fun _ => (hhyg_m.2.2.2 ht).2 how_pos⟩⟩
      · rw [← hsplit] at hmem_old; exact hinv.match_hygiene id0 m0 msf0 hmem_old
    · dsimp only; rw [hlock', sumSFActiveTranches_append]; exact hlock_s
    · dsimp only; rw [hptp', sumPendingShortfall_append]
      simp only [sumPendingShortfall, hmp']; exact hpend_s
    · dsimp only; rw [sumOwedShortfall_append]
      simp only [sumOwedShortfall]; omega
    · dsimp only; rw [hptp']; exact hinv.shortfall_accrual_conservation
    · dsimp only; have := hinv.shortfall_redemption_conservation; omega
    · dsimp only; rw [hlock', sumSFActiveStakes_append]
      simp only [sumSFActiveStakes] at hcons ⊢; omega

theorem shortfallProtocolReachable_inv {s : ShortfallProtocolState}
    (hr : ShortfallProtocolReachable s) : ShortfallProtocolInv s := by
  induction hr with
  | init hi => exact shortfallProtocolInit_inv hi
  | step _ hs ih => exact shortfallProtocolStep_inv ih hs

/-! ### 3.1 Tier 2 Crown Theorem 1 — Global Multi-Match Shortfall Debt Conservation & Zero Over-Redemption -/

/-- **Tier 2 Crown Theorem 1 — Global Shortfall Debt Conservation & Zero Over-Redemption:**
    In EVERY reachable multi-match protocol state `s`:
    1. `pool_shortfall.total_pending_shortfall_lamports = ∑_m pending(m)`;
    2. `pool_shortfall.total_shortfall_lamports = ∑_m owed(m)`;
    3. `pool.locked_lamports = ∑_m active_tranche(m)`;
    4. Exact accrual & redemption conservation (`paid + total_shortfall = finalized ≤ accrued`),
       hence `total_shortfall_paid ≤ total_shortfall_finalized` (**ZERO OVER-REDEMPTION**);
    5. Exact global lamport conservation across deposits, withdrawals, stakes, settlements,
       refunds, AND all partial/full shortfall redemptions;
    6. An unclamped match (`bitMirrorClamped m.flags = false`) NEVER holds pending or owed shortfall. -/
theorem multi_match_shortfall_debt_conservation {s : ShortfallProtocolState}
    (hr : ShortfallProtocolReachable s) :
    s.pool_shortfall.total_pending_shortfall_lamports.val = sumPendingShortfall s.xmatches ∧
    s.pool_shortfall.total_shortfall_lamports.val = sumOwedShortfall s.xmatches ∧
    s.pool.locked_lamports.val = sumSFActiveTranches s.xmatches ∧
    s.total_shortfall_paid + s.pool_shortfall.total_shortfall_lamports.val =
      s.total_shortfall_finalized ∧
    s.total_shortfall_paid ≤ s.total_shortfall_finalized ∧
    s.total_shortfall_finalized ≤ s.total_shortfall_accrued ∧
    (s.pool.free_lamports.val + s.pool.locked_lamports.val +
      sumSFActiveStakes s.xmatches + s.total_withdrawn +
      s.total_player_out + s.total_treasury_out + s.total_prize_out +
      s.total_shortfall_paid =
      s.total_deposited + s.total_stakes_in) ∧
    (∀ id m msf, (id, m, msf) ∈ s.xmatches → bitMirrorClamped m.flags = false →
      msf.pending_shortfall_lamports.val = 0 ∧ msf.owed_shortfall_lamports.val = 0) := by
  have hinv := shortfallProtocolReachable_inv hr
  refine ⟨hinv.pending_exact, hinv.owed_exact, hinv.locked_exact,
    by have := hinv.shortfall_redemption_conservation; omega,
    by have := hinv.shortfall_redemption_conservation; omega,
    by have := hinv.shortfall_accrual_conservation; omega,
    hinv.lamport_conservation, ?_⟩
  intro id m msf hmem huncl
  have hhyg := hinv.match_hygiene id m msf hmem
  cases hst : m.status with
  | None =>
    exact absurd hst hhyg.1
  | Funded =>
    exact ⟨(hhyg.2.1 hst).2.1, (hhyg.2.1 hst).2.2⟩
  | Locked | Claiming =>
    have hact : isActiveLockedStatus m.status = true := by simp [isActiveLockedStatus, hst]
    obtain ⟨how0, hiff⟩ := hhyg.2.2.1 hact
    refine ⟨?_, how0⟩
    by_contra hpos
    have htrue := hiff.mp (by omega)
    rw [huncl] at htrue; cases htrue
  | Settled | ClaimSettled | RefundedNoCert | RefundedTimeout =>
    have hterm : isTerminalStatus m.status = true := by simp [isTerminalStatus, hst]
    obtain ⟨hp0, himp⟩ := hhyg.2.2.2 hterm
    refine ⟨hp0, ?_⟩
    by_contra hpos
    have htrue := himp (by omega)
    rw [huncl] at htrue; cases htrue

/-! ### 3.2 Tier 2 Crown Theorem 2 — Operator Withdrawal Blocking & Lock Ring-Fencing -/

/-- **Tier 2 Crown Theorem 2a — Operator Withdrawal Strictly Blocked Under Any Shortfall:**
    In ANY reachable state `s`, whenever ANY match has positive pending or owed shortfall
    (or equivalently `pool_shortfall.total_pending > 0 ∨ pool_shortfall.total_shortfall > 0`),
    operator withdrawal is STRICTLY BLOCKED:
    1. `check_pool_withdraw_shortfall_clear s.pool_shortfall` fails with an error;
    2. NO `ShortfallProtocolStep` from `s` can increase `total_withdrawn` by even 1 lamport! -/
theorem shortfall_blocks_operator_withdrawal {s : ShortfallProtocolState}
    (hr : ShortfallProtocolReachable s)
    (hany : (∃ id m msf, (id, m, msf) ∈ s.xmatches ∧
        (0 < msf.pending_shortfall_lamports.val ∨ 0 < msf.owed_shortfall_lamports.val)) ∨
      0 < s.pool_shortfall.total_pending_shortfall_lamports.val ∨
      0 < s.pool_shortfall.total_shortfall_lamports.val) :
    (∃ e, check_pool_withdraw_shortfall_clear s.pool_shortfall = ok (core.result.Result.Err e)) ∧
    (∀ s', ShortfallProtocolStep s s' → s'.total_withdrawn = s.total_withdrawn) := by
  have hinv := shortfallProtocolReachable_inv hr
  have hpos : 0 < s.pool_shortfall.total_pending_shortfall_lamports.val ∨
      0 < s.pool_shortfall.total_shortfall_lamports.val := by
    rcases hany with ⟨id, m, msf, hmem, hp | ho⟩ | hp | ho
    · left; have := sf_pending_le_sum hmem; rw [hinv.pending_exact]; omega
    · right; have := sf_owed_le_sum hmem; rw [hinv.owed_exact]; omega
    · exact Or.inl hp
    · exact Or.inr ho
  have herr := (check_pool_withdraw_shortfall_blocked_iff s.pool_shortfall).mpr hpos
  refine ⟨herr, ?_⟩
  intro s' hstep
  cases hstep with
  | withdraw _ _ _ _ hclear _ =>
    rcases herr with ⟨e, he⟩
    rw [hclear] at he
    cases ok_inj he
  | deposit _ _ _
  | daily_rollover _ _ _ _ _ _
  | create_xmatch _ _ _ _ _ _ _ _ _
  | lock_tranche _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _
  | open_xclaim _ _ _ _ _ _ _ _ _ _
  | supersede_xclaim _ _ _ _ _ _ _ _ _ _
  | counter_equivocation _ _ _ _ _ _ _ _ _ _ _ _
  | local_equivocation _ _ _ _ _ _ _ _ _ _ _
  | settle_xmatch _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _
  | settle_xclaim _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _
  | refund_xmatch _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _
  | claim_xshortfall _ _ _ _ _ _ _ _ _ _ _ _ => rfl

/-- **Tier 2 Crown Theorem 2b — Owed Shortfall 100% Ring-Fenced From New Match Locks:**
    Across ANY `ShortfallProtocolStep.lock_tranche` (operator or non-operator, clamped or unclamped):
    1. `pool_shortfall.total_shortfall_lamports` is untouched;
    2. The earmarked shortfall reserve `min(pool.free, total_shortfall)` is EXACTLY preserved
       (`min(free', total_shortfall') = min(free, total_shortfall)`);
    3. Whenever `total_shortfall ≤ pool.free`, we ALWAYS retain `total_shortfall ≤ pool'.free`;
    4. Whenever `pool.free < total_shortfall`, non-operator locks are impossible and even an
       operator mirror-lock clamps `locked_tranche = 0#u64` and leaves `pool'.free = pool.free`! -/
theorem shortfall_ringfenced_from_locks {s s' : ShortfallProtocolState}
    {pre post : List SFMatchEntry} {id : ℕ} {m : CoreXMatch} {msf : CoreXMatchShortfall}
    {signed_tranche : Std.U64} {cw : Std.U32} {qts : Std.U64} {qage : Std.U32}
    {now : Std.I64} {is_op : Bool} {avail_free next_free delta : Std.U64}
    {plan : LockTranchePlan} {next_psf : CoreXPoolShortfall} {next_msf : CoreXMatchShortfall}
    (hsplit : s.xmatches = pre ++ (id, m, msf) :: post)
    (havail : available_pool_free_for_lock s.pool s.pool_shortfall is_op =
      ok (core.result.Result.Ok avail_free))
    (hlock : plan_lock_tranche m { s.pool with free_lamports := avail_free } s.daily_window
      signed_tranche cw qts qage now is_op = ok (core.result.Result.Ok plan))
    (hfree_sub : U64.checked_sub s.pool.free_lamports plan.xmatch.tranche_lamports = some next_free)
    (hacc : plan_accrue_pending_shortfall s.pool_shortfall signed_tranche
      plan.xmatch.tranche_lamports = ok (core.result.Result.Ok (next_psf, next_msf, delta)))
    (hs' : s' = { s with
      pool := { plan.pool with free_lamports := next_free }
      pool_shortfall := next_psf
      xmatches := pre ++ (id, plan.xmatch, next_msf) :: post
      daily_window := plan.daily_window
      total_shortfall_accrued := s.total_shortfall_accrued + delta.val }) :
    s'.pool_shortfall.total_shortfall_lamports = s.pool_shortfall.total_shortfall_lamports ∧
    min s'.pool.free_lamports.val s'.pool_shortfall.total_shortfall_lamports.val =
      min s.pool.free_lamports.val s.pool_shortfall.total_shortfall_lamports.val ∧
    (s.pool_shortfall.total_shortfall_lamports.val ≤ s.pool.free_lamports.val →
      s'.pool_shortfall.total_shortfall_lamports.val ≤ s'.pool.free_lamports.val) ∧
    (s.pool.free_lamports.val < s.pool_shortfall.total_shortfall_lamports.val →
      is_op = true ∧
      plan.xmatch.tranche_lamports = 0#u64 ∧
      s'.pool.free_lamports = s.pool.free_lamports) := by
  have _ := hsplit
  have hrf := available_pool_free_for_lock_ringfence s.pool s.pool_shortfall is_op havail
  have hlp := ok_val_of_res_spec
    (plan_lock_tranche_spec m { s.pool with free_lamports := avail_free } s.daily_window
      signed_tranche cw qts qage now is_op) hlock
  obtain ⟨_, _, hpsf_ts, _, _, _⟩ :=
    ok_val_of_res_spec
      (plan_accrue_pending_shortfall_spec s.pool_shortfall signed_tranche plan.xmatch.tranche_lamports)
      hacc
  have htr_le_av : plan.xmatch.tranche_lamports.val ≤ avail_free.val := by
    have := hlp.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.1
    simpa using this
  have hsub := u64_checked_sub_opt s.pool.free_lamports plan.xmatch.tranche_lamports
  rw [hfree_sub] at hsub
  obtain ⟨_, hnf_val⟩ := hsub
  subst hs'
  dsimp only
  have hring := hrf.2.2.2.2 plan.xmatch.tranche_lamports.val htr_le_av
  refine ⟨hpsf_ts, ?_, ?_, ?_⟩
  · rw [hpsf_ts, hnf_val]; exact hring.1
  · intro hge; rw [hpsf_ts, hnf_val]; exact hring.2 hge
  · intro hlt
    have hop : is_op = true := by
      cases ho : is_op with
      | true => rfl
      | false =>
        have hge := hrf.2.2.2.1 ho
        omega
    have hav0 : avail_free.val = 0 := by rw [hrf.2.1]; omega
    have htr0 : plan.xmatch.tranche_lamports = 0#u64 :=
      UScalar.eq_of_val_eq (by simp; omega)
    have hnf_eq : next_free = s.pool.free_lamports :=
      UScalar.eq_of_val_eq (by omega)
    exact ⟨hop, htr0, hnf_eq⟩

/-- **Tier 2 Crown Theorem 2c — Funded Shortfall Reserve Monotonicity Across ALL Non-Claim Steps:**
    The funded shortfall reserve `min(pool.free, pool_shortfall.total_shortfall)` can NEVER
    decrease across ANY protocol transition (deposit, withdraw, daily rollover, create, lock,
    open/supersede/equivocation, settle, refund) EXCEPT paying creditors via `claim_xshortfall`! -/
theorem shortfall_reserve_monotone_non_claim {s s' : ShortfallProtocolState}
    (hstep : ShortfallProtocolStep s s')
    (hnot_claim : s'.total_shortfall_paid = s.total_shortfall_paid) :
    min s.pool.free_lamports.val s.pool_shortfall.total_shortfall_lamports.val ≤
      min s'.pool.free_lamports.val s'.pool_shortfall.total_shortfall_lamports.val := by
  cases hstep with
  | deposit amount p' hp =>
    obtain ⟨_, hfree, _, _, _, _⟩ := ok_val_of_res_spec (plan_pool_deposit_spec s.pool amount) hp
    dsimp only; rw [hfree]; omega
  | withdraw amount pl pr p' hclear _ =>
    obtain ⟨hts0, _⟩ := (check_pool_withdraw_shortfall_clear_ok_iff s.pool_shortfall).mp hclear
    dsimp only; rw [hts0]; omega
  | daily_rollover _ _ _ _ _ _
  | create_xmatch _ _ _ _ _ _ _ _ _
  | open_xclaim _ _ _ _ _ _ _ _ _ _
  | supersede_xclaim _ _ _ _ _ _ _ _ _ _
  | counter_equivocation _ _ _ _ _ _ _ _ _ _ _ _
  | local_equivocation _ _ _ _ _ _ _ _ _ _ _ =>
    exact le_refl _
  | lock_tranche pre post id m msf signed_tranche cw qts qage now is_op
      avail_free next_free delta plan next_psf next_msf hsplit havail hlock hfree_sub hacc =>
    have hrf := shortfall_ringfenced_from_locks hsplit havail hlock hfree_sub hacc rfl
    exact le_of_eq hrf.2.1.symm
  | settle_xmatch _ _ _ m msf okind sc now tbps tfin pl pr xl xr
      plan next_psf next_msf newly_owed _ hset hsf =>
    obtain ⟨_, _, _, _, hsp⟩ :=
      ok_val_of_res_spec (plan_settle_xmatch_spec m s.pool okind sc now tbps tfin pl pr xl xr) hset
    have hfree' := hsp.2.2.2.2.1
    obtain ⟨_, _, _, hts', _, _, _⟩ :=
      ok_val_of_res_spec
        (plan_settle_shortfall_spec s.pool_shortfall msf plan.outcome (bitIsP1 m.flags)) hsf
    dsimp only; omega
  | settle_xclaim _ _ _ m msf now tbps tfin pl pr xl xr
      plan next_psf next_msf newly_owed _ hset hsf =>
    obtain ⟨_, _, _, hsp⟩ :=
      ok_val_of_res_spec (plan_settle_xclaim_spec m s.pool now tbps tfin pl pr xl xr) hset
    have hfree' := hsp.2.2.2.2.1
    obtain ⟨_, _, _, hts', _, _, _⟩ :=
      ok_val_of_res_spec
        (plan_settle_shortfall_spec s.pool_shortfall msf plan.outcome (bitIsP1 m.flags)) hsf
    dsimp only; omega
  | refund_xmatch _ _ _ m msf kind now pl pr xl xr plan next_psf next_msf _ href hclr =>
    obtain ⟨_, _, hnc, hto⟩ :=
      ok_val_of_res_spec (plan_refund_xmatch_spec m s.pool kind now pl pr xl xr) href
    obtain ⟨p0, m0, hcl_eq, hpts', _, _, _⟩ :=
      plan_clear_pending_shortfall_exact s.pool_shortfall msf
    rw [hclr] at hcl_eq
    have hp0_eq : next_psf = p0 := congrArg Prod.fst (ok_inj hcl_eq)
    rw [← hp0_eq] at hpts'
    dsimp only; rw [hpts']
    cases kind with
    | NoCert =>
      have hpool := (hnc rfl).2.2.2.1
      rw [hpool]
    | Timeout =>
      have hfree' := (hto rfl).2.2.2.2.2.2.1
      omega
  | claim_xshortfall _ _ _ _ msf pl pr player_l min_player_pb cplan _ hclaim =>
    obtain ⟨_, _, _, hpaid_pos, _, _, _, _, _, _, _, _, _, _, _, _, _⟩ :=
      ok_val_of_res_spec
        (plan_claim_xshortfall_spec s.pool s.pool_shortfall msf pl pr player_l min_player_pb) hclaim
    dsimp only at hnot_claim
    omega

/-! ### 3.3 Tier 2 Crown Theorem 3 — Shortfall Creditor Redemption Liveness & Adversarial-Order Non-Starvation -/

/-- Reflexive-transitive closure restricted PURELY to permissionless `claim_xshortfall` steps,
    indexed by exact step count `n`. -/
inductive ClaimOnlyChain : ℕ → ShortfallProtocolState → ShortfallProtocolState → Prop where
  | refl (s : ShortfallProtocolState) : ClaimOnlyChain 0 s s
  | step {n : ℕ} {s s₁ s₂ : ShortfallProtocolState}
      (pre post : List SFMatchEntry) (id : ℕ) (m : CoreXMatch) (msf : CoreXMatchShortfall)
      (pl pr player_l min_player_pb : Std.U64) (cplan : ClaimShortfallPlan)
      (hsplit : s.xmatches = pre ++ (id, m, msf) :: post)
      (hclaim : plan_claim_xshortfall s.pool s.pool_shortfall msf pl pr player_l min_player_pb =
        ok (core.result.Result.Ok cplan))
      (hs₁ : s₁ = { s with
        pool := cplan.pool
        pool_shortfall := cplan.pool_shortfall
        xmatches := pre ++ (id, m, cplan.match_shortfall) :: post
        total_shortfall_paid := s.total_shortfall_paid + cplan.paid_lamports.val })
      (hrest : ClaimOnlyChain n s₁ s₂) :
      ClaimOnlyChain (n + 1) s s₂

/-- Every `ClaimOnlyChain` preserves reachability (every step is a valid `ShortfallProtocolStep`). -/
theorem claimOnlyChain_preserves_reachable {n : ℕ} {s s' : ShortfallProtocolState}
    (hr : ShortfallProtocolReachable s) (hc : ClaimOnlyChain n s s') :
    ShortfallProtocolReachable s' := by
  induction hc with
  | refl _ => exact hr
  | step pre post id m msf pl pr player_l min_player_pb cplan hsplit hclaim hs₁ _ ih =>
    subst hs₁
    exact ih (ShortfallProtocolReachable.step hr
      (ShortfallProtocolStep.claim_xshortfall _ pre post id m msf pl pr player_l min_player_pb
        cplan hsplit hclaim))

/-- **Tier 2 Crown Theorem 3a — Adversarial-Order Non-Starvation Across Arbitrary Partial/Full Claims:**
    Along ANY finite sequence of partial or full `claim_xshortfall` steps (in ANY order across
    concurrent creditors!), starting from a reachable state with `total_shortfall ≤ pool.free`:
    1. The surplus `pool.free - total_shortfall` is EXACTLY conserved (`pool'.free - total_shortfall' = pool.free - total_shortfall`),
       so `total_shortfall' ≤ pool'.free` ALWAYS holds;
    2. EVERY remaining creditor `(id, m, msf)` ALWAYS satisfies `msf.owed ≤ total_shortfall' ≤ pool'.free`
       (NO earlier claimant can EVER starve ANY later creditor!);
    3. Total shortfall paid equals the exact drop in `total_shortfall` and `pool.free`
       (zero leakage, zero over-redemption). -/
theorem claim_xshortfall_adversarial_order_non_starvation {n : ℕ}
    {s s' : ShortfallProtocolState}
    (hr : ShortfallProtocolReachable s)
    (hfunded : s.pool_shortfall.total_shortfall_lamports.val ≤ s.pool.free_lamports.val)
    (hc : ClaimOnlyChain n s s') :
    s'.pool_shortfall.total_shortfall_lamports.val ≤ s'.pool.free_lamports.val ∧
    s.total_shortfall_paid ≤ s'.total_shortfall_paid ∧
    s'.pool.free_lamports.val - s'.pool_shortfall.total_shortfall_lamports.val =
      s.pool.free_lamports.val - s.pool_shortfall.total_shortfall_lamports.val ∧
    s'.pool.free_lamports.val + (s'.total_shortfall_paid - s.total_shortfall_paid) =
      s.pool.free_lamports.val ∧
    s'.pool_shortfall.total_shortfall_lamports.val +
      (s'.total_shortfall_paid - s.total_shortfall_paid) =
      s.pool_shortfall.total_shortfall_lamports.val ∧
    s'.pool_shortfall.total_pending_shortfall_lamports =
      s.pool_shortfall.total_pending_shortfall_lamports ∧
    (∀ id m msf, (id, m, msf) ∈ s'.xmatches →
      msf.owed_shortfall_lamports.val ≤ s'.pool.free_lamports.val) := by
  induction hc with
  | refl s0 =>
    have hinv := shortfallProtocolReachable_inv hr
    refine ⟨hfunded, le_refl _, rfl, by omega, by omega, rfl, ?_⟩
    intro id m msf hmem
    have hle := sf_owed_le_sum hmem
    rw [← hinv.owed_exact] at hle
    omega
  | @step n0 s0 s1 s2 pre post id m msf pl pr player_l min_player_pb cplan hsplit hclaim hs₁ hrest ih =>
    have hinv := shortfallProtocolReachable_inv hr
    obtain ⟨_, _, _, _, hpaid_le_owed, _, hfree', _, _, _, _, _, _, hpts', hptp', _, _⟩ :=
      ok_val_of_res_spec
        (plan_claim_xshortfall_spec s0.pool s0.pool_shortfall msf pl pr player_l min_player_pb) hclaim
    have hmem : (id, m, msf) ∈ s0.xmatches := by rw [hsplit]; simp
    have how_le_tot : msf.owed_shortfall_lamports.val ≤
        s0.pool_shortfall.total_shortfall_lamports.val := by
      rw [hinv.owed_exact]; exact sf_owed_le_sum hmem
    have hpaid_le_tot : cplan.paid_lamports.val ≤
        s0.pool_shortfall.total_shortfall_lamports.val := by omega
    have hr1 : ShortfallProtocolReachable s1 := by
      subst hs₁
      exact ShortfallProtocolReachable.step hr
        (ShortfallProtocolStep.claim_xshortfall s0 pre post id m msf pl pr player_l min_player_pb
          cplan hsplit hclaim)
    have hfunded1 : s1.pool_shortfall.total_shortfall_lamports.val ≤
        s1.pool.free_lamports.val := by
      subst hs₁; dsimp only; omega
    obtain ⟨hf', hmono', hsurp', hfr', hts', hpend', hcred'⟩ := ih hr1 hfunded1
    subst hs₁
    dsimp only at hmono' hsurp' hfr' hts' hpend'
    refine ⟨hf', by omega, by omega, by omega, by omega, by rw [hpend', hptp'], hcred'⟩

/-- **Tier 2 Crown Theorem 3b — Optimal-Length Shortfall Creditor Full-Redemption Liveness:**
    From ANY reachable state `s` where `pool.free ≥ pool_shortfall.total_shortfall`
    (given any rent-exempt pool balance `pool_rent_floor + pool.free ≤ U64.MAX` and per-creditor
    rent-compatible player balances `min_player_post_balance ≤ min(player_lamports + owed, U64.MAX)`):
    there exists a finite sequence of EXACTLY `k = countOwedPos s.xmatches` permissionless
    `plan_claim_xshortfall` steps reaching `s'` where:
    1. `s'.pool_shortfall.total_shortfall_lamports = 0#u64`;
    2. EVERY match `(id, m, msf) ∈ s'.xmatches` has `msf.owed_shortfall_lamports = 0#u64`
       (100% of every creditor's shortfall is paid down to 0 — ZERO creditor starvation!);
    3. `s'.total_shortfall_paid = s.total_shortfall_paid + s.pool_shortfall.total_shortfall_lamports.val`;
    4. `s'.pool.free_lamports.val = s.pool.free_lamports.val - s.pool_shortfall.total_shortfall_lamports.val`;
    5. Whenever `s.pool_shortfall.total_pending_shortfall_lamports = 0#u64`, operator withdrawals
       are cleanly unblocked (`check_pool_withdraw_shortfall_clear s'.pool_shortfall = ok (Ok ())`)! -/
theorem shortfall_creditor_full_redemption_liveness
    (s : ShortfallProtocolState)
    (pool_rent_floor : Std.U64)
    (player_cfg : ℕ → Std.U64 × Std.U64)
    (hr : ShortfallProtocolReachable s)
    (hfunded : s.pool_shortfall.total_shortfall_lamports.val ≤ s.pool.free_lamports.val)
    (hrent_pool : s.pool.free_lamports.val + pool_rent_floor.val ≤ 2 ^ 64 - 1)
    (hrent_players : ∀ id m msf, (id, m, msf) ∈ s.xmatches →
      0 < msf.owed_shortfall_lamports.val →
      (player_cfg id).2.val ≤
        min ((player_cfg id).1.val + msf.owed_shortfall_lamports.val) (2 ^ 64 - 1)) :
    ∃ s',
      ClaimOnlyChain (countOwedPos s.xmatches) s s' ∧
      ShortfallProtocolReachable s' ∧
      s'.pool_shortfall.total_shortfall_lamports = 0#u64 ∧
      (∀ id m msf, (id, m, msf) ∈ s'.xmatches → msf.owed_shortfall_lamports = 0#u64) ∧
      s'.total_shortfall_paid =
        s.total_shortfall_paid + s.pool_shortfall.total_shortfall_lamports.val ∧
      s'.pool.free_lamports.val =
        s.pool.free_lamports.val - s.pool_shortfall.total_shortfall_lamports.val ∧
      s'.pool_shortfall.total_pending_shortfall_lamports =
        s.pool_shortfall.total_pending_shortfall_lamports ∧
      (s.pool_shortfall.total_pending_shortfall_lamports = 0#u64 →
        check_pool_withdraw_shortfall_clear s'.pool_shortfall = ok (core.result.Result.Ok ())) := by
  suffices hgen : ∀ k (s : ShortfallProtocolState),
      countOwedPos s.xmatches = k →
      ShortfallProtocolReachable s →
      s.pool_shortfall.total_shortfall_lamports.val ≤ s.pool.free_lamports.val →
      s.pool.free_lamports.val + pool_rent_floor.val ≤ 2 ^ 64 - 1 →
      (∀ id m msf, (id, m, msf) ∈ s.xmatches →
        0 < msf.owed_shortfall_lamports.val →
        (player_cfg id).2.val ≤
          min ((player_cfg id).1.val + msf.owed_shortfall_lamports.val) (2 ^ 64 - 1)) →
      ∃ s',
        ClaimOnlyChain k s s' ∧
        ShortfallProtocolReachable s' ∧
        s'.pool_shortfall.total_shortfall_lamports = 0#u64 ∧
        (∀ id m msf, (id, m, msf) ∈ s'.xmatches → msf.owed_shortfall_lamports = 0#u64) ∧
        s'.total_shortfall_paid =
          s.total_shortfall_paid + s.pool_shortfall.total_shortfall_lamports.val ∧
        s'.pool.free_lamports.val =
          s.pool.free_lamports.val - s.pool_shortfall.total_shortfall_lamports.val ∧
        s'.pool_shortfall.total_pending_shortfall_lamports =
          s.pool_shortfall.total_pending_shortfall_lamports ∧
        (s.pool_shortfall.total_pending_shortfall_lamports = 0#u64 →
          check_pool_withdraw_shortfall_clear s'.pool_shortfall = ok (core.result.Result.Ok ())) by
    exact hgen (countOwedPos s.xmatches) s rfl hr hfunded hrent_pool hrent_players
  intro k
  induction k with
  | zero =>
    intro s hcnt hr hfunded _ _
    have hinv := shortfallProtocolReachable_inv hr
    have hall0 := (countOwedPos_eq_zero_iff s.xmatches).mp hcnt
    have hsum0 := sumOwedShortfall_eq_zero_of_all_zero hall0
    have hts0 : s.pool_shortfall.total_shortfall_lamports = 0#u64 :=
      UScalar.eq_of_val_eq (by rw [hinv.owed_exact, hsum0]; decide)
    have hts0_v : s.pool_shortfall.total_shortfall_lamports.val = 0 := by rw [hts0]; decide
    refine ⟨s, ClaimOnlyChain.refl s, hr, hts0, ?_, by omega, by omega, rfl, ?_⟩
    · intro id m msf hmem
      exact UScalar.eq_of_val_eq (by rw [hall0 id m msf hmem]; decide)
    · intro hpend0
      exact (check_pool_withdraw_shortfall_clear_ok_iff s.pool_shortfall).mpr
        ⟨hts0_v, by rw [hpend0]; decide⟩
  | succ k ih =>
    intro s hcnt hr hfunded hrent_pool hrent_players
    have hinv := shortfallProtocolReachable_inv hr
    obtain ⟨pre, post, id, m, msf, hsplit, how_pos⟩ :=
      exists_split_of_countOwedPos_pos (by omega : 0 < countOwedPos s.xmatches)
    have hmem : (id, m, msf) ∈ s.xmatches := by rw [hsplit]; simp
    have how_le_tot : msf.owed_shortfall_lamports.val ≤
        s.pool_shortfall.total_shortfall_lamports.val := by
      rw [hinv.owed_exact]; exact sf_owed_le_sum hmem
    have how_le_free : msf.owed_shortfall_lamports.val ≤ s.pool.free_lamports.val := by omega
    obtain ⟨pl, hpl_eq, hpl_val⟩ := u64_checked_add_some hrent_pool
    have _ := hpl_eq
    have hspend : msf.owed_shortfall_lamports.val ≤ pl.val - pool_rent_floor.val := by omega
    obtain ⟨cplan, hclaim, hpaid_eq, howed0, hfree', htot', hpend'⟩ :=
      plan_claim_xshortfall_full_payoff s.pool s.pool_shortfall msf pl pool_rent_floor
        (player_cfg id).1 (player_cfg id).2 how_pos how_le_free hspend
        (hrent_players id m msf hmem how_pos)
    let s₁ : ShortfallProtocolState := { s with
      pool := cplan.pool
      pool_shortfall := cplan.pool_shortfall
      xmatches := pre ++ (id, m, cplan.match_shortfall) :: post
      total_shortfall_paid := s.total_shortfall_paid + cplan.paid_lamports.val }
    have hr₁ : ShortfallProtocolReachable s₁ :=
      ShortfallProtocolReachable.step hr
        (ShortfallProtocolStep.claim_xshortfall s pre post id m msf pl pool_rent_floor
          (player_cfg id).1 (player_cfg id).2 cplan hsplit hclaim)
    have hcnt₁ : countOwedPos s₁.xmatches = k := by
      dsimp only [s₁]
      rw [hsplit, countOwedPos_append] at hcnt
      simp only [countOwedPos, how_pos, ↓reduceIte] at hcnt
      rw [countOwedPos_append]
      have h0v : cplan.match_shortfall.owed_shortfall_lamports.val = 0 := by rw [howed0]; decide
      simp only [countOwedPos, h0v, Nat.lt_irrefl, ↓reduceIte, Nat.zero_add]
      omega
    have hfunded₁ : s₁.pool_shortfall.total_shortfall_lamports.val ≤
        s₁.pool.free_lamports.val := by
      dsimp only [s₁]; omega
    have hrent_pool₁ : s₁.pool.free_lamports.val + pool_rent_floor.val ≤ 2 ^ 64 - 1 := by
      dsimp only [s₁]; omega
    have hnodup_s := hinv.ids_nodup; rw [hsplit] at hnodup_s
    have hrent_players₁ : ∀ id0 m0 msf0, (id0, m0, msf0) ∈ s₁.xmatches →
        0 < msf0.owed_shortfall_lamports.val →
        (player_cfg id0).2.val ≤
          min ((player_cfg id0).1.val + msf0.owed_shortfall_lamports.val) (2 ^ 64 - 1) := by
      intro id0 m0 msf0 hmem1 hpos1
      rcases sf_mem_replace_iff hnodup_s hmem1 with ⟨rfl, rfl, rfl⟩ | ⟨_, hmem_old⟩
      · rw [howed0] at hpos1; simp at hpos1
      · rw [← hsplit] at hmem_old
        exact hrent_players id0 m0 msf0 hmem_old hpos1
    obtain ⟨s', hchain₁, hr', hts0', hall0', hpaid', hfree_s', hpend_s', hunblock'⟩ :=
      ih s₁ hcnt₁ hr₁ hfunded₁ hrent_pool₁ hrent_players₁
    refine ⟨s',
      ClaimOnlyChain.step pre post id m msf pl pool_rent_floor
        (player_cfg id).1 (player_cfg id).2 cplan hsplit hclaim rfl hchain₁,
      hr', hts0', hall0', ?_, ?_, ?_, ?_⟩
    · dsimp only [s₁] at hpaid'; rw [hpaid_eq] at hpaid'; omega
    · dsimp only [s₁] at hfree_s'; omega
    · dsimp only [s₁] at hpend_s'; rw [hpend_s', hpend']
    · intro hp0; exact hunblock' (by dsimp only [s₁]; rw [hpend', hp0])

/-- **Tier 2 Crown Theorem 3c — Universal Deposit-Then-Redeem Creditor Liveness (From ANY Reachable State!):**
    Starting from ANY reachable multi-match state `s` (even with `pool.free = 0`!),
    with ZERO arithmetic-overflow precondition on the deficit deposit (since
    `total_shortfall : Std.U64` already bounds `total_shortfall ≤ U64.MAX`!),
    there exists a state `s_funded` reachable in at most 1 operator `deposit` step
    followed by an optimal `ClaimOnlyChain (countOwedPos s.xmatches) s_funded s'`
    paying 100% of EVERY match's `owed_shortfall_lamports` down to `0`! -/
theorem shortfall_deposit_and_redeem_liveness
    (s : ShortfallProtocolState)
    (hr : ShortfallProtocolReachable s) :
    ∃ s_funded s',
      (s_funded = s ∨ ShortfallProtocolStep s s_funded) ∧
      ClaimOnlyChain (countOwedPos s.xmatches) s_funded s' ∧
      ShortfallProtocolReachable s' ∧
      s'.pool_shortfall.total_shortfall_lamports = 0#u64 ∧
      (∀ id m msf, (id, m, msf) ∈ s'.xmatches → msf.owed_shortfall_lamports = 0#u64) ∧
      s'.total_shortfall_paid =
        s.total_shortfall_paid + s.pool_shortfall.total_shortfall_lamports.val ∧
      (s.pool_shortfall.total_pending_shortfall_lamports = 0#u64 →
        check_pool_withdraw_shortfall_clear s'.pool_shortfall = ok (core.result.Result.Ok ())) := by
  have h0_rent : (0#u64 : Std.U64).val = 0 := by decide
  by_cases hge : s.pool_shortfall.total_shortfall_lamports.val ≤ s.pool.free_lamports.val
  · have hmax : s.pool.free_lamports.val + (0#u64 : Std.U64).val ≤ 2 ^ 64 - 1 := by
      have := u64_val_lt s.pool.free_lamports; omega
    obtain ⟨s', hch, hr', hts0, hall0, hpaid, _, _, hunb⟩ :=
      shortfall_creditor_full_redemption_liveness s 0#u64 (fun _ => (0#u64, 0#u64))
        hr hge hmax (fun _ _ _ _ _ => by simp [h0_rent])
    exact ⟨s, s', Or.inl rfl, hch, hr', hts0, hall0, hpaid, hunb⟩
  · have hlt : s.pool.free_lamports.val < s.pool_shortfall.total_shortfall_lamports.val := by omega
    obtain ⟨deficit, hdef_eq, hdef_val⟩ := u64_checked_sub_some
      (a := s.pool_shortfall.total_shortfall_lamports) (b := s.pool.free_lamports) (by omega)
    have _ := hdef_eq
    have hdef_ne0 : deficit ≠ 0#u64 := by
      intro h0
      have h0v : deficit.val = 0 := by rw [h0]; decide
      omega
    have htot_le : s.pool.free_lamports.val + deficit.val ≤ 2 ^ 64 - 1 := by
      have := u64_val_lt s.pool_shortfall.total_shortfall_lamports; omega
    obtain ⟨nf, hnf_eq, hnf_val⟩ := u64_checked_add_some htot_le
    have hdep : plan_pool_deposit s.pool deficit =
        ok (core.result.Result.Ok { s.pool with free_lamports := nf }) := by
      unfold plan_pool_deposit
      simp only [hdef_ne0, ↓reduceIte, lift, bind_ok]
      rw [hnf_eq]
      simp [core.option.Option.ok_or, core.result.Result.Insts.CoreOpsTry.branch, bind_ok]
    let s_funded : ShortfallProtocolState := { s with
      pool := { s.pool with free_lamports := nf }
      total_deposited := s.total_deposited + deficit.val }
    have hstep : ShortfallProtocolStep s s_funded :=
      ShortfallProtocolStep.deposit s deficit { s.pool with free_lamports := nf } hdep
    have hr_f : ShortfallProtocolReachable s_funded :=
      ShortfallProtocolReachable.step hr hstep
    have hfunded_f : s_funded.pool_shortfall.total_shortfall_lamports.val ≤
        s_funded.pool.free_lamports.val := by
      dsimp only [s_funded]; omega
    have hmax_f : s_funded.pool.free_lamports.val + (0#u64 : Std.U64).val ≤ 2 ^ 64 - 1 := by
      dsimp only [s_funded]; have := u64_val_lt nf; omega
    obtain ⟨s', hch, hr', hts0, hall0, hpaid, _, _, hunb⟩ :=
      shortfall_creditor_full_redemption_liveness s_funded 0#u64 (fun _ => (0#u64, 0#u64))
        hr_f hfunded_f hmax_f (fun _ _ _ _ _ => by simp [h0_rent])
    exact ⟨s_funded, s', Or.inr hstep, hch, hr', hts0, hall0, hpaid, hunb⟩

/-- **Tier 2 Crown Theorem 3d — Strict Finite Termination Bound for Arbitrary Partial Claims:**
    Because EVERY `plan_claim_xshortfall` step pays strictly positive `paid_lamports ≥ 1`,
    ANY `ClaimOnlyChain n s s'` (even with arbitrary tiny partial claims across concurrent
    matches!) satisfies `n ≤ s.pool.free_lamports.val` AND
    `n ≤ s.pool_shortfall.total_shortfall_lamports.val`! -/
theorem shortfall_partial_claim_termination_bound {n : ℕ}
    {s s' : ShortfallProtocolState}
    (hr : ShortfallProtocolReachable s)
    (hc : ClaimOnlyChain n s s') :
    n ≤ s.pool.free_lamports.val ∧
    n ≤ s.pool_shortfall.total_shortfall_lamports.val := by
  induction hc with
  | refl _ => exact ⟨Nat.zero_le _, Nat.zero_le _⟩
  | @step n0 s0 s1 s2 pre post id m msf pl pr player_l min_player_pb cplan hsplit hclaim hs₁ _ ih =>
    have hinv := shortfallProtocolReachable_inv hr
    obtain ⟨_, _, _, hpaid_pos, hpaid_le_owed, _, hfree', _, _, _, _, _, _, hpts', _, _, _⟩ :=
      ok_val_of_res_spec
        (plan_claim_xshortfall_spec s0.pool s0.pool_shortfall msf pl pr player_l min_player_pb) hclaim
    have hmem : (id, m, msf) ∈ s0.xmatches := by rw [hsplit]; simp
    have how_le_tot : msf.owed_shortfall_lamports.val ≤
        s0.pool_shortfall.total_shortfall_lamports.val := by
      rw [hinv.owed_exact]; exact sf_owed_le_sum hmem
    have hr1 : ShortfallProtocolReachable s1 := by
      subst hs₁
      exact ShortfallProtocolReachable.step hr
        (ShortfallProtocolStep.claim_xshortfall s0 pre post id m msf pl pr player_l min_player_pb
          cplan hsplit hclaim)
    obtain ⟨hf1, ht1⟩ := ih hr1
    subst hs₁; dsimp only at hf1 ht1
    exact ⟨by omega, by omega⟩

/-- **Tier 2 Crown Theorem 4 — Two-Leg Cross-Chain Clamped Mirror-Lock + Shortfall Combined Solvency:**
    Suppose opposite cross-chain legs (`bitIsP1 mA.flags = true`, `bitIsP1 mB.flags = false`)
    settle on the SAME terminal outcome `o`, where Leg A was clamped during the operator's
    exclusive mirror-lock window (`mA.tranche ≤ signedA ≤ mB.stake`, with pending shortfall
    `delta = signedA - mA.tranche` accrued via `plan_accrue_pending_shortfall`) and Leg B
    has `mB.tranche ≤ mA.stake`. Then:
    1. Across ALL 9 outcomes, the combined post-settlement operator pool float across Chain A +
       Chain B covers 100% of Leg A's newly finalized shortfall debt with ZERO net operator loss:
       `((pA.free + pA.locked) + (pB.free + pB.locked)) + newly_owed_A ≤
         (planA.pool.free + planA.pool.locked) + (planB.pool.free + planB.pool.locked)`!
    2. When `signedA = mB.stake` and `mB.tranche = mA.stake`, combined cross-chain float net of
       `newly_owed_A` is EXACTLY conserved:
       `(planA.pool.free + planA.pool.locked) + (planB.pool.free + planB.pool.locked) =
         (pA.free + pA.locked) + (pB.free + pB.locked) + newly_owed_A`!
    3. On `WinAll` for Leg A, Player A's combined payout (`planA.split.to_player + newly_owed_A`)
       equals their exact unclamped entitlement `mA.stake + signedA`, 100% backed by Leg B's
       reimbursement `mB.stake` into Pool B! -/
theorem two_leg_clamped_mirror_lock_shortfall_solvency
    (mA mB : CoreXMatch) (pA pB : CoreXPool) (psfA : CoreXPoolShortfall)
    (signedA : Std.U64) (o : XOutcomeCore)
    (bpsA bpsB : Std.U16) (tfinA tfinB : Bool)
    (plA prA xlA xrA plB prB xlB xrB : Std.U64)
    {psfA1 psfA2 : CoreXPoolShortfall} {msfA1 msfA2 : CoreXMatchShortfall}
    {deltaA newly_owed_A : Std.U64}
    {planA planB : SettleXMatchPlan}
    (hp1A : bitIsP1 mA.flags = true) (hp2B : bitIsP1 mB.flags = false)
    (hb1 : signedA.val ≤ mB.stake_lamports.val)
    (hb2 : mB.tranche_lamports.val ≤ mA.stake_lamports.val)
    (haccA : plan_accrue_pending_shortfall psfA signedA mA.tranche_lamports =
      ok (core.result.Result.Ok (psfA1, msfA1, deltaA)))
    (hA : plan_execute_settlement mA pA o bpsA tfinA plA prA xlA xrA =
      ok (core.result.Result.Ok planA))
    (hB : plan_execute_settlement mB pB o bpsB tfinB plB prB xlB xrB =
      ok (core.result.Result.Ok planB))
    (hsetA_sf : plan_settle_shortfall psfA1 msfA1 o (bitIsP1 mA.flags) =
      ok (core.result.Result.Ok (psfA2, msfA2, newly_owed_A))) :
    ((pA.free_lamports.val + pA.locked_lamports.val) +
      (pB.free_lamports.val + pB.locked_lamports.val)) + newly_owed_A.val ≤
    (planA.pool.free_lamports.val + planA.pool.locked_lamports.val) +
      (planB.pool.free_lamports.val + planB.pool.locked_lamports.val) ∧
    (signedA.val = mB.stake_lamports.val →
     mB.tranche_lamports.val = mA.stake_lamports.val →
      (planA.pool.free_lamports.val + planA.pool.locked_lamports.val) +
        (planB.pool.free_lamports.val + planB.pool.locked_lamports.val) =
      ((pA.free_lamports.val + pA.locked_lamports.val) +
        (pB.free_lamports.val + pB.locked_lamports.val)) + newly_owed_A.val) ∧
    (isWinAllBool o true = true →
      planA.split.to_player.val + newly_owed_A.val = mA.stake_lamports.val + signedA.val) := by
  obtain ⟨hle_acc, hdeltaA, _, _, hmp1, _⟩ :=
    ok_val_of_res_spec (plan_accrue_pending_shortfall_spec psfA signedA mA.tranche_lamports) haccA
  obtain ⟨_, _, _, _, _, hno_win, hno_nwin⟩ :=
    ok_val_of_res_spec (plan_settle_shortfall_spec psfA1 msfA1 o (bitIsP1 mA.flags)) hsetA_sf
  have hsA := ok_val_of_res_spec
    (plan_execute_settlement_spec mA pA o bpsA tfinA plA prA xlA xrA) hA
  have hsB := ok_val_of_res_spec
    (plan_execute_settlement_spec mB pB o bpsB tfinB plB prB xlB xrB) hB
  have hspA_eq := ok_val_of_res_spec
    (plan_execute_settlement_split_spec mA pA o bpsA tfinA plA prA xlA xrA) hA
  have hspB_eq := ok_val_of_res_spec
    (plan_execute_settlement_split_spec mB pB o bpsB tfinB plB prB xlB xrB) hB
  rw [hp1A] at hspA_eq hno_win hno_nwin
  rw [hp2B] at hspB_eq
  have hpayA := ok_val_of_res_spec
    (compute_xleg_payoff_spec o true mA.stake_lamports mA.tranche_lamports bpsA) hspA_eq
  have hpayB := ok_val_of_res_spec
    (compute_xleg_payoff_spec o false mB.stake_lamports mB.tranche_lamports bpsB) hspB_eq
  rcases hsA with ⟨_, _, hleA, hlockA, hfreeA, _, _, _, _, hrelA, _, _, _, _, _, _, _, _⟩
  rcases hsB with ⟨_, _, hleB, hlockB, hfreeB, _, _, _, _, hrelB, _, _, _, _, _, _, _, _⟩
  have h0v : (0#u64 : Std.U64).val = 0 := by decide
  cases hwinA : isWinAllBool o true with
  | true =>
    have hno_eq : newly_owed_A = deltaA := by rw [hno_win hwinA, hmp1]
    have hlosB : isLoseAllBool o false = true := by
      cases o <;> simp [isWinAllBool, isLoseAllBool] at hwinA ⊢
    obtain ⟨hA_tp, _, _, hA_reim, hA_rel⟩ := hpayA.2.2.2.2.2.1 hwinA
    obtain ⟨_, _, _, hB_reim, hB_rel⟩ := hpayB.2.2.2.2.2.2.2.1 hlosB
    clear hpayA hpayB hspA_eq hspB_eq hA hB haccA hsetA_sf hno_win hno_nwin hmp1
    rw [hno_eq]
    exact ⟨by omega, fun heq1 heq2 => by omega, fun _ => by omega⟩
  | false =>
    have hno_eq : newly_owed_A = 0#u64 := hno_nwin hwinA
    have hno_0 : newly_owed_A.val = 0 := by rw [hno_eq, h0v]
    have hA_rel := (hpayA.2.2.2.2.2.2.1 hwinA).1
    cases hwinB : isWinAllBool o false with
    | true =>
      have hlosA : isLoseAllBool o true = true := by
        cases o <;> simp [isWinAllBool, isLoseAllBool] at hwinB ⊢
      obtain ⟨_, _, _, hA_reim, _⟩ := hpayA.2.2.2.2.2.2.2.1 hlosA
      obtain ⟨_, _, _, hB_reim, hB_rel⟩ := hpayB.2.2.2.2.2.1 hwinB
      clear hpayA hpayB hspA_eq hspB_eq hA hB haccA hsetA_sf hno_win hno_nwin hmp1
      exact ⟨by omega, fun _ heq2 => by omega, fun hw => Bool.noConfusion hw⟩
    | false =>
      have hB_rel := (hpayB.2.2.2.2.2.2.1 hwinB).1
      have hnlA : isLoseAllBool o true = false := by
        cases o <;> simp [isWinAllBool, isLoseAllBool] at hwinA hwinB ⊢
      have hnlB : isLoseAllBool o false = false := by
        cases o <;> simp [isWinAllBool, isLoseAllBool] at hwinA hwinB ⊢
      have hA_reim := hpayA.2.2.2.2.2.2.2.2.1 hnlA
      have hB_reim := hpayB.2.2.2.2.2.2.2.2.1 hnlB
      clear hpayA hpayB hspA_eq hspB_eq hA hB haccA hsetA_sf hno_win hno_nwin hmp1
      exact ⟨by omega, fun _ _ => by omega, fun hw => Bool.noConfusion hw⟩

end XchainShortfallSoundness
