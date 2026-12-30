/-
Copyright (c) 2026 Swarm Tips Research. All rights reserved.
Authors: Swarm Tips Research

Coupled Asynchronous Two-Leg `XchainCore` × `CrossChainGame`
Safety, Liveness, Sharp Censorship Threshold, Multi-Match Non-Deadlock,
& Machine-Checked Patch Regression Guards (Bug #1A, Bug #1B, Attack 1C', Bug #2A, Bug #2B).

## Soundness & Trusted Computing Base
- Zero `sorry`, zero `admit`, zero custom `axiom`, zero `unsafe`, zero `opaque`,
  zero `native_decide`, zero `bv_decide`, zero `partial`, zero `set_option`.
- Imports the actual Aeneas-extracted `XchainCore.lean` (plus `XchainCoreSoundness`
  and `XchainShortfallSoundness`) directly with zero shadowing and ZERO external
  side-assumptions (`plan_settle_xmatch` enforces `effective_rebuttal_close_deadline`
  directly and `plan_downgrade_xclaim_with_cert` closes Attack 1C' deadline-free).
- Every headline theorem depends ONLY on standard Lean 4 axioms
  (`{propext, Classical.choice, Quot.sound}` or empty).
-/
import Aeneas
import XchainCore
import XchainCoreSoundness
import XchainShortfallSoundness

open Aeneas Aeneas.Std Result ControlFlow Error
open xchain_core
open XchainCoreSoundness
open XchainShortfallSoundness

namespace XchainAsyncSoundness

/-! ## 1. Asynchronous Clock, Relay Latency, & Single-Chain Censorship Model -/

/-- Monotonic per-chain clocks bounded within `±S` seconds of global real time `τ`.
    This is the canonical NTP/UTC-skew model:
    - Pairwise skew at any instant `τ`: `|clockA τ - clockB τ| ≤ 2 * S`.
    - Worst-case cross-chain timestamp delta across real-time delay `d`:
      `clockB (τ + d) - clockA τ ≤ d + 2 * S` (and symmetrically `A ↔ B`). -/
structure AsyncClockModel (S : ℕ) where
  clockA : ℤ → ℤ
  clockB : ℤ → ℤ
  monoA : ∀ τ₁ τ₂, τ₁ ≤ τ₂ → clockA τ₁ ≤ clockA τ₂
  monoB : ∀ τ₁ τ₂, τ₁ ≤ τ₂ → clockB τ₁ ≤ clockB τ₂
  skewA : ∀ τ, -(S : ℤ) ≤ clockA τ - τ ∧ clockA τ - τ ≤ (S : ℤ)
  skewB : ∀ τ, -(S : ℤ) ≤ clockB τ - τ ∧ clockB τ - τ ≤ (S : ℤ)

theorem async_clock_pairwise_skew {S : ℕ} (cm : AsyncClockModel S) (τ : ℤ) :
    cm.clockA τ - cm.clockB τ ≤ 2 * (S : ℤ) ∧
    cm.clockB τ - cm.clockA τ ≤ 2 * (S : ℤ) := by
  have hA := cm.skewA τ
  have hB := cm.skewB τ
  omega

/-- Half-open censorship bound (`[τ₀, τ₀ + C)` blocked, landing at `τ₂ ≤ τ₁ + Δ + C`):
    cross-chain local timestamp delta is at most `C + Δ + 2*S`. -/
theorem async_clock_cross_delay_AB {S : ℕ} (cm : AsyncClockModel S)
    {τ₁ τ₂ : ℤ} {Δ C : ℕ} (hdel : τ₂ ≤ τ₁ + (Δ : ℤ) + (C : ℤ)) :
    cm.clockB τ₂ ≤ cm.clockA τ₁ + (C : ℤ) + (Δ : ℤ) + 2 * (S : ℤ) := by
  have hA := cm.skewA τ₁
  have hB := cm.skewB τ₂
  omega

theorem async_clock_cross_delay_BA {S : ℕ} (cm : AsyncClockModel S)
    {τ₁ τ₂ : ℤ} {Δ C : ℕ} (hdel : τ₂ ≤ τ₁ + (Δ : ℤ) + (C : ℤ)) :
    cm.clockA τ₂ ≤ cm.clockB τ₁ + (C : ℤ) + (Δ : ℤ) + 2 * (S : ℤ) := by
  have hA := cm.skewA τ₂
  have hB := cm.skewB τ₁
  omega

/-- Closed-interval censorship bound (`[τ₀, τ₀ + C]` blocked inclusive, landing at
    `τ₂ ≤ τ₁ + Δ + C + 1`): strict `C + Δ + 2*S < W` implies `clockB τ₂ ≤ clockA τ₁ + W`. -/
theorem async_clock_cross_delay_closed_AB {S W Δ C : ℕ} (cm : AsyncClockModel S)
    {τ₁ τ₂ : ℤ} (hdel : τ₂ ≤ τ₁ + (Δ : ℤ) + (C : ℤ) + 1)
    (hthr : C + Δ + 2 * S < W) :
    cm.clockB τ₂ ≤ cm.clockA τ₁ + (W : ℤ) := by
  have hA := cm.skewA τ₁
  have hB := cm.skewB τ₂
  omega

theorem async_clock_cross_delay_closed_BA {S W Δ C : ℕ} (cm : AsyncClockModel S)
    {τ₁ τ₂ : ℤ} (hdel : τ₂ ≤ τ₁ + (Δ : ℤ) + (C : ℤ) + 1)
    (hthr : C + Δ + 2 * S < W) :
    cm.clockA τ₂ ≤ cm.clockB τ₁ + (W : ℤ) := by
  have hA := cm.skewA τ₂
  have hB := cm.skewB τ₁
  omega

/-- Tight extremal clock model attaining the exact worst-case `2 * S` skew delta. -/
def extremalClockModel (S : ℕ) : AsyncClockModel S where
  clockA := fun τ => τ - (S : ℤ)
  clockB := fun τ => τ + (S : ℤ)
  monoA := fun _ _ h => by omega
  monoB := fun _ _ h => by omega
  skewA := fun _ => by omega
  skewB := fun _ => by omega

theorem extremalClockModel_exact_delta (S Δ C : ℕ) (τ : ℤ) :
    (extremalClockModel S).clockB (τ + (Δ : ℤ) + (C : ℤ)) =
      (extremalClockModel S).clockA τ + (C : ℤ) + (Δ : ℤ) + 2 * (S : ℤ) := by
  simp [extremalClockModel]; omega

/-! ## 2. Exact Aeneas Constructive Execution & Branch-Provenance Lemmas -/

/-- Exact arithmetic helper: build an `Std.I64` from an in-range integer `z`. -/
def mkI64 (z : ℤ) (hlo : -(2 ^ 63 : ℤ) ≤ z) (hhi : z ≤ 2 ^ 63 - 1) : Std.I64 :=
  IScalar.ofInt z (by
    have hmin : IScalar.cMin .I64 = -(2 ^ 63 : ℤ) := by decide
    have hmax : IScalar.cMax .I64 = (2 ^ 63 - 1 : ℤ) := by decide
    omega)

theorem mkI64_val (z : ℤ) (hlo : -(2 ^ 63 : ℤ) ≤ z) (hhi : z ≤ 2 ^ 63 - 1) :
    (mkI64 z hlo hhi).val = z := by
  unfold mkI64
  simp [IScalar.ofInt]

/-- Exact arithmetic helper: build an `Std.U64` from an in-range natural `n`. -/
def mkU64 (n : ℕ) (hhi : n ≤ 2 ^ 64 - 1) : Std.U64 :=
  UScalar.ofNat n (by
    have hmax : UScalar.cMax .U64 = 2 ^ 64 - 1 := by decide
    omega)

theorem mkU64_val (n : ℕ) (hhi : n ≤ 2 ^ 64 - 1) :
    (mkU64 n hhi).val = n := by
  unfold mkU64
  simp [UScalar.ofNat]

/-- Exact arithmetic helper: build an `Std.U32` from an in-range natural `n`. -/
def mkU32 (n : ℕ) (hhi : n ≤ 2 ^ 32 - 1) : Std.U32 :=
  UScalar.ofNat n (by
    have hmax : UScalar.cMax .U32 = 2 ^ 32 - 1 := by decide
    omega)

theorem mkU32_val (n : ℕ) (hhi : n ≤ 2 ^ 32 - 1) :
    (mkU32 n hhi).val = n := by
  unfold mkU32
  simp [UScalar.ofNat]

theorem u128_checked_add_some {a b : Std.U128} (hle : a.val + b.val ≤ 2 ^ 128 - 1) :
    ∃ z, U128.checked_add a b = some z ∧ z.val = a.val + b.val := by
  have hsp := U128.checked_add_bv_spec a b
  have hmax : U128.max = 2 ^ 128 - 1 := by simp [U128.max, U128.numBits]
  cases hc : U128.checked_add a b with
  | none => rw [hc] at hsp; simp [hmax] at hsp; omega
  | some z => rw [hc] at hsp; exact ⟨z, rfl, hsp.2.1⟩

/-- Duality helper between opposite legs (`is_p1 = true` vs `is_p1 = false`). -/
theorem opposite_leg_win_lose_iff (o : XOutcomeCore) (p : Bool) :
    (isWinAllBool o p = true ↔ isLoseAllBool o (!p) = true) ∧
    (isLoseAllBool o p = true ↔ isWinAllBool o (!p) = true) ∧
    (isWinAllBool o p = false → isLoseAllBool o p = false →
      isWinAllBool o (!p) = false ∧ isLoseAllBool o (!p) = false) := by
  cases o <;> cases p <;> decide

/-- A `WinAll` outcome from `deriveClaimPure` forces `step_count ∈ {1, 3, 4}` (never `0` or `2`). -/
theorem deriveClaimPure_winAll_step_pos (cp : CoreCheckpoint) (p : Bool)
    (hw : isWinAllBool (deriveClaimPure cp.step_count cp.p1_guess cp.p2_guess
      cp.first_committer cp.matchup_type) p = true) :
    1 ≤ cp.step_count.val := by
  by_contra h
  have h0 : cp.step_count.val = 0 := by omega
  unfold deriveClaimPure at hw
  simp [h0, isWinAllBool] at hw

/-- Branch-provenance postcondition for `plan_supersede_xclaim`. -/
def SupersedeBranchPost (m : CoreXMatch) (cp : CoreCheckpoint) (now : Std.I64) (r : CoreXMatch) : Prop :=
  let raw := deriveClaimPure cp.step_count cp.p1_guess cp.p2_guess cp.first_committer cp.matchup_type
  ∃ prev_o o',
    outcome_from_u8 m.best_outcome_kind = ok (some prev_o) ∧
    r.best_outcome_kind = outcomeCode o' ∧
    outcome_from_u8 r.best_outcome_kind = ok (some o') ∧
    (now.val ≤ m.match_deadline.val + ((cp.step_count.val : ℤ) + 1) * (m.claim_window_secs.val : ℤ) →
      o' = raw ∧ bitLateMirror r.flags = false) ∧
    (m.match_deadline.val + ((cp.step_count.val : ℤ) + 1) * (m.claim_window_secs.val : ℤ) < now.val →
      isWinAllBool o' (bitIsP1 m.flags) = false ∧
      ((isWinAllBool prev_o (bitIsP1 m.flags) = true ∧ isWinAllBool raw (bitIsP1 m.flags) = false ∧ o' = raw) ∨
       (isLoseAllBool raw (bitIsP1 m.flags) = true ∧ o' = raw ∧ bitLateMirror r.flags = true ∧
        now.val ≤ min (min (m.match_deadline.val + ((cp.step_count.val : ℤ) + 2) * (m.claim_window_secs.val : ℤ))
                           (m.match_deadline.val + 6 * (m.claim_window_secs.val : ℤ)))
                      (min (m.claim_window_end.val - (m.claim_window_secs.val : ℤ))
                           (m.match_deadline.val + 7 * (m.claim_window_secs.val : ℤ)))) ∨
       (bitLateMirror m.flags = true ∧ bitLateMirror r.flags = true ∧
        o' = capLateMirror true raw (bitIsP1 m.flags) ∧
        now.val ≤ min (min (m.claim_window_end.val - (m.claim_window_secs.val : ℤ))
                           (m.match_deadline.val + 7 * (m.claim_window_secs.val : ℤ)) - (m.claim_window_secs.val : ℤ))
                      (m.match_deadline.val + 6 * (m.claim_window_secs.val : ℤ)))))

/-- Exact branch-provenance specification for `plan_supersede_xclaim`. -/
theorem plan_supersede_xclaim_branch_provenance
    (m m' : CoreXMatch) (cp : CoreCheckpoint) (now : Std.I64)
    (hsup : plan_supersede_xclaim m cp now = ok (core.result.Result.Ok m')) :
    SupersedeBranchPost m cp now m' := by
  have hspec : plan_supersede_xclaim m cp now ⦃ resPost (SupersedeBranchPost m cp now) ⦄ := by
    unfold plan_supersede_xclaim
    step_res (validate_supersede_window_spec m now)
    intro _ ⟨_, _⟩
    step_res (validate_supersede_step_spec m cp.step_count)
    intro _ ⟨_, _, _, _⟩
    rw [flag_is_p1_spec, derive_claim_outcome_eq]
    simp only [bind_ok]
    set raw := deriveClaimPure cp.step_count cp.p1_guess cp.p2_guess cp.first_committer cp.matchup_type
    have hcode_raw : outcome_from_u8 (outcomeCode raw) = ok (some raw) :=
      (outcome_u8_bijection (outcomeCode raw) raw).mpr (outcome_to_u8_spec raw)
    step_res (step_claim_deadline_spec m.match_deadline m.claim_window_secs cp.step_count)
    intro sd ⟨_, hsd_val⟩
    have hprev_spec : outcome_from_u8 m.best_outcome_kind
        ⦃ optPost fun po => outcome_from_u8 m.best_outcome_kind = ok (some po) ⦄ := by
      by_cases hle : m.best_outcome_kind.val ≤ 8
      · rcases (outcome_to_from_u8 m.best_outcome_kind).1 hle with ⟨o, ho, _⟩; rw [ho]; simp
      · rw [(outcome_to_from_u8 m.best_outcome_kind).2 (by omega)]; simp
    step_m_ok_or hprev_spec
    intro prev_o hprev_eq
    dsimp only
    by_cases hle_sd : now <= sd
    · simp only [hle_sd, ↓reduceIte]
      have hnow_le : now.val ≤ m.match_deadline.val + ((cp.step_count.val : ℤ) + 1) * (m.claim_window_secs.val : ℤ) := by
        have h1 : now.val ≤ sd.val := by simpa using hle_sd
        omega
      obtain ⟨f', hf'_eq, hf'_late, _, _, _⟩ := clear_late_mirror_claim_flag_independence m.flags
      rw [flag_is_late_mirror_claim_spec] at hf'_late
      have hlate_f : bitLateMirror f' = false := ok_inj hf'_late
      simp only [hf'_eq, outcome_to_u8_spec, bind_ok]; open_res
      exact ⟨prev_o, raw, hprev_eq, rfl, hcode_raw, fun _ => ⟨rfl, hlate_f⟩, fun hgt => by omega⟩
    · simp only [hle_sd, ↓reduceIte]
      have hnow_gt : m.match_deadline.val + ((cp.step_count.val : ℤ) + 1) * (m.claim_window_secs.val : ℤ) < now.val := by
        have h1 : ¬ (now.val ≤ sd.val) := by simpa using hle_sd
        omega
      rw [is_xleg_win_all_spec]
      simp only [bind_ok]
      have hbranch : ∀ (is_dg : Bool),
          (is_dg = true → isWinAllBool prev_o (bitIsP1 m.flags) = true ∧ isWinAllBool raw (bitIsP1 m.flags) = false) →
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
                    let i ← cap_late_mirror_outcome true raw (bitIsP1 m.flags)
                    let i1 ← outcome_to_u8 i
                    ok (core.result.Result.Ok
                      { m with best_step_count := cp.step_count, best_outcome_kind := i1 })
                | core.ops.control_flow.ControlFlow.Break residual =>
                  core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                    CoreXMatch (core.convert.FromSame XChainCoreError) residual
              else ok (core.result.Result.Err XChainCoreError.DeadlinePassed))
          ⦃ resPost (SupersedeBranchPost m cp now) ⦄ := by
        intro is_dg hdg
        rw [is_xleg_lose_all_spec]
        simp only [bind_ok]
        cases is_dg with
        | true =>
          obtain ⟨hpw, hrnw⟩ := hdg rfl
          simp only [↓reduceIte, outcome_to_u8_spec, bind_ok]; open_res
          exact ⟨prev_o, raw, hprev_eq, rfl, hcode_raw, fun hle => by omega,
            fun _ => ⟨hrnw, Or.inl ⟨hpw, hrnw, rfl⟩⟩⟩
        | false =>
          simp only [Bool.false_eq_true, ↓reduceIte]
          cases hlos : isLoseAllBool raw (bitIsP1 m.flags) with
          | true =>
            simp only [↓reduceIte]
            step_res (effective_late_mirror_open_deadline_spec m cp.step_count)
            intro le hle_val
            by_cases hgt : now > le
            · simp [hgt]
            · simp only [hgt, ↓reduceIte]
              have hnow_le : now.val ≤ le.val := by
                have h1 : ¬ (le.val < now.val) := by simpa [gt_iff_lt] using hgt
                omega
              obtain ⟨f', hf'_eq, hf'_late, _, _, _⟩ := set_late_mirror_claim_flag_independence m.flags
              rw [flag_is_late_mirror_claim_spec] at hf'_late
              have hlt' : bitLateMirror f' = true := ok_inj hf'_late
              have hrnw : isWinAllBool raw (bitIsP1 m.flags) = false := by
                have hdu := (win_all_lose_all_duality raw (bitIsP1 m.flags)).2.2.1
                cases hw : isWinAllBool raw (bitIsP1 m.flags) with
                | false => rfl
                | true => exact False.elim (hdu ⟨hw, hlos⟩)
              simp only [hf'_eq, outcome_to_u8_spec, bind_ok]; open_res
              exact ⟨prev_o, raw, hprev_eq, rfl, hcode_raw, fun hle => by omega,
                fun _ => ⟨hrnw, Or.inr (Or.inl ⟨hlos, rfl, hlt', by omega⟩)⟩⟩
          | false =>
            simp only [Bool.false_eq_true, ↓reduceIte, flag_is_late_mirror_claim_spec, bind_ok]
            cases hlm : bitLateMirror m.flags with
            | false => simp
            | true =>
              simp only [↓reduceIte]
              step_res (effective_rebuttal_close_deadline_spec m)
              intro rc hrc_val
              by_cases hgt : now > rc
              · simp [hgt]
              · simp only [hgt, ↓reduceIte]
                have hnow_le : now.val ≤ rc.val := by
                  have h1 : ¬ (rc.val < now.val) := by simpa [gt_iff_lt] using hgt
                  omega
                set capped := capLateMirror true raw (bitIsP1 m.flags)
                have hcode_cap : outcome_from_u8 (outcomeCode capped) = ok (some capped) :=
                  (outcome_u8_bijection (outcomeCode capped) capped).mpr (outcome_to_u8_spec capped)
                have hcap_nw : isWinAllBool capped (bitIsP1 m.flags) = false := by
                  obtain ⟨o', ho'_eq, ho'_nw⟩ := cap_late_mirror_outcome_no_win_all raw (bitIsP1 m.flags)
                  rw [cap_late_mirror_outcome_spec] at ho'_eq
                  rw [is_xleg_win_all_spec] at ho'_nw
                  have heq : capped = o' := ok_inj ho'_eq
                  rw [heq]; exact ok_inj ho'_nw.1
                simp only [cap_late_mirror_outcome_spec, outcome_to_u8_spec, bind_ok]; open_res
                exact ⟨prev_o, capped, hprev_eq, rfl, hcode_cap, fun hle => by omega,
                  fun _ => ⟨hcap_nw, Or.inr (Or.inr ⟨hlm, hlm, rfl, by omega⟩)⟩⟩
      cases hpw : isWinAllBool prev_o (bitIsP1 m.flags) with
      | false =>
        simp only [Bool.false_eq_true, ↓reduceIte, bind_ok]
        exact hbranch false (fun h => Bool.noConfusion h)
      | true =>
        simp only [↓reduceIte, is_xleg_win_all_spec, bind_ok]
        refine hbranch _ ?_
        intro h
        cases hw : isWinAllBool raw (bitIsP1 m.flags) with
        | false => exact ⟨hpw, rfl⟩
        | true => rw [hw] at h; cases h
  exact ok_val_of_res_spec hspec hsup

/-- Exact late-mirror deadline computation for any step `k ≤ 4` on a fresh 8-window match. -/
theorem effective_late_mirror_open_deadline_ok_fresh (m : CoreXMatch) (step_count : Std.U8)
    (hstep : step_count.val ≤ 4)
    (hce : m.claim_window_end.val = m.match_deadline.val + 8 * (m.claim_window_secs.val : ℤ))
    (hlo : -(2 ^ 63 : ℤ) ≤ m.match_deadline.val)
    (hhi : m.match_deadline.val + 8 * (m.claim_window_secs.val : ℤ) ≤ 2 ^ 63 - 1) :
    ∃ d, effective_late_mirror_open_deadline m step_count = ok (core.result.Result.Ok d) ∧
      d.val = m.match_deadline.val + ((step_count.val : ℤ) + 2) * (m.claim_window_secs.val : ℤ) := by
  unfold effective_late_mirror_open_deadline late_mirror_open_deadline
  have hterm : (TERMINAL_STEP_COUNT : Std.U8).val = 4 := by unfold TERMINAL_STEP_COUNT; decide
  have hnotgt : ¬ (step_count > TERMINAL_STEP_COUNT) := by
    simp only [gt_iff_lt, UScalar.lt_equiv]; omega
  simp only [hnotgt, ↓reduceIte, lift, bind_ok]
  have h2 : (2#i64 : Std.I64).val = 2 := by decide
  obtain ⟨m2, hm2_eq, hm2_val⟩ := i64_checked_add_some
    (a := UScalar.hcast .I64 step_count) (b := 2#i64)
    (by rw [u8_hcast_i64_val, h2]; omega)
    (by rw [u8_hcast_i64_val, h2]; omega)
  rw [hm2_eq]; dsimp only [core.option.Option.ok_or, core.result.Result.Insts.CoreOpsTry.branch]
  simp only [bind_ok]
  rw [u8_hcast_i64_val, h2] at hm2_val
  have hw := u32_val_lt m.claim_window_secs
  have hmul_lo : -(2 ^ 63 : ℤ) ≤ m2.val * (m.claim_window_secs.val : ℤ) := by nlinarith
  have hmul_hi : m2.val * (m.claim_window_secs.val : ℤ) ≤ 2 ^ 63 - 1 := by
    have : m2.val * (m.claim_window_secs.val : ℤ) ≤ 8 * (m.claim_window_secs.val : ℤ) := by nlinarith
    omega
  obtain ⟨sp, hsp_eq, hsp_val⟩ := i64_checked_mul_some (a := m2)
    (b := UScalar.hcast .I64 m.claim_window_secs)
    (by rw [u32_hcast_i64_val]; exact hmul_lo)
    (by rw [u32_hcast_i64_val]; exact hmul_hi)
  rw [hsp_eq]; dsimp only [core.option.Option.ok_or, core.result.Result.Insts.CoreOpsTry.branch]
  simp only [bind_ok]
  rw [u32_hcast_i64_val] at hsp_val
  have hadd_lo : -(2 ^ 63 : ℤ) ≤ m.match_deadline.val + sp.val := by nlinarith
  have hadd_hi : m.match_deadline.val + sp.val ≤ 2 ^ 63 - 1 := by
    have : sp.val ≤ 6 * (m.claim_window_secs.val : ℤ) := by nlinarith
    omega
  obtain ⟨s2, hs2_eq, hs2_val⟩ := i64_checked_add_some (a := m.match_deadline) (b := sp) hadd_lo hadd_hi
  rw [hs2_eq]; dsimp only [core.option.Option.ok_or, core.result.Result.Insts.CoreOpsTry.branch]
  simp only [bind_ok]
  obtain ⟨reb, hreb_eq, hreb_val⟩ := late_mirror_rebuttal_deadline_ok m.match_deadline m.claim_window_secs
    (by nlinarith) (by nlinarith)
  rw [hreb_eq]; simp only [bind_ok]
  have hs2_le : s2 <= reb := by
    simp only [IScalar.le_equiv]; nlinarith
  simp only [hs2_le, ↓reduceIte, bind_ok]
  obtain ⟨ed, hed_eq, hed_val⟩ := effective_dispute_close_deadline_ok m
    (by nlinarith) (by nlinarith) (by omega) (by omega)
  rw [hed_eq]; simp only [bind_ok]
  have hs2_le_val : s2.val ≤ reb.val := by simpa [IScalar.le_equiv] using hs2_le
  have hnotlt : ¬ (ed < s2) := by
    simp only [IScalar.lt_equiv]; omega
  exact ⟨s2, by simp [hnotlt], by nlinarith⟩

/-- Constructive `plan_open_xclaim` execution on a fresh 8-window `Locked` match:
    succeeds for ANY checkpoint in-window (`now ≤ D + (k+1)*W`), OR for ANY `LoseAll`
    checkpoint in the late-mirror window (`now ≤ D + (k+2)*W`)! -/
theorem plan_open_xclaim_ok_fresh (m : CoreXMatch) (pool : CoreXPool)
    (cp : CoreCheckpoint) (now : Std.I64)
    (hst : m.status = XMatchStatusCore.Locked)
    (hleq : m.local_equivocated = false)
    (hstep : cp.step_count.val ≤ 4)
    (hce : m.claim_window_end.val = m.match_deadline.val + 8 * (m.claim_window_secs.val : ℤ))
    (hlo : -(2 ^ 63 : ℤ) ≤ m.match_deadline.val)
    (hhi : m.match_deadline.val + 8 * (m.claim_window_secs.val : ℤ) ≤ 2 ^ 63 - 1)
    (hnow :
      now.val ≤ m.match_deadline.val + ((cp.step_count.val : ℤ) + 1) * (m.claim_window_secs.val : ℤ) ∨
      (isLoseAllBool (deriveClaimPure cp.step_count cp.p1_guess cp.p2_guess
          cp.first_committer cp.matchup_type) (bitIsP1 m.flags) = true ∧
       now.val ≤ m.match_deadline.val + ((cp.step_count.val : ℤ) + 2) * (m.claim_window_secs.val : ℤ))) :
    ∃ m', plan_open_xclaim m pool cp now = ok (core.result.Result.Ok m') ∧
      m'.status = XMatchStatusCore.Claiming ∧
      m'.best_step_count = cp.step_count ∧
      m'.best_outcome_kind = outcomeCode
        (deriveClaimPure cp.step_count cp.p1_guess cp.p2_guess cp.first_committer cp.matchup_type) := by
  have hdisp_le : now.val ≤ m.match_deadline.val + 7 * (m.claim_window_secs.val : ℤ) := by
    rcases hnow with h1 | ⟨_, h2⟩ <;> nlinarith
  obtain ⟨ed, hed_eq, hed_val⟩ := effective_dispute_close_deadline_ok m
    (by nlinarith) (by nlinarith) (by omega) (by omega)
  obtain ⟨sd, hsd_eq, hsd_val⟩ := step_claim_deadline_ok m.match_deadline m.claim_window_secs
    cp.step_count hstep (by nlinarith) (by nlinarith)
  have hm_eq : { m with local_equivocated := false, status := XMatchStatusCore.Locked } = m := by
    cases m; simp_all
  have hed_eq' : effective_dispute_close_deadline
      { m with local_equivocated := false, status := XMatchStatusCore.Locked } =
      ok (core.result.Result.Ok ed) := by rw [hm_eq]; exact hed_eq
  have hval_win : validate_open_xclaim_window m pool cp.step_count now =
      ok (core.result.Result.Ok (decide (sd.val < now.val))) := by
    unfold validate_open_xclaim_window validate_open_claim_step
    have hterm : (TERMINAL_STEP_COUNT : Std.U8).val = 4 := by unfold TERMINAL_STEP_COUNT; decide
    have hnotgt_step : ¬ (cp.step_count > TERMINAL_STEP_COUNT) := by
      simp only [gt_iff_lt, UScalar.lt_equiv]; omega
    have hnotgt_ed : ¬ (now > ed) := by simp only [gt_iff_lt, IScalar.lt_equiv]; omega
    rw [hst, hleq]
    simp only [bind_ok, uncurry, ↓reduceIte, Bool.false_eq_true, hnotgt_step,
      core.result.Result.Insts.CoreOpsTry.branch, hed_eq', hnotgt_ed, hsd_eq]
    by_cases hgt_sd : now > sd
    · have hnow_gt : sd.val < now.val := by simpa [gt_iff_lt, IScalar.lt_equiv] using hgt_sd
      have hlos_case : isLoseAllBool (deriveClaimPure cp.step_count cp.p1_guess cp.p2_guess
            cp.first_committer cp.matchup_type) (bitIsP1 m.flags) = true ∧
          now.val ≤ m.match_deadline.val + ((cp.step_count.val : ℤ) + 2) * (m.claim_window_secs.val : ℤ) := by
        rcases hnow with h1 | h2
        · omega
        · exact h2
      obtain ⟨ld, hld_eq, hld_val⟩ := effective_late_mirror_open_deadline_ok_fresh m cp.step_count
        hstep hce hlo hhi
      have hld_eq' : effective_late_mirror_open_deadline
          { m with local_equivocated := false, status := XMatchStatusCore.Locked } cp.step_count =
          ok (core.result.Result.Ok ld) := by rw [hm_eq]; exact hld_eq
      have hnotgt_ld : ¬ (now > ld) := by simp only [gt_iff_lt, IScalar.lt_equiv]; omega
      simp only [hgt_sd, ↓reduceIte, hld_eq', bind_ok, hnotgt_ld, hnow_gt, decide_true]
    · have hnotlt : ¬ (sd.val < now.val) := by simpa [gt_iff_lt, IScalar.lt_equiv] using hgt_sd
      simp only [hgt_sd, ↓reduceIte, hnotlt, decide_false]
  unfold plan_open_xclaim
  rw [hval_win]
  simp only [core.result.Result.Insts.CoreOpsTry.branch, bind_ok, derive_claim_outcome_eq]
  by_cases hgt_sd : sd.val < now.val
  · have hlos_case : isLoseAllBool (deriveClaimPure cp.step_count cp.p1_guess cp.p2_guess
          cp.first_committer cp.matchup_type) (bitIsP1 m.flags) = true := by
      rcases hnow with h1 | ⟨h2, _⟩
      · omega
      · exact h2
    simp only [hgt_sd, decide_true, ↓reduceIte, flag_is_p1_spec, is_xleg_lose_all_spec,
      hlos_case, set_late_mirror_claim_flag, outcome_to_u8_spec, bind_ok]
    exact ⟨_, rfl, rfl, rfl, rfl⟩
  · simp only [hgt_sd, decide_false, Bool.false_eq_true, ↓reduceIte, outcome_to_u8_spec, bind_ok]
    exact ⟨_, rfl, rfl, rfl, rfl⟩

/-- Constructive `plan_supersede_xclaim` execution on a fresh 8-window `Claiming` match
    for: (a) in-window (`now ≤ D + (k+1)*W`), (b) Branch A (`WinAll → non-WinAll`, `now ≤ D + 7*W`),
    or (c) Branch B (`LoseAll`, `now ≤ D + (k+2)*W`). -/
theorem plan_supersede_xclaim_ok_fresh (m : CoreXMatch) (cp : CoreCheckpoint) (now : Std.I64)
    (hst : m.status = XMatchStatusCore.Claiming)
    (hleq : m.local_equivocated = false)
    (hprev : m.best_outcome_kind.val ≤ 8)
    (hlt : m.best_step_count.val < cp.step_count.val)
    (hstep : cp.step_count.val ≤ 4)
    (hce : m.claim_window_end.val = m.match_deadline.val + 8 * (m.claim_window_secs.val : ℤ))
    (hlo : -(2 ^ 63 : ℤ) ≤ m.match_deadline.val)
    (hhi : m.match_deadline.val + 8 * (m.claim_window_secs.val : ℤ) ≤ 2 ^ 63 - 1)
    (hcond :
      let raw := deriveClaimPure cp.step_count cp.p1_guess cp.p2_guess cp.first_committer cp.matchup_type
      now.val ≤ m.match_deadline.val + ((cp.step_count.val : ℤ) + 1) * (m.claim_window_secs.val : ℤ) ∨
      (isLoseAllBool raw (bitIsP1 m.flags) = true ∧
       now.val ≤ m.match_deadline.val + ((cp.step_count.val : ℤ) + 2) * (m.claim_window_secs.val : ℤ)) ∨
      (∃ prev_o, outcome_from_u8 m.best_outcome_kind = ok (some prev_o) ∧
        isWinAllBool prev_o (bitIsP1 m.flags) = true ∧
        isWinAllBool raw (bitIsP1 m.flags) = false ∧
        now.val ≤ m.match_deadline.val + 7 * (m.claim_window_secs.val : ℤ))) :
    let raw := deriveClaimPure cp.step_count cp.p1_guess cp.p2_guess cp.first_committer cp.matchup_type
    ∃ m', plan_supersede_xclaim m cp now = ok (core.result.Result.Ok m') ∧
      m'.status = XMatchStatusCore.Claiming ∧
      m'.best_step_count = cp.step_count ∧
      m'.best_outcome_kind = outcomeCode raw := by
  have hdisp_le : now.val ≤ m.match_deadline.val + 7 * (m.claim_window_secs.val : ℤ) := by
    rcases hcond with h1 | ⟨_, h2⟩ | ⟨_, _, _, _, h3⟩ <;> nlinarith
  have hdisp_ok := validate_supersede_window_ok m now hst
    (by nlinarith) (by nlinarith) (by omega) (by omega) (by omega)
  have hstep_ok := validate_supersede_step_ok m cp.step_count hleq hlt hstep
  obtain ⟨sd, hsd_eq, hsd_val⟩ := step_claim_deadline_ok m.match_deadline m.claim_window_secs
    cp.step_count hstep (by nlinarith) (by nlinarith)
  obtain ⟨prev_o, hprev_eq, _⟩ := (outcome_to_from_u8 m.best_outcome_kind).1 hprev
  unfold plan_supersede_xclaim
  rw [hdisp_ok, hstep_ok]
  simp only [core.result.Result.Insts.CoreOpsTry.branch, bind_ok,
    flag_is_p1_spec, derive_claim_outcome_eq, hsd_eq, hprev_eq, core.option.Option.ok_or]
  set raw := deriveClaimPure cp.step_count cp.p1_guess cp.p2_guess cp.first_committer cp.matchup_type
  by_cases hle_sd : now <= sd
  · simp only [hle_sd, ↓reduceIte, clear_late_mirror_claim_flag_spec, outcome_to_u8_spec, bind_ok]
    exact ⟨_, rfl, hst, rfl, rfl⟩
  · have hnow_gt : sd.val < now.val := by
      have h1 : ¬ (now.val ≤ sd.val) := by simpa using hle_sd
      omega
    simp only [hle_sd, ↓reduceIte, is_xleg_win_all_spec, bind_ok]
    cases hpw : isWinAllBool prev_o (bitIsP1 m.flags) with
    | true =>
      simp only [↓reduceIte, bind_ok]
      cases hrw : isWinAllBool raw (bitIsP1 m.flags) with
      | false =>
        simp only [is_xleg_lose_all_spec, outcome_to_u8_spec, bind_ok]
        exact ⟨_, rfl, hst, rfl, rfl⟩
      | true =>
        rcases hcond with h1 | ⟨hlos, _⟩ | ⟨po', hpo', _, hrnw, _⟩
        · omega
        · exact False.elim ((win_all_lose_all_duality raw (bitIsP1 m.flags)).2.2.1 ⟨hrw, hlos⟩)
        · rw [hprev_eq] at hpo'; rw [hrw] at hrnw; cases hrnw
    | false =>
      simp only [Bool.false_eq_true, ↓reduceIte, is_xleg_lose_all_spec, bind_ok]
      have hlos_case : isLoseAllBool raw (bitIsP1 m.flags) = true ∧
          now.val ≤ m.match_deadline.val + ((cp.step_count.val : ℤ) + 2) * (m.claim_window_secs.val : ℤ) := by
        rcases hcond with h1 | h2 | ⟨po', hpo', hpow, _, _⟩
        · omega
        · exact h2
        · rw [hprev_eq] at hpo'
          have : some prev_o = some po' := ok_inj hpo'
          injection this with heq; subst heq; rw [hpw] at hpow; cases hpow
      obtain ⟨ld, hld_eq, hld_val⟩ := effective_late_mirror_open_deadline_ok_fresh m cp.step_count
        hstep hce hlo hhi
      have hnotgt_ld : ¬ (now > ld) := by
        simp only [gt_iff_lt, IScalar.lt_equiv]; omega
      simp only [hlos_case.1, ↓reduceIte, hld_eq,
        hnotgt_ld, set_late_mirror_claim_flag, outcome_to_u8_spec, bind_ok]
      exact ⟨_, rfl, hst, rfl, rfl⟩

/-- Constructive `plan_local_equivocation` execution (deadline-free on any `Locked | Claiming` match). -/
theorem plan_local_equivocation_ok (m : CoreXMatch) (step_a : Std.U8)
    (hact : isActiveLockedStatus m.status = true)
    (hleq : m.local_equivocated = false)
    (hstep : step_a.val ≤ 4) :
    ∃ m', plan_local_equivocation m step_a step_a true = ok (core.result.Result.Ok m') ∧
      m'.status = XMatchStatusCore.Claiming ∧
      m'.local_equivocated = true ∧
      m'.counter_equivocated = m.counter_equivocated ∧
      m'.best_step_count = EQUIVOCATION_FINAL_STEP ∧
      m'.best_outcome_kind = outcomeCode (equivOutcome (bitIsP1 m.flags) true m.counter_equivocated) := by
  unfold plan_local_equivocation
  rw [can_prove_local_equivocation_spec, hact, hleq]
  have hterm : (TERMINAL_STEP_COUNT : Std.U8).val = 4 := by unfold TERMINAL_STEP_COUNT; decide
  have hnotgt : ¬ (step_a > TERMINAL_STEP_COUNT) := by
    simp only [gt_iff_lt, UScalar.lt_equiv]; omega
  simp only [Bool.not_false, Bool.and_self, ↓reduceIte, hnotgt, bne_self_eq_false,
    Bool.false_eq_true, flag_is_p1_spec,
    (equivocation_outcome_spec (bitIsP1 m.flags) true m.counter_equivocated).1,
    outcome_to_u8_spec, bind_ok]
  exact ⟨_, rfl, rfl, rfl, rfl, rfl, rfl⟩

/-- Constructive `plan_counter_equivocation` execution on a fresh 8-window match at `now ≤ D + 7*W`. -/
theorem plan_counter_equivocation_ok_fresh (m : CoreXMatch) (step_a : Std.U8) (now : Std.I64)
    (hact : isActiveLockedStatus m.status = true)
    (hceq : m.counter_equivocated = false)
    (hstep : step_a.val ≤ 4)
    (hce : m.claim_window_end.val = m.match_deadline.val + 8 * (m.claim_window_secs.val : ℤ))
    (hlo : -(2 ^ 63 : ℤ) ≤ m.match_deadline.val)
    (hhi : m.match_deadline.val + 8 * (m.claim_window_secs.val : ℤ) ≤ 2 ^ 63 - 1)
    (hnow : now.val ≤ m.match_deadline.val + 7 * (m.claim_window_secs.val : ℤ)) :
    ∃ m', plan_counter_equivocation m step_a step_a true now = ok (core.result.Result.Ok m') ∧
      m'.status = XMatchStatusCore.Claiming ∧
      m'.counter_equivocated = true ∧
      m'.local_equivocated = m.local_equivocated ∧
      m'.best_step_count = EQUIVOCATION_FINAL_STEP ∧
      m'.best_outcome_kind = outcomeCode (equivOutcome (bitIsP1 m.flags) m.local_equivocated true) := by
  obtain ⟨ed, hed_eq, hed_val⟩ := effective_dispute_close_deadline_ok m
    (by nlinarith) (by nlinarith) (by omega) (by omega)
  unfold plan_counter_equivocation
  rw [can_submit_counter_equivocation_spec, hact, hceq]
  have hterm : (TERMINAL_STEP_COUNT : Std.U8).val = 4 := by unfold TERMINAL_STEP_COUNT; decide
  have hnotgt_step : ¬ (step_a > TERMINAL_STEP_COUNT) := by
    simp only [gt_iff_lt, UScalar.lt_equiv]; omega
  have hnotgt_ed : ¬ (now > ed) := by
    simp only [gt_iff_lt, IScalar.lt_equiv]; omega
  simp only [Bool.not_false, Bool.and_self, ↓reduceIte, hed_eq,
    core.result.Result.Insts.CoreOpsTry.branch, hnotgt_ed, hnotgt_step, bne_self_eq_false,
    Bool.false_eq_true, flag_is_p1_spec,
    (equivocation_outcome_spec (bitIsP1 m.flags) m.local_equivocated true).1,
    clear_late_mirror_claim_flag_spec, outcome_to_u8_spec, bind_ok]
  exact ⟨_, rfl, rfl, rfl, rfl, rfl, rfl⟩

/-- Exact `HomogBothCorrect` (`KeepStake`) split helper: `to_player = stake, to_pool_reimburse = 0`. -/
theorem compute_xleg_payoff_homog_both_correct (local_is_p1 : Bool)
    (stake tranche : Std.U64) (bps : Std.U16) {s : XLegSplitCore}
    (h : compute_xleg_payoff XOutcomeCore.HomogBothCorrect local_is_p1 stake tranche bps =
      ok (core.result.Result.Ok s)) :
    s.to_player = stake ∧ s.to_treasury = 0#u64 ∧ s.to_prize = 0#u64 ∧
    s.to_pool_reimburse = 0#u64 ∧ s.tranche_released = tranche := by
  have hsp : compute_xleg_payoff XOutcomeCore.HomogBothCorrect local_is_p1 stake tranche bps
      ⦃ resPost fun sp => sp.to_player = stake ∧ sp.to_treasury = 0#u64 ∧
        sp.to_prize = 0#u64 ∧ sp.to_pool_reimburse = 0#u64 ∧ sp.tranche_released = tranche ⦄ := by
    unfold compute_xleg_payoff
    by_cases hs : stake = 0#u64
    · simp [hs]
    · simp only [hs, ↓reduceIte]
      by_cases hmin : bps < MIN_TREASURY_SPLIT_BPS
      · simp [hmin]
      · simp only [hmin, ↓reduceIte]
        by_cases hmax : bps > MAX_TREASURY_SPLIT_BPS
        · simp [hmax]
        · simp only [hmax, ↓reduceIte, lift, bind_ok]
          step_ok_or (u64_checked_add_opt stake tranche); intro tw _
          step_ok_or (u64_checked_div_opt stake 2#u64); intro _ _
          step_ok_or (u64_checked_sub_opt stake _); intro _ _
          step_m_ok_or (mul_div_u64_spec _ (UScalar.cast .U64 bps) BPS_DENOMINATOR); intro _ _
          step_ok_or (u64_checked_sub_opt _ _); intro _ _
          step_m_ok_or (mul_div_u64_spec stake (UScalar.cast .U64 bps) BPS_DENOMINATOR); intro _ _
          step_ok_or (u64_checked_sub_opt stake _); intro _ _
          dsimp only [bind_ok]
          step_ok_or (u64_checked_add_opt stake 0#u64); intro _ _
          step_ok_or (u64_checked_add_opt _ 0#u64); intro _ _
          step_ok_or (u64_checked_add_opt _ 0#u64); intro _ _
          step_ok_or (u64_checked_add_opt _ tranche); intro v4 _
          by_cases hne : v4 != tw
          · simp [hne]
          · simp only [hne, Bool.false_eq_true, ↓reduceIte]; open_res; exact ⟨rfl, rfl, rfl, rfl, rfl⟩
  have hres := ok_val_of_res_spec hsp h
  exact hres

/-- Constructive `plan_execute_settlement` execution whenever pool/match balances cover
    rent floors and `free + tranche + stake ≤ u64::MAX`. -/
theorem plan_execute_settlement_ok (next_match : CoreXMatch) (pool : CoreXPool)
    (o : XOutcomeCore) (bps : Std.U16) (tfin : Bool)
    (pool_lamports pool_rent_floor xmatch_lamports xmatch_rent_floor : Std.U64)
    (hstake : 0 < next_match.stake_lamports.val)
    (hbps_lo : 2000 ≤ bps.val) (hbps_hi : bps.val ≤ 8000)
    (htr_le_lock : next_match.tranche_lamports.val ≤ pool.locked_lamports.val)
    (hfree_cap : pool.free_lamports.val + next_match.tranche_lamports.val +
      next_match.stake_lamports.val ≤ 2 ^ 64 - 1)
    (hpl_rent : pool_rent_floor.val + next_match.tranche_lamports.val ≤ pool_lamports.val)
    (hxl_rent : xmatch_rent_floor.val + next_match.stake_lamports.val ≤ xmatch_lamports.val) :
    ∃ plan, plan_execute_settlement next_match pool o bps tfin
      pool_lamports pool_rent_floor xmatch_lamports xmatch_rent_floor =
      ok (core.result.Result.Ok plan) := by
  obtain ⟨sp, hsp_eq⟩ := compute_xleg_payoff_complete o (bitIsP1 next_match.flags)
    next_match.stake_lamports next_match.tranche_lamports bps hstake hbps_lo hbps_hi (by omega)
  have hsp := ok_val_of_res_spec (compute_xleg_payoff_spec o (bitIsP1 next_match.flags)
    next_match.stake_lamports next_match.tranche_lamports bps) hsp_eq
  rcases hsp with ⟨_, _, _, _, hcons, hwin, hnwin, _, _, hrel_le, htc_le_tp⟩
  obtain ⟨nl, hnl_eq, hnl_val⟩ := u64_checked_sub_some htr_le_lock
  obtain ⟨b2f, hb2f_eq, hb2f_val⟩ := u64_checked_add_some
    (a := sp.tranche_released) (b := sp.to_pool_reimburse) (by omega)
  obtain ⟨nf, hnf_eq, hnf_val⟩ := u64_checked_add_some (a := pool.free_lamports) (b := b2f) (by omega)
  have hrt : ∃ et ep, route_xleg_prize_for_tournament sp.to_treasury sp.to_prize tfin =
      ok (core.result.Result.Ok (et, ep)) ∧ et.val + ep.val = sp.to_treasury.val + sp.to_prize.val := by
    unfold route_xleg_prize_for_tournament
    cases tfin with
    | false => exact ⟨sp.to_treasury, sp.to_prize, rfl, rfl⟩
    | true =>
      obtain ⟨c, hc_eq, hc_val⟩ := u64_checked_add_some (a := sp.to_treasury) (b := sp.to_prize) (by omega)
      have h0v : (0#u64 : Std.U64).val = 0 := by decide
      refine ⟨c, 0#u64, ?_, by omega⟩
      simp only [↓reduceIte, lift, bind_ok, hc_eq, core.option.Option.ok_or,
        core.result.Result.Insts.CoreOpsTry.branch]
  obtain ⟨et, ep, hrt_eq, hrt_sum⟩ := hrt
  obtain ⟨tc, htc_eq, htc_val⟩ := u64_checked_sub_some hrel_le
  obtain ⟨fmp, hfmp_eq, hfmp_val⟩ := u64_checked_sub_some (a := sp.to_player) (b := tc) (by omega)
  obtain ⟨fm1, hfm1_eq, hfm1_val⟩ := u64_checked_add_some (a := et) (b := sp.to_pool_reimburse) (by omega)
  obtain ⟨fm2, hfm2_eq, hfm2_val⟩ := u64_checked_add_some (a := fm1) (b := ep) (by omega)
  obtain ⟨fmt, hfmt_eq, hfmt_val⟩ := u64_checked_add_some (a := fm2) (b := fmp) (by omega)
  have hfmt_eq_st : fmt = next_match.stake_lamports := UScalar.eq_of_val_eq (by omega)
  have hpr_notlt : ¬ (core.num.U64.saturating_sub pool_lamports tc < pool_rent_floor) := by
    simp only [UScalar.lt_equiv, u64_saturating_sub_val]; omega
  have hmr_notlt : ¬ (core.num.U64.saturating_sub xmatch_lamports next_match.stake_lamports < xmatch_rent_floor) := by
    simp only [UScalar.lt_equiv, u64_saturating_sub_val]; omega
  unfold plan_execute_settlement
  rw [flag_is_p1_spec]
  simp only [bind_ok, hsp_eq, lift, hnl_eq, hb2f_eq, hnf_eq, hrt_eq, htc_eq, hfmp_eq,
    hfm1_eq, hfm2_eq, hfmt_eq, hfmt_eq_st, core.option.Option.ok_or,
    core.result.Result.Insts.CoreOpsTry.branch, bne_self_eq_false, Bool.false_eq_true,
    ↓reduceIte, hpr_notlt, hmr_notlt, outcome_local_won_spec, uncurry]
  exact ⟨_, rfl⟩

/-- Constructive `plan_settle_xclaim` execution past `claim_window_end` (or immediately on
    local-only equivocation). -/
theorem plan_settle_xclaim_ok (m : CoreXMatch) (pool : CoreXPool) (now : Std.I64)
    (bps : Std.U16) (tfin : Bool)
    (pool_lamports pool_rent_floor xmatch_lamports xmatch_rent_floor : Std.U64)
    (hst : m.status = XMatchStatusCore.Claiming)
    (ho : ∃ o, outcome_from_u8 m.best_outcome_kind = ok (some o))
    (htime : (m.local_equivocated = true ∧ m.counter_equivocated = false) ∨
      m.claim_window_end.val < now.val)
    (hstake : 0 < m.stake_lamports.val)
    (hbps_lo : 2000 ≤ bps.val) (hbps_hi : bps.val ≤ 8000)
    (htr_le_lock : m.tranche_lamports.val ≤ pool.locked_lamports.val)
    (hfree_cap : pool.free_lamports.val + m.tranche_lamports.val +
      m.stake_lamports.val ≤ 2 ^ 64 - 1)
    (hpl_rent : pool_rent_floor.val + m.tranche_lamports.val ≤ pool_lamports.val)
    (hxl_rent : xmatch_rent_floor.val + m.stake_lamports.val ≤ xmatch_lamports.val) :
    ∃ plan, plan_settle_xclaim m pool now bps tfin
      pool_lamports pool_rent_floor xmatch_lamports xmatch_rent_floor =
      ok (core.result.Result.Ok plan) := by
  obtain ⟨o, ho_eq⟩ := ho
  obtain ⟨plan, hplan⟩ := plan_execute_settlement_ok { m with status := XMatchStatusCore.ClaimSettled }
    pool o bps tfin pool_lamports pool_rent_floor xmatch_lamports xmatch_rent_floor
    hstake hbps_lo hbps_hi htr_le_lock hfree_cap hpl_rent hxl_rent
  refine ⟨plan, ?_⟩
  unfold plan_settle_xclaim
  rw [hst]
  cases hleq : m.local_equivocated <;> cases hceq : m.counter_equivocated
  · have hnotle : ¬ (now <= m.claim_window_end) := by
      rcases htime with ⟨h1, _⟩ | hgt
      · rw [hleq] at h1; cases h1
      · simp only [IScalar.le_equiv]; omega
    simp only [↓reduceIte, Bool.false_eq_true, bind_ok, hnotle, ho_eq,
      core.option.Option.ok_or, core.result.Result.Insts.CoreOpsTry.branch]
    have hmeq : ({ m with local_equivocated := false, counter_equivocated := false, status := XMatchStatusCore.ClaimSettled }) = { m with status := XMatchStatusCore.ClaimSettled } := by
      cases m; simp_all
    rw [hmeq, hplan]
  · have hnotle : ¬ (now <= m.claim_window_end) := by
      rcases htime with ⟨h1, _⟩ | hgt
      · rw [hleq] at h1; cases h1
      · simp only [IScalar.le_equiv]; omega
    simp only [↓reduceIte, Bool.false_eq_true, bind_ok, hnotle, ho_eq,
      core.option.Option.ok_or, core.result.Result.Insts.CoreOpsTry.branch]
    have hmeq : ({ m with local_equivocated := false, counter_equivocated := true, status := XMatchStatusCore.ClaimSettled }) = { m with status := XMatchStatusCore.ClaimSettled } := by
      cases m; simp_all
    rw [hmeq, hplan]
  · simp only [↓reduceIte, Bool.false_eq_true, not_false_eq_true, decide_true, bind_ok, ho_eq,
      core.option.Option.ok_or, core.result.Result.Insts.CoreOpsTry.branch]
    have hmeq : ({ m with local_equivocated := true, counter_equivocated := false, status := XMatchStatusCore.ClaimSettled }) = { m with status := XMatchStatusCore.ClaimSettled } := by
      cases m; simp_all
    rw [hmeq, hplan]
  · have hnotle : ¬ (now <= m.claim_window_end) := by
      rcases htime with ⟨_, h2⟩ | hgt
      · rw [hceq] at h2; cases h2
      · simp only [IScalar.le_equiv]; omega
    simp only [↓reduceIte, not_true_eq_false, decide_false, Bool.false_eq_true, bind_ok, hnotle, ho_eq,
      core.option.Option.ok_or, core.result.Result.Insts.CoreOpsTry.branch]
    have hmeq : ({ m with local_equivocated := true, counter_equivocated := true, status := XMatchStatusCore.ClaimSettled }) = { m with status := XMatchStatusCore.ClaimSettled } := by
      cases m; simp_all
    rw [hmeq, hplan]

/-- Constructive `plan_settle_xmatch` execution for a `LoseAll` 3-of-3 `OutcomeCert` (deadline-free,
    succeeds from any `Locked | Claiming` state even when `local_equivocated = true`!). -/
theorem plan_settle_xmatch_loseall_ok (m : CoreXMatch) (pool : CoreXPool)
    (o : XOutcomeCore) (step_count : Std.U8) (now : Std.I64)
    (bps : Std.U16) (tfin : Bool)
    (pool_lamports pool_rent_floor xmatch_lamports xmatch_rent_floor : Std.U64)
    (hact : isActiveLockedStatus m.status = true)
    (hstep_ok : step_count = TERMINAL_STEP_COUNT ∨ isTimeoutBool o = true)
    (hlos : isLoseAllBool o (bitIsP1 m.flags) = true)
    (hstake : 0 < m.stake_lamports.val)
    (hbps_lo : 2000 ≤ bps.val) (hbps_hi : bps.val ≤ 8000)
    (htr_le_lock : m.tranche_lamports.val ≤ pool.locked_lamports.val)
    (hfree_cap : pool.free_lamports.val + m.tranche_lamports.val +
      m.stake_lamports.val ≤ 2 ^ 64 - 1)
    (hpl_rent : pool_rent_floor.val + m.tranche_lamports.val ≤ pool_lamports.val)
    (hxl_rent : xmatch_rent_floor.val + m.stake_lamports.val ≤ xmatch_lamports.val) :
    ∃ plan, plan_settle_xmatch m pool (outcomeCode o) step_count now bps tfin
      pool_lamports pool_rent_floor xmatch_lamports xmatch_rent_floor =
      ok (core.result.Result.Ok plan) := by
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
  obtain ⟨plan, hplan⟩ := plan_execute_settlement_ok { m with status := XMatchStatusCore.Settled }
    pool o bps tfin pool_lamports pool_rent_floor xmatch_lamports xmatch_rent_floor
    hstake hbps_lo hbps_hi htr_le_lock hfree_cap hpl_rent hxl_rent
  refine ⟨plan, ?_⟩
  unfold plan_settle_xmatch
  cases hst : m.status with
  | None | Funded | Settled | ClaimSettled | RefundedNoCert | RefundedTimeout =>
    simp [isActiveLockedStatus, hst] at hact
  | Locked =>
    simp only [bind_ok, uncurry, ↓reduceIte, hval_ok, core.result.Result.Insts.CoreOpsTry.branch,
      flag_is_p1_spec, can_settle_xmatch_spec, is_xleg_lose_all_spec, hlos]
    rw [← hplan]
  | Claiming =>
    simp only [bind_ok, uncurry, ↓reduceIte, hval_ok, core.result.Result.Insts.CoreOpsTry.branch,
      flag_is_p1_spec, can_settle_xmatch_spec, is_xleg_lose_all_spec, hlos]
    cases hleq : m.local_equivocated <;> simp only [Bool.not_false, Bool.not_true, ↓reduceIte,
      Bool.false_eq_true]
    · have hmeq : { m with local_equivocated := false, status := XMatchStatusCore.Settled } =
          { m with status := XMatchStatusCore.Settled } := by cases m; simp_all
      rw [hmeq, hplan]
    · have hmeq : { m with local_equivocated := true, status := XMatchStatusCore.Settled } =
          { m with status := XMatchStatusCore.Settled } := by cases m; simp_all
      rw [hmeq, hplan]

/-- Constructive `plan_settle_xmatch` execution for a non-`LoseAll` 3-of-3 `OutcomeCert`
    when `now ≤ effective_rebuttal_close_deadline` (`D + 6*W` on fresh 8W match) and `!m.local_equivocated`. -/
theorem plan_settle_xmatch_nonlose_ok_fresh (m : CoreXMatch) (pool : CoreXPool)
    (o : XOutcomeCore) (step_count : Std.U8) (now : Std.I64)
    (bps : Std.U16) (tfin : Bool)
    (pool_lamports pool_rent_floor xmatch_lamports xmatch_rent_floor : Std.U64)
    (hact : isActiveLockedStatus m.status = true)
    (hleq : m.local_equivocated = false)
    (hstep_ok : step_count = TERMINAL_STEP_COUNT ∨ isTimeoutBool o = true)
    (hnlos : isLoseAllBool o (bitIsP1 m.flags) = false)
    (hce : m.claim_window_end.val = m.match_deadline.val + 8 * (m.claim_window_secs.val : ℤ))
    (hlo : -(2 ^ 63 : ℤ) ≤ m.match_deadline.val)
    (hhi : m.match_deadline.val + 8 * (m.claim_window_secs.val : ℤ) ≤ 2 ^ 63 - 1)
    (hnow : now.val ≤ m.match_deadline.val + 6 * (m.claim_window_secs.val : ℤ))
    (hstake : 0 < m.stake_lamports.val)
    (hbps_lo : 2000 ≤ bps.val) (hbps_hi : bps.val ≤ 8000)
    (htr_le_lock : m.tranche_lamports.val ≤ pool.locked_lamports.val)
    (hfree_cap : pool.free_lamports.val + m.tranche_lamports.val +
      m.stake_lamports.val ≤ 2 ^ 64 - 1)
    (hpl_rent : pool_rent_floor.val + m.tranche_lamports.val ≤ pool_lamports.val)
    (hxl_rent : xmatch_rent_floor.val + m.stake_lamports.val ≤ xmatch_lamports.val) :
    ∃ plan, plan_settle_xmatch m pool (outcomeCode o) step_count now bps tfin
      pool_lamports pool_rent_floor xmatch_lamports xmatch_rent_floor =
      ok (core.result.Result.Ok plan) ∧
      plan_execute_settlement { m with status := XMatchStatusCore.Settled } pool o bps tfin
        pool_lamports pool_rent_floor xmatch_lamports xmatch_rent_floor =
        ok (core.result.Result.Ok plan) := by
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
  obtain ⟨ed, hed_eq, hed_val⟩ := effective_rebuttal_close_deadline_ok m hlo hhi hce
  have hnotgt_ed : ¬ (now > ed) := by simp only [gt_iff_lt, IScalar.lt_equiv]; omega
  obtain ⟨plan, hplan⟩ := plan_execute_settlement_ok { m with status := XMatchStatusCore.Settled }
    pool o bps tfin pool_lamports pool_rent_floor xmatch_lamports xmatch_rent_floor
    hstake hbps_lo hbps_hi htr_le_lock hfree_cap hpl_rent hxl_rent
  refine ⟨plan, ?_, hplan⟩
  unfold plan_settle_xmatch
  cases hst : m.status with
  | None | Funded | Settled | ClaimSettled | RefundedNoCert | RefundedTimeout =>
    simp [isActiveLockedStatus, hst] at hact
  | Locked =>
    have hm_eq : { m with status := XMatchStatusCore.Locked } = m := by cases m; simp_all
    simp only [bind_ok, uncurry, ↓reduceIte, hval_ok, core.result.Result.Insts.CoreOpsTry.branch,
      hm_eq, flag_is_p1_spec, can_settle_xmatch_spec, is_xleg_lose_all_spec, hnlos,
      Bool.false_eq_true, hed_eq, hnotgt_ed]
    rw [← hplan]
  | Claiming =>
    have hm_eq : { m with local_equivocated := false, status := XMatchStatusCore.Claiming } = m := by
      cases m; simp_all
    have hm_eq2 : { m with local_equivocated := false, status := XMatchStatusCore.Settled } =
        { m with status := XMatchStatusCore.Settled } := by cases m; simp_all
    simp only [bind_ok, uncurry, ↓reduceIte, hval_ok, core.result.Result.Insts.CoreOpsTry.branch,
      flag_is_p1_spec, can_settle_xmatch_spec, hleq, Bool.not_false, is_xleg_lose_all_spec,
      hnlos, Bool.false_eq_true, hm_eq, hed_eq, hnotgt_ed, hm_eq2]
    rw [hplan]

/-- Exact refusal of `plan_settle_xmatch` for any non-`LoseAll` `OutcomeCert` past `D + 6*W`
    (`effective_rebuttal_close_deadline`) on an un-equivocated fresh 8W match (`Err DeadlinePassed`). -/
theorem plan_settle_xmatch_nonlose_deadline_passed (m : CoreXMatch) (pool : CoreXPool)
    (o : XOutcomeCore) (step_count : Std.U8) (now : Std.I64)
    (bps : Std.U16) (tfin : Bool)
    (pool_lamports pool_rent_floor xmatch_lamports xmatch_rent_floor : Std.U64)
    (hact : isActiveLockedStatus m.status = true)
    (hleq : m.local_equivocated = false)
    (hstep_ok : step_count = TERMINAL_STEP_COUNT ∨ isTimeoutBool o = true)
    (hnlos : isLoseAllBool o (bitIsP1 m.flags) = false)
    (hce : m.claim_window_end.val = m.match_deadline.val + 8 * (m.claim_window_secs.val : ℤ))
    (hlo : -(2 ^ 63 : ℤ) ≤ m.match_deadline.val)
    (hhi : m.match_deadline.val + 8 * (m.claim_window_secs.val : ℤ) ≤ 2 ^ 63 - 1)
    (hnow : m.match_deadline.val + 6 * (m.claim_window_secs.val : ℤ) < now.val) :
    plan_settle_xmatch m pool (outcomeCode o) step_count now bps tfin
      pool_lamports pool_rent_floor xmatch_lamports xmatch_rent_floor =
      ok (core.result.Result.Err XChainCoreError.DeadlinePassed) := by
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
  obtain ⟨ed, hed_eq, hed_val⟩ := effective_rebuttal_close_deadline_ok m hlo hhi hce
  have hgt_ed : now > ed := by simp only [gt_iff_lt, IScalar.lt_equiv]; omega
  unfold plan_settle_xmatch
  cases hst : m.status with
  | None | Funded | Settled | ClaimSettled | RefundedNoCert | RefundedTimeout =>
    simp [isActiveLockedStatus, hst] at hact
  | Locked =>
    have hm_eq : { m with status := XMatchStatusCore.Locked } = m := by cases m; simp_all
    simp only [bind_ok, uncurry, ↓reduceIte, hval_ok, core.result.Result.Insts.CoreOpsTry.branch,
      hm_eq, flag_is_p1_spec, can_settle_xmatch_spec, is_xleg_lose_all_spec, hnlos,
      Bool.false_eq_true, hed_eq, hgt_ed]
  | Claiming =>
    have hm_eq : { m with local_equivocated := false, status := XMatchStatusCore.Claiming } = m := by
      cases m; simp_all
    simp only [bind_ok, uncurry, ↓reduceIte, hval_ok, core.result.Result.Insts.CoreOpsTry.branch,
      flag_is_p1_spec, can_settle_xmatch_spec, hleq, Bool.not_false, is_xleg_lose_all_spec,
      hnlos, Bool.false_eq_true, hm_eq, hed_eq, hgt_ed]

/-- Exact refusal of `plan_supersede_xclaim` past `D + 7*W` on a fresh 8W `Claiming` match. -/
theorem plan_supersede_xclaim_deadline_passed (m : CoreXMatch) (cp : CoreCheckpoint) (now : Std.I64)
    (hst : m.status = XMatchStatusCore.Claiming)
    (hce : m.claim_window_end.val = m.match_deadline.val + 8 * (m.claim_window_secs.val : ℤ))
    (hlo : -(2 ^ 63 : ℤ) ≤ m.match_deadline.val)
    (hhi : m.match_deadline.val + 8 * (m.claim_window_secs.val : ℤ) ≤ 2 ^ 63 - 1)
    (hnow : m.match_deadline.val + 7 * (m.claim_window_secs.val : ℤ) < now.val) :
    plan_supersede_xclaim m cp now = ok (core.result.Result.Err XChainCoreError.DeadlinePassed) := by
  obtain ⟨ed, hed_eq, hed_val⟩ := effective_dispute_close_deadline_ok m
    (by nlinarith) (by nlinarith) (by omega) (by omega)
  have hgt_ed : now > ed := by simp only [gt_iff_lt, IScalar.lt_equiv]; omega
  have hm_eq : { m with status := XMatchStatusCore.Claiming } = m := by cases m; simp_all
  unfold plan_supersede_xclaim validate_supersede_window
  rw [hst]
  simp only [bind_ok, uncurry, ↓reduceIte, hm_eq, hed_eq,
    core.result.Result.Insts.CoreOpsTry.branch, hgt_ed, from_residual_same_err]

/-- Constructive `plan_refund_xmatch(..., Timeout)` execution on a `Locked` match past `timeoutOpensAt`. -/
theorem plan_refund_xmatch_timeout_ok (m : CoreXMatch) (pool : CoreXPool) (now : Std.I64)
    (pool_lamports pool_rent_floor xmatch_lamports xmatch_rent_floor : Std.U64)
    (hst : m.status = XMatchStatusCore.Locked)
    (hlo : -(2 ^ 126 : ℤ) ≤ m.match_deadline.val)
    (hhi : m.match_deadline.val + 8 * (pool.max_claim_window_secs.val : ℤ) +
      2 * (pool.skew_margin_secs.val : ℤ) ≤ 2 ^ 126)
    (hce_lo : -(2 ^ 126 : ℤ) ≤ m.claim_window_end.val)
    (hce_hi : m.claim_window_end.val + 2 * (pool.skew_margin_secs.val : ℤ) ≤ 2 ^ 126)
    (hnow : max (m.match_deadline.val + 8 * (pool.max_claim_window_secs.val : ℤ) +
                  2 * (pool.skew_margin_secs.val : ℤ))
                (m.claim_window_end.val + 2 * (pool.skew_margin_secs.val : ℤ)) < now.val)
    (htr_le_lock : m.tranche_lamports.val ≤ pool.locked_lamports.val)
    (hfree_cap : pool.free_lamports.val + m.tranche_lamports.val ≤ 2 ^ 64 - 1)
    (hpl_rent : pool_rent_floor.val ≤ pool_lamports.val)
    (hxl_rent : xmatch_rent_floor.val + m.stake_lamports.val ≤ xmatch_lamports.val) :
    ∃ plan, plan_refund_xmatch m pool RefundKindCore.Timeout now
      pool_lamports pool_rent_floor xmatch_lamports xmatch_rent_floor =
      ok (core.result.Result.Ok plan) := by
  have hop : ∃ oa : Std.I128, compute_refund_timeout_opens_at m.match_deadline
      pool.max_claim_window_secs pool.skew_margin_secs m.claim_window_end =
      ok (core.result.Result.Ok oa) ∧
      oa.val = max (m.match_deadline.val + 8 * (pool.max_claim_window_secs.val : ℤ) +
                    2 * (pool.skew_margin_secs.val : ℤ))
                   (m.claim_window_end.val + 2 * (pool.skew_margin_secs.val : ℤ)) := by
    unfold compute_refund_timeout_opens_at
    have h2 : (2#i128 : Std.I128).val = 2 := by decide
    have h8 : (MAX_CLAIM_WINDOW_MULTIPLIER : Std.U32).val = 8 := by
      unfold MAX_CLAIM_WINDOW_MULTIPLIER; decide
    have hsk := u32_val_lt pool.skew_margin_secs
    have hmw := u32_val_lt pool.max_claim_window_secs
    obtain ⟨sm, hsm_eq, hsm_val⟩ := i128_checked_mul_some (a := 2#i128)
      (b := UScalar.hcast .I128 pool.skew_margin_secs)
      (by rw [h2, u32_hcast_i128_val]; omega)
      (by rw [h2, u32_hcast_i128_val]; omega)
    rw [h2, u32_hcast_i128_val] at hsm_val
    obtain ⟨ws, hws_eq, hws_val⟩ := i128_checked_mul_some
      (a := UScalar.hcast .I128 MAX_CLAIM_WINDOW_MULTIPLIER)
      (b := UScalar.hcast .I128 pool.max_claim_window_secs)
      (by rw [u32_hcast_i128_val, u32_hcast_i128_val, h8]; omega)
      (by rw [u32_hcast_i128_val, u32_hcast_i128_val, h8]; omega)
    rw [u32_hcast_i128_val, u32_hcast_i128_val, h8] at hws_val
    obtain ⟨pm, hpm_eq, hpm_val⟩ := i128_checked_add_some
      (a := IScalar.cast .I128 m.match_deadline) (b := ws)
      (by rw [i64_cast_i128_val]; omega)
      (by rw [i64_cast_i128_val]; omega)
    rw [i64_cast_i128_val] at hpm_val
    obtain ⟨po, hpo_eq, hpo_val⟩ := i128_checked_add_some (a := pm) (b := sm) (by omega) (by omega)
    obtain ⟨so, hso_eq, hso_val⟩ := i128_checked_add_some
      (a := IScalar.cast .I128 m.claim_window_end) (b := sm)
      (by rw [i64_cast_i128_val]; omega)
      (by rw [i64_cast_i128_val]; omega)
    rw [i64_cast_i128_val] at hso_val
    simp only [lift, bind_ok, hsm_eq, hws_eq, hpm_eq, hpo_eq, hso_eq,
      core.option.Option.ok_or, core.result.Result.Insts.CoreOpsTry.branch]
    by_cases hge : po >= so
    · simp only [hge, ↓reduceIte]
      have : so.val ≤ po.val := by simpa [ge_iff_le, IScalar.le_equiv] using hge
      exact ⟨po, rfl, by omega⟩
    · simp only [hge, ↓reduceIte]
      have : po.val < so.val := by
        have h1 : ¬ (so.val ≤ po.val) := by simpa [ge_iff_le, IScalar.le_equiv] using hge
        omega
      exact ⟨so, rfl, by omega⟩
  obtain ⟨oa, hoa_eq, hoa_val⟩ := hop
  obtain ⟨nl, hnl_eq, _⟩ := u64_checked_sub_some htr_le_lock
  obtain ⟨nf, hnf_eq, _⟩ := u64_checked_add_some hfree_cap
  have hnotle : ¬ (IScalar.cast .I128 now <= oa) := by
    simp only [IScalar.le_equiv, i64_cast_i128_val]; omega
  have hpl_notlt : ¬ (pool_lamports < pool_rent_floor) := by
    simp only [UScalar.lt_equiv]; omega
  have hxl_notlt : ¬ (core.num.U64.saturating_sub xmatch_lamports m.stake_lamports < xmatch_rent_floor) := by
    simp only [UScalar.lt_equiv, u64_saturating_sub_val]; omega
  unfold plan_refund_xmatch
  rw [hst]
  simp only [↓reduceIte, hoa_eq, core.result.Result.Insts.CoreOpsTry.branch, lift, bind_ok,
    hnotle, hpl_notlt, hxl_notlt, hnl_eq, hnf_eq, core.option.Option.ok_or]
  exact ⟨_, rfl⟩

/-! ## 3. Machine-Checked Patch Regression Guards (Bug #1A, Bug #1B, Attack 1C', Bug #2A, Bug #2B) -/

/-- Concrete matched `Locked` leg builder for Bug #1 / Attack 1C' regression proofs
    (`stake = 50M, tranche = 50M, F = 1000, D = 2000, W = 3600, claim_window_end = 30800`). -/
def bugDemoMatch (is_p1 : Bool) : CoreXMatch :=
  { flags := if is_p1 then PLAYER_IS_P1_MASK else 0#u8
    stake_lamports := 50000000#u64
    tranche_lamports := 50000000#u64
    fund_deadline := 1000#i64
    match_deadline := 2000#i64
    locked_at := 500#i64
    claim_window_end := 30800#i64
    claim_window_secs := 3600#u32
    best_step_count := 0#u8
    best_outcome_kind := 0#u8
    local_equivocated := false
    counter_equivocated := false
    status := XMatchStatusCore.Locked }

/-- Concrete pool with `450M` free + `50M` locked (`total = 500M`, `W_max = 3600`, `skew = 900`). -/
def bugDemoPool : CoreXPool :=
  { free_lamports := 450000000#u64
    locked_lamports := 50000000#u64
    max_tranche_lamports := 100000000#u64
    max_claim_window_secs := 3600#u32
    skew_margin_secs := 900#u32 }

/-- Helper checkpoint: step 1 (`P1` committed first → `TimeoutP1Wins`, `WinAll` on Leg A / `LoseAll` on Leg B). -/
def demoCp1P1Wins : CoreCheckpoint :=
  { step_count := 1#u8, p1_guess := 255#u8, p2_guess := 255#u8,
    first_committer := 1#u8, matchup_type := 255#u8 }

/-- Helper checkpoint: terminal step 4 homogeneous both-correct (`HomogBothCorrect` = `KeepStake`). -/
def demoCp4HomogBoth : CoreCheckpoint :=
  { step_count := 4#u8, p1_guess := 0#u8, p2_guess := 0#u8,
    first_committer := 1#u8, matchup_type := 0#u8 }

/-- Helper checkpoint: terminal step 4 heterogeneous P1 wins (`HeteroP1Wins`, `WinAll` on Leg A / `LoseAll` on Leg B). -/
def demoCp4HeteroP1Wins : CoreCheckpoint :=
  { step_count := 4#u8, p1_guess := 1#u8, p2_guess := 0#u8,
    first_committer := 1#u8, matchup_type := 1#u8 }

/-- Helper `Funded` match for lock-phase Bug #2 regression proofs (`F = 10000, D = 20000, stake = 50M`). -/
def bugDemoFunded (is_p1 : Bool) : CoreXMatch :=
  { flags := if is_p1 then PLAYER_IS_P1_MASK else 0#u8
    stake_lamports := 50000000#u64
    tranche_lamports := 0#u64
    fund_deadline := 10000#i64
    match_deadline := 20000#i64
    locked_at := 0#i64
    claim_window_end := 0#i64
    claim_window_secs := 0#u32
    best_step_count := 0#u8
    best_outcome_kind := 0#u8
    local_equivocated := false
    counter_equivocated := false
    status := XMatchStatusCore.Funded }

/-- Helper fresh pool for lock-phase Bug #2 regression proofs (`500M` free, `0` locked). -/
def bugDemoFreshPool (skew : Std.U32) : CoreXPool :=
  { free_lamports := 500000000#u64
    locked_lamports := 0#u64
    max_tranche_lamports := 100000000#u64
    max_claim_window_secs := 3600#u32
    skew_margin_secs := skew }

/-- Helper saturated 24h daily window (`locked_in_window = daily_tranche_cap = 100M`). -/
def bugDemoSaturatedDailyWindow : DailyTrancheWindow :=
  { daily_tranche_cap := 100000000#u64
    window_start := 5000#i64
    locked_in_window := 100000000#u64
    window_secs := 86400#i64 }

/-- **✅ REGRESSION GUARD #1A (Bug #1A Closed):**
    Patched `plan_settle_xmatch` rejects ALL non-`LoseAll` settlements past `D + 6*W = 23600`
    (including the old Bug #1A exploit timestamp `D + 7*W = 27200`) with `Err DeadlinePassed`,
    while keeping `LoseAll` reimbursement (`HeteroP1Wins` on Leg B) open past `D + 6*W`! -/
theorem bug1a_fix_rejects_nonlose_settle_past_6W :
    let mB := bugDemoMatch false
    let pB := bugDemoPool
    let pl : Std.U64 := 502000000#u64
    let xl : Std.U64 := 52000000#u64
    let rf : Std.U64 := 2000000#u64
    (∀ now : Std.I64, 23600 < now.val →
      plan_settle_xmatch mB pB 0#u8 4#u8 now 5000#u16 false pl rf xl rf =
        ok (core.result.Result.Err XChainCoreError.DeadlinePassed)) ∧
    (∃ planLose, plan_settle_xmatch mB pB (outcomeCode XOutcomeCore.HeteroP1Wins) 4#u8
      27200#i64 5000#u16 false pl rf xl rf = ok (core.result.Result.Ok planLose)) := by
  dsimp only
  have h50 : (50000000#u64 : Std.U64).val = 50000000 := by decide
  have h450 : (450000000#u64 : Std.U64).val = 450000000 := by decide
  have h502 : (502000000#u64 : Std.U64).val = 502000000 := by decide
  have h52 : (52000000#u64 : Std.U64).val = 52000000 := by decide
  have h2m : (2000000#u64 : Std.U64).val = 2000000 := by decide
  have h2k : (2000#i64 : Std.I64).val = 2000 := by decide
  have h308 : (30800#i64 : Std.I64).val = 30800 := by decide
  have h36 : (3600#u32 : Std.U32).val = 3600 := by decide
  refine ⟨?_, ?_⟩
  · intro now hgt
    exact plan_settle_xmatch_nonlose_deadline_passed (bugDemoMatch false) bugDemoPool
      XOutcomeCore.HomogBothCorrect 4#u8 now 5000#u16 false 502000000#u64 2000000#u64
      52000000#u64 2000000#u64 (by simp [bugDemoMatch, isActiveLockedStatus]) rfl
      (Or.inl (by unfold TERMINAL_STEP_COUNT; rfl)) (by simp [isLoseAllBool])
      (by dsimp [bugDemoMatch]; omega) (by dsimp [bugDemoMatch]; omega)
      (by dsimp [bugDemoMatch]; omega) (by dsimp [bugDemoMatch]; omega)
  · exact plan_settle_xmatch_loseall_ok (bugDemoMatch false) bugDemoPool
      XOutcomeCore.HeteroP1Wins 4#u8 27200#i64 5000#u16 false 502000000#u64 2000000#u64
      52000000#u64 2000000#u64 (by simp [bugDemoMatch, isActiveLockedStatus])
      (Or.inl (by unfold TERMINAL_STEP_COUNT; rfl)) (by simp [bugDemoMatch, bitIsP1, isLoseAllBool])
      (by dsimp [bugDemoMatch]; omega) (by decide) (by decide)
      (by dsimp [bugDemoMatch, bugDemoPool]; omega)
      (by dsimp [bugDemoMatch, bugDemoPool]; omega)
      (by dsimp [bugDemoMatch]; omega) (by dsimp [bugDemoMatch]; omega)

/-- **✅ REGRESSION GUARD #1B (Zero-Equivocation Bug #1B Closed):**
    After Leg A opens `cp_1` (`WinAll`) and watchtower mirrors `cp_1` (`LoseAll`) onto Leg B
    at `D + 2*W`, patched `plan_settle_xmatch(HomogBothCorrect)` on Leg B returns
    `Err DeadlinePassed` for EVERY `now > D + 6*W = 23600` (including the old `D + 7*W = 27200`
    exploit timestamp)! -/
theorem bug1b_fix_rejects_zero_equiv_settle_override_past_6W :
    let mB := bugDemoMatch false
    let pB := bugDemoPool
    let pl : Std.U64 := 502000000#u64
    let xl : Std.U64 := 52000000#u64
    let rf : Std.U64 := 2000000#u64
    ∃ mB1,
      plan_open_xclaim mB pB demoCp1P1Wins 9201#i64 = ok (core.result.Result.Ok mB1) ∧
      ∀ now : Std.I64, 23600 < now.val →
        plan_settle_xmatch mB1 pB 0#u8 4#u8 now 5000#u16 false pl rf xl rf =
          ok (core.result.Result.Err XChainCoreError.DeadlinePassed) := by
  dsimp only
  obtain ⟨mB1, hmB1, hmB1_st, _, _⟩ := plan_open_xclaim_ok_fresh (bugDemoMatch false) bugDemoPool
    demoCp1P1Wins 9201#i64 rfl rfl (by decide) (by decide) (by decide) (by decide)
    (Or.inr ⟨by simp [demoCp1P1Wins, deriveClaimPure, bugDemoMatch, bitIsP1, isLoseAllBool], by decide⟩)
  have hmB1_sp := ok_val_of_res_spec (plan_open_xclaim_spec (bugDemoMatch false) bugDemoPool demoCp1P1Wins 9201#i64) hmB1
  have hmB1_leq : mB1.local_equivocated = false := hmB1_sp.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.1
  have hmB1_md : mB1.match_deadline = 2000#i64 := hmB1_sp.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.1
  have hmB1_cwe : mB1.claim_window_end = 30800#i64 := hmB1_sp.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.1
  have hmB1_cws : mB1.claim_window_secs = 3600#u32 := hmB1_sp.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.1
  have h2k : (2000#i64 : Std.I64).val = 2000 := by decide
  have h308 : (30800#i64 : Std.I64).val = 30800 := by decide
  have h36 : (3600#u32 : Std.U32).val = 3600 := by decide
  refine ⟨mB1, hmB1, fun now hgt => ?_⟩
  exact plan_settle_xmatch_nonlose_deadline_passed mB1 bugDemoPool XOutcomeCore.HomogBothCorrect 4#u8
    now 5000#u16 false 502000000#u64 2000000#u64 52000000#u64 2000000#u64
    (by simp [isActiveLockedStatus, hmB1_st]) hmB1_leq (Or.inl (by unfold TERMINAL_STEP_COUNT; rfl))
    (by simp [isLoseAllBool]) (by rw [hmB1_cwe, hmB1_md, hmB1_cws]; omega)
    (by rw [hmB1_md]; omega) (by rw [hmB1_md, hmB1_cws]; omega)
    (by rw [hmB1_md, hmB1_cws]; omega)

/-- **✅ REGRESSION GUARD #1C' (Second-Order Attack 1C' Closed via `plan_downgrade_xclaim_with_cert`):**
    Even when Leg B settles `HomogBothCorrect` (`KeepStake`) at the exact cutoff `t_B = D + 6*W = 23600`
    AND Leg A submits `plan_counter_equivocation` (`best_step = 255, WinAll`) at `t_A = D + 7*W = 27200`:
    1. Watchtower calls `plan_downgrade_xclaim_with_cert` on Leg A (deadline-free!) → **`Ok mA2`**
       with `status = Claiming`, `best_outcome_kind = HomogBothCorrect` (`!WinAll`), `best_step = 255`;
    2. `mA2` stays non-terminal (so `plan_local_equivocation` remains open!) and blocks all supersedes;
    3. At `t_A = D + 8*W + 1 = 30801`, `plan_settle_xclaim mA2` pays ONLY `50M` (`stakeA`),
       preserving **100% of combined operator pool float (0 tranche drained!)**! -/
theorem attack1c_fix_downgrades_claiming_winall_past_6W :
    let mA := bugDemoMatch true
    let mB := bugDemoMatch false
    let pA := bugDemoPool
    let pB := bugDemoPool
    let pl : Std.U64 := 502000000#u64
    let xl : Std.U64 := 52000000#u64
    let rf : Std.U64 := 2000000#u64
    ∃ planB mA1 mA2 planA,
      plan_settle_xmatch mB pB 0#u8 4#u8 23600#i64 5000#u16 false pl rf xl rf =
        ok (core.result.Result.Ok planB) ∧
      plan_counter_equivocation mA 1#u8 1#u8 true 27200#i64 =
        ok (core.result.Result.Ok mA1) ∧
      plan_downgrade_xclaim_with_cert mA1 0#u8 4#u8 =
        ok (core.result.Result.Ok mA2) ∧
      mA2.status = XMatchStatusCore.Claiming ∧
      mA2.best_step_count = EQUIVOCATION_FINAL_STEP ∧
      plan_settle_xclaim mA2 pA 30801#i64 5000#u16 false pl rf xl rf =
        ok (core.result.Result.Ok planA) ∧
      planA.split.to_player.val + planB.split.to_player.val =
        mA.stake_lamports.val + mB.stake_lamports.val ∧
      (planA.pool.free_lamports.val + planA.pool.locked_lamports.val) +
        (planB.pool.free_lamports.val + planB.pool.locked_lamports.val) =
        (pA.free_lamports.val + pA.locked_lamports.val) +
        (pB.free_lamports.val + pB.locked_lamports.val) := by
  dsimp only
  have h50 : (50000000#u64 : Std.U64).val = 50000000 := by decide
  have h450 : (450000000#u64 : Std.U64).val = 450000000 := by decide
  have h502 : (502000000#u64 : Std.U64).val = 502000000 := by decide
  have h52 : (52000000#u64 : Std.U64).val = 52000000 := by decide
  have h2m : (2000000#u64 : Std.U64).val = 2000000 := by decide
  have h2k : (2000#i64 : Std.I64).val = 2000 := by decide
  have h236 : (23600#i64 : Std.I64).val = 23600 := by decide
  have h272 : (27200#i64 : Std.I64).val = 27200 := by decide
  have h308 : (30800#i64 : Std.I64).val = 30800 := by decide
  have h3081 : (30801#i64 : Std.I64).val = 30801 := by decide
  have h36 : (3600#u32 : Std.U32).val = 3600 := by decide
  obtain ⟨planB, hplanB, hplanB_ex⟩ := plan_settle_xmatch_nonlose_ok_fresh
    (bugDemoMatch false) bugDemoPool XOutcomeCore.HomogBothCorrect 4#u8 23600#i64
    5000#u16 false 502000000#u64 2000000#u64 52000000#u64 2000000#u64
    (by simp [bugDemoMatch, isActiveLockedStatus]) rfl (Or.inl (by unfold TERMINAL_STEP_COUNT; rfl))
    (by simp [isLoseAllBool]) (by dsimp [bugDemoMatch]; omega)
    (by dsimp [bugDemoMatch]; omega) (by dsimp [bugDemoMatch]; omega)
    (by dsimp [bugDemoMatch]; omega) (by dsimp [bugDemoMatch]; omega)
    (by decide) (by decide) (by dsimp [bugDemoMatch, bugDemoPool]; omega)
    (by dsimp [bugDemoMatch, bugDemoPool]; omega)
    (by dsimp [bugDemoMatch]; omega) (by dsimp [bugDemoMatch]; omega)
  obtain ⟨mA1, hmA1, hmA1_st, hmA1_ceq, hmA1_leq, _, _⟩ :=
    plan_counter_equivocation_ok_fresh (bugDemoMatch true) 1#u8 27200#i64
      (by simp [bugDemoMatch, isActiveLockedStatus]) rfl (by decide)
      (by dsimp [bugDemoMatch]; omega) (by dsimp [bugDemoMatch]; omega)
      (by dsimp [bugDemoMatch]; omega) (by dsimp [bugDemoMatch]; omega)
  have hmA1_sp := ok_val_of_res_spec (plan_counter_equivocation_spec (bugDemoMatch true) 1#u8 1#u8 true 27200#i64) hmA1
  have hmA1_p1 : bitIsP1 mA1.flags = true := by
    rw [hmA1_sp.2.2.2.2.2.2.2.2.2.2.2.2.2.2.1]; simp [bugDemoMatch, bitIsP1, PLAYER_IS_P1_MASK]
  have hmA1_bs : mA1.best_step_count = EQUIVOCATION_FINAL_STEP := hmA1_sp.2.2.2.2.2.2.2.2.2.1
  have hmA1_bo_ok : outcome_from_u8 mA1.best_outcome_kind = ok (some XOutcomeCore.TimeoutP1Wins) := by
    have h1 := hmA1_sp.2.2.2.2.2.2.2.2.2.2.2.1
    have hp1_orig : bitIsP1 PLAYER_IS_P1_MASK = true := by simp [bitIsP1, PLAYER_IS_P1_MASK]
    simpa [bugDemoMatch, equivOutcome, hp1_orig] using h1
  obtain ⟨mA2, hmA2, hmA2_st, _, hmA2_bo_ok, _, hmA2_leq, hmA2_ceq, hmA2_fl⟩ :=
    plan_downgrade_xclaim_with_cert_ok mA1 XOutcomeCore.HomogBothCorrect XOutcomeCore.TimeoutP1Wins 4#u8
      hmA1_st (by simpa [bugDemoMatch] using hmA1_leq) (Or.inl (by unfold TERMINAL_STEP_COUNT; rfl))
      hmA1_bo_ok (by rw [hmA1_p1]; decide) (by rw [hmA1_p1]; decide) (by rw [hmA1_p1]; decide)
  have hmA2_sp := ok_val_of_res_spec (plan_downgrade_xclaim_with_cert_spec mA1 0#u8 4#u8) hmA2
  obtain ⟨_, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _,
    hmA1_st_eq, hmA1_tr_eq, _, _, _, hmA1_cwe_eq, _⟩ := hmA1_sp
  obtain ⟨_, _, _, _, _, hmA2_ge4, _, _,
    hmA2_st_eq, hmA2_tr_eq, _, _, _, hmA2_cwe_eq, _, _, _⟩ := hmA2_sp
  have hmA2_bs : mA2.best_step_count = EQUIVOCATION_FINAL_STEP := by
    have hge4 : 4 ≤ mA1.best_step_count.val := by
      rw [hmA1_bs]; unfold EQUIVOCATION_FINAL_STEP; decide
    rw [hmA2_ge4 hge4, hmA1_bs]
  have hmA2_st_val : mA2.stake_lamports = 50000000#u64 := by
    rw [hmA2_st_eq, hmA1_st_eq]; rfl
  have hmA2_tr_val : mA2.tranche_lamports = 50000000#u64 := by
    rw [hmA2_tr_eq, hmA1_tr_eq]; rfl
  have hmA2_cwe : mA2.claim_window_end = 30800#i64 := by
    rw [hmA2_cwe_eq, hmA1_cwe_eq]; rfl
  have hmA2_p1 : bitIsP1 mA2.flags = true := by rw [hmA2_fl, hmA1_p1]
  obtain ⟨planA, hplanA_ex⟩ := plan_execute_settlement_ok
    { mA2 with status := XMatchStatusCore.ClaimSettled } bugDemoPool XOutcomeCore.HomogBothCorrect
    5000#u16 false 502000000#u64 2000000#u64 52000000#u64 2000000#u64
    (by rw [hmA2_st_val]; omega) (by decide) (by decide)
    (by rw [hmA2_tr_val]; dsimp [bugDemoPool]; omega)
    (by rw [hmA2_tr_val, hmA2_st_val]; dsimp [bugDemoPool]; omega)
    (by rw [hmA2_tr_val]; omega) (by rw [hmA2_st_val]; omega)
  have hplanA : plan_settle_xclaim mA2 bugDemoPool 30801#i64 5000#u16 false
      502000000#u64 2000000#u64 52000000#u64 2000000#u64 = ok (core.result.Result.Ok planA) := by
    unfold plan_settle_xclaim
    have hnotle : ¬ (30801#i64 <= mA2.claim_window_end) := by
      rw [hmA2_cwe]; simp only [IScalar.le_equiv]; omega
    rw [hmA2_st, hmA2_leq, hmA2_ceq, hmA1_ceq]
    simp only [↓reduceIte, Bool.false_eq_true, bind_ok, hnotle, hmA2_bo_ok,
      core.option.Option.ok_or, core.result.Result.Insts.CoreOpsTry.branch]
    have hmeq : ({ mA2 with local_equivocated := false, counter_equivocated := true, status := XMatchStatusCore.ClaimSettled }) =
        { mA2 with status := XMatchStatusCore.ClaimSettled } := by cases mA2; simp_all
    rw [hmeq, hplanA_ex]
  have hA_spec := ok_val_of_res_spec (plan_settle_xclaim_spec mA2 bugDemoPool 30801#i64
    5000#u16 false 502000000#u64 2000000#u64 52000000#u64 2000000#u64) hplanA
  have hB_spec := ok_val_of_res_spec (plan_settle_xmatch_spec (bugDemoMatch false) bugDemoPool
    0#u8 4#u8 23600#i64 5000#u16 false 502000000#u64 2000000#u64 52000000#u64 2000000#u64) hplanB
  have hspA := ok_val_of_res_spec (plan_execute_settlement_split_spec
    { mA2 with status := XMatchStatusCore.ClaimSettled } bugDemoPool XOutcomeCore.HomogBothCorrect
    5000#u16 false 502000000#u64 2000000#u64 52000000#u64 2000000#u64) hplanA_ex
  have hspB := ok_val_of_res_spec (plan_execute_settlement_split_spec
    { bugDemoMatch false with status := XMatchStatusCore.Settled } bugDemoPool XOutcomeCore.HomogBothCorrect
    5000#u16 false 502000000#u64 2000000#u64 52000000#u64 2000000#u64) hplanB_ex
  have hbitB : bitIsP1 (bugDemoMatch false).flags = false := by simp [bugDemoMatch, bitIsP1]
  dsimp only at hspA hspB
  rw [hmA2_p1, hmA2_st_val, hmA2_tr_val] at hspA
  rw [hbitB] at hspB
  obtain ⟨hpayA_tp, _, _, hpayA_reim, hpayA_rel⟩ := compute_xleg_payoff_homog_both_correct true
    50000000#u64 50000000#u64 5000#u16 hspA
  obtain ⟨hpayB_tp, _, _, hpayB_reim, hpayB_rel⟩ := compute_xleg_payoff_homog_both_correct false
    50000000#u64 50000000#u64 5000#u16 hspB
  rcases hA_spec.2.2.2 with ⟨_, _, _, hAlock, hAfree, _, _, _, _, _, _, _, _, _, _, _, _, _⟩
  rcases hB_spec.2.2.2.2 with ⟨_, _, _, hBlock, hBfree, _, _, _, _, _, _, _, _, _, _, _, _, _⟩
  refine ⟨planB, mA1, mA2, planA, hplanB, hmA1, hmA2, hmA2_st, hmA2_bs, hplanA, ?_, ?_⟩
  · rw [hpayA_tp, hpayB_tp]; rfl
  · have h0 : (0#u64 : Std.U64).val = 0 := by decide
    rw [hAlock, hAfree, hBlock, hBfree, hpayA_reim, hpayA_rel, hpayB_reim, hpayB_rel, hmA2_tr_val]
    dsimp only [bugDemoMatch, bugDemoPool]
    omega

/-- **✅ REGRESSION GUARD #2A (Bug #2A Closed — Lock-Phase `F - W` Cutoff & UTC Skew Separation):**
    1. At the old Bug #2A exploit timestamp `t_A = F - 2*S = 8200` (`W = 3600, F = 10000`),
       non-operator `plan_lock_tranche(..., is_operator := false)` now returns `Err DeadlinePassed`!
    2. For EVERY `t_A` where a non-operator lock succeeds (`t_A ≤ F - W`), under ANY
       `AsyncClockModel S` with `C + Δ_relay + 2*S ≤ W`, operator `plan_lock_tranche` on Leg B
       lands at `t_B ≤ F` (strictly inside the fund deadline!), preventing the `NoCert` refund split-brain! -/
theorem bug2a_fix_rejects_nonop_lock_in_W_window_and_guarantees_mirror :
    let mA0 := bugDemoFunded true
    let p0 := bugDemoFreshPool 900#u32
    (∀ now : Std.I64, 6400 < now.val →
      ∀ plan, plan_lock_tranche mA0 p0 none 50000000#u64 3600#u32 6400#u64 600#u32 now false ≠
        ok (core.result.Result.Ok plan)) ∧
    (∀ (S W Δ C : ℕ) (cm : AsyncClockModel S) (τ₁ τ₂ : ℤ)
       (mA : CoreXMatch) (pA : CoreXPool) (dw : Option DailyTrancheWindow)
       (tr : Std.U64) (cw : Std.U32) (qts : Std.U64) (qage : Std.U32) (tA : Std.I64) (planA : LockTranchePlan),
      cw.val = W → pA.skew_margin_secs.val = S →
      C + Δ + 2 * S ≤ W →
      tA.val = cm.clockA τ₁ →
      τ₂ ≤ τ₁ + (Δ : ℤ) + (C : ℤ) →
      plan_lock_tranche mA pA dw tr cw qts qage tA false = ok (core.result.Result.Ok planA) →
      cm.clockB τ₂ ≤ mA.fund_deadline.val) := by
  dsimp only
  refine ⟨?_, ?_⟩
  · intro now hgt plan hok
    have hsp := ok_val_of_res_spec (plan_lock_tranche_spec _ _ _ _ _ _ _ now false) hok
    have hlim := (hsp.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.1 rfl).1
    have h10k : (10000#i64 : Std.I64).val = 10000 := by decide
    have h36 : (3600#u32 : Std.U32).val = 3600 := by decide
    dsimp only [bugDemoFunded] at hlim
    omega
  · intro S W Δ C cm τ₁ τ₂ mA pA dw tr cw qts qage tA planA hcw _ hthr htA hdel hok
    have hsp := ok_val_of_res_spec (plan_lock_tranche_spec _ _ _ _ _ _ _ tA false) hok
    have hlim := (hsp.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.1 rfl).1
    have hcross := async_clock_cross_delay_AB cm hdel
    omega

/-- **✅ REGRESSION GUARD #2B (Bug #2B Closed — Operator Daily-Cap Bypass Across Full `W` Window):**
    With saturated 24h `dwB` (`locked_in_window = daily_tranche_cap = 100M`), patched
    `plan_lock_tranche(..., is_operator := true)` on Leg B now SUCCEEDS across the ENTIRE
    width-`W` exclusive mirror window `(F - W, F] = (6400, 10000]` — including at `t_B = 9880`
    (previously blocked under the old `2*S` cutoff!) and at `t_B = 6401`! -/
theorem bug2b_fix_operator_daily_cap_bypass_full_W_window :
    let mB0 := bugDemoFunded false
    let pB := bugDemoFreshPool 60#u32
    let dwB := bugDemoSaturatedDailyWindow
    (∀ now : Std.I64, 6400 < now.val → now.val ≤ 10000 →
      ∃ plan, plan_lock_tranche mB0 pB (some dwB) 50000000#u64 3600#u32 5000#u64 600#u32 now true =
        ok (core.result.Result.Ok plan)) := by
  dsimp only
  intro now hlo hhi
  have h10k : (10000#i64 : Std.I64).val = 10000 := by decide
  have h20k : (20000#i64 : Std.I64).val = 20000 := by decide
  have h36 : (3600#u32 : Std.U32).val = 3600 := by decide
  have h2s_u32 : U32.checked_mul 60#u32 2#u32 = some 120#u32 := by
    have hsp := U32.checked_mul_bv_spec 60#u32 2#u32
    have hmax : U32.max = 2 ^ 32 - 1 := by simp [U32.max, U32.numBits]
    cases hc : U32.checked_mul 60#u32 2#u32 with
    | none => rw [hc] at hsp; simp [hmax] at hsp
    | some z =>
      rw [hc] at hsp; congr 1
      have hz : z.val = (60#u32 : Std.U32).val * (2#u32 : Std.U32).val := hsp.2.1
      have h60 : (60#u32 : Std.U32).val = 60 := by decide
      have h2 : (2#u32 : Std.U32).val = 2 := by decide
      have h120 : (120#u32 : Std.U32).val = 120 := by decide
      rw [h60, h2] at hz
      exact UScalar.eq_of_val_eq (by omega)
  obtain ⟨vlim, hvlim_eq, hvlim_val⟩ := i64_checked_add_some (a := now)
    (b := UScalar.hcast .I64 3600#u32)
    (by rw [u32_hcast_i64_val]; omega) (by rw [u32_hcast_i64_val]; omega)
  rw [u32_hcast_i64_val] at hvlim_val
  have hgt_lim : vlim > 10000#i64 := by simp only [gt_iff_lt, IScalar.lt_equiv]; omega
  have hnotgt_fd : ¬ (now > 10000#i64) := by simp only [gt_iff_lt, IScalar.lt_equiv]; omega
  have hnotge_md : ¬ (now >= 20000#i64) := by simp only [ge_iff_le, IScalar.le_equiv]; omega
  have hroll_op : ∃ w', plan_daily_tranche_rollover_operator bugDemoSaturatedDailyWindow 50000000#u64 now =
      ok (core.result.Result.Ok w') := by
    have hnotle : ¬ (86400#i64 <= 0#i64) := by decide
    obtain ⟨wend, hwend_eq, _⟩ := i64_checked_add_some (a := 5000#i64) (b := 86400#i64)
      (by decide) (by decide)
    unfold plan_daily_tranche_rollover_operator bugDemoSaturatedDailyWindow
    simp only [hnotle, ↓reduceIte, lift, bind_ok, hwend_eq, core.option.Option.ok_or,
      core.result.Result.Insts.CoreOpsTry.branch]
    by_cases hge : now >= wend
    · simp only [hge, ↓reduceIte, bind_ok]; exact ⟨_, rfl⟩
    · simp only [hge, ↓reduceIte, bind_ok]; exact ⟨_, rfl⟩
  obtain ⟨w', hw'⟩ := hroll_op
  have hcwe : ∃ ce, claim_window_end 20000#i64 3600#u32 3600#u32 = ok (core.result.Result.Ok ce) := by
    unfold claim_window_end
    have h8 : (MAX_CLAIM_WINDOW_MULTIPLIER : Std.U32).val = 8 := by
      unfold MAX_CLAIM_WINDOW_MULTIPLIER; decide
    obtain ⟨sp, hsp_eq, hsp_val⟩ := i64_checked_mul_some
      (a := UScalar.hcast .I64 MAX_CLAIM_WINDOW_MULTIPLIER) (b := UScalar.hcast .I64 3600#u32)
      (by rw [u32_hcast_i64_val, u32_hcast_i64_val, h8]; decide)
      (by rw [u32_hcast_i64_val, u32_hcast_i64_val, h8]; decide)
    rw [u32_hcast_i64_val, u32_hcast_i64_val, h8] at hsp_val
    obtain ⟨ce, hce_eq, _⟩ := i64_checked_add_some (a := 20000#i64) (b := sp)
      (by omega) (by omega)
    exact ⟨ce, by simp only [show ¬ (3600#u32 > 3600#u32) by decide, ↓reduceIte, lift, bind_ok,
      hsp_eq, hce_eq, core.option.Option.ok_or, core.result.Result.Insts.CoreOpsTry.branch]⟩
  obtain ⟨ce, hce⟩ := hcwe
  obtain ⟨nf, hnf_eq, _⟩ := u64_checked_sub_some (a := 500000000#u64) (b := 50000000#u64) (by decide)
  obtain ⟨nl, hnl_eq, _⟩ := u64_checked_add_some (a := 0#u64) (b := 50000000#u64) (by decide)
  unfold plan_lock_tranche
  rw [can_lock_xtranche_spec]
  dsimp only [bugDemoFunded, bugDemoFreshPool]
  simp only [bind_ok, ↓reduceIte, show ¬ (10000#i64 < 0#i64) by decide, lift, h2s_u32,
    core.option.Option.ok_or, core.result.Result.Insts.CoreOpsTry.branch,
    show ¬ (3600#u32 <= 120#u32) by decide, show ¬ (3600#u32 > 3600#u32) by decide,
    hvlim_eq, hnotgt_fd, hnotge_md, show (50000000#u64 : Std.U64) ≠ 0#u64 by decide,
    show ¬ (50000000#u64 > 100000000#u64) by decide,
    show (50000000#u64 <= 500000000#u64) by decide,
    hgt_lim, hw', hce, hnf_eq, hnl_eq]
  exact ⟨_, rfl⟩

/-! ## 3B. Explicit Solana (`XchainCore`) ↔ EVM (`CrossChainGame.sol`) Guard-Parity Audit -/

/-- Exact patched EVM `CrossChainGame.sol` deadline helpers. -/
def evmStepDeadline (D : ℤ) (W : ℕ) (k : ℕ) : ℤ := D + ((k : ℤ) + 1) * (W : ℤ)
def evmLateMirrorOpenDeadline (D : ℤ) (W : ℕ) (k : ℕ) : ℤ :=
  min (D + ((k : ℤ) + 2) * (W : ℤ)) (D + 6 * (W : ℤ))
def evmDisputeCloseDeadline (D : ℤ) (W : ℕ) (cwe : ℤ) : ℤ :=
  min (cwe - (W : ℤ)) (D + 7 * (W : ℤ))
def evmRebuttalCloseDeadline (D : ℤ) (W : ℕ) (cwe : ℤ) : ℤ :=
  min (evmDisputeCloseDeadline D W cwe - (W : ℤ)) (D + 6 * (W : ℤ))
def evmTimeoutOpensAt (D : ℤ) (maxW S : ℕ) (cwe : ℤ) : ℤ :=
  max (D + 8 * (maxW : ℤ) + 2 * (S : ℤ)) (cwe + 2 * (S : ℤ))

/-- Exact patched EVM `CrossChainGame.sol` guard predicates (`settle`, post-rebuttal downgrade,
    `openClaim`, `supersedeClaim`, `submitEquivocationProof`, `proveLocalEquivocation`,
    `settleClaim`, `refundTimeout`). -/
def evmCanSettle (st : XMatchStatusCore) (localEq : Bool) (isLoseAll : Bool)
    (D : ℤ) (W : ℕ) (cwe now : ℤ) : Prop :=
  isActiveLockedStatus st = true ∧
  (localEq = false ∨ isLoseAll = true) ∧
  (isLoseAll = true ∨ now ≤ evmRebuttalCloseDeadline D W cwe)

def evmCanDowngradeClaim (st : XMatchStatusCore) (localEq : Bool)
    (prevWinAll newWinAll newLoseAll : Bool) : Prop :=
  st = XMatchStatusCore.Claiming ∧ localEq = false ∧
  prevWinAll = true ∧ newWinAll = false ∧ newLoseAll = false

def evmCanOpenClaim (st : XMatchStatusCore) (localEq : Bool) (k : ℕ)
    (isLoseAll : Bool) (D : ℤ) (W maxW S : ℕ) (cwe now : ℤ) : Prop :=
  st = XMatchStatusCore.Locked ∧ localEq = false ∧ k ≤ 4 ∧
  now ≤ evmTimeoutOpensAt D maxW S cwe ∧
  (now ≤ evmStepDeadline D W k ∨
    (isLoseAll = true ∧ now ≤ min (evmLateMirrorOpenDeadline D W k) (evmDisputeCloseDeadline D W cwe)))

def evmCanSupersedeClaim (st : XMatchStatusCore) (localEq lateFlag : Bool)
    (bestStep k : ℕ) (prevWinAll rawWinAll rawLoseAll : Bool)
    (D : ℤ) (W : ℕ) (cwe now : ℤ) : Prop :=
  st = XMatchStatusCore.Claiming ∧ localEq = false ∧
  bestStep ≠ 255 ∧ bestStep < k ∧ k ≤ 4 ∧
  now ≤ evmDisputeCloseDeadline D W cwe ∧
  (now ≤ evmStepDeadline D W k ∨
   (prevWinAll = true ∧ rawWinAll = false) ∨
   (rawLoseAll = true ∧ now ≤ min (evmLateMirrorOpenDeadline D W k) (evmDisputeCloseDeadline D W cwe)) ∨
   (lateFlag = true ∧ now ≤ min (evmDisputeCloseDeadline D W cwe - (W : ℤ)) (D + 6 * (W : ℤ))))

def evmCanSubmitCounterEquiv (st : XMatchStatusCore) (counterEq : Bool) (k : ℕ)
    (D : ℤ) (W : ℕ) (cwe now : ℤ) : Prop :=
  isActiveLockedStatus st = true ∧ counterEq = false ∧ k ≤ 4 ∧
  now ≤ evmDisputeCloseDeadline D W cwe

def evmCanProveLocalEquiv (st : XMatchStatusCore) (localEq : Bool) (k : ℕ) : Prop :=
  isActiveLockedStatus st = true ∧ localEq = false ∧ k ≤ 4

def evmCanSettleClaim (st : XMatchStatusCore) (localEq counterEq : Bool) (cwe now : ℤ) : Prop :=
  st = XMatchStatusCore.Claiming ∧
  ((localEq = true ∧ counterEq = false) ∨ cwe < now)

def evmCanRefundTimeout (st : XMatchStatusCore) (localEq : Bool)
    (D : ℤ) (maxW S : ℕ) (cwe now : ℤ) : Prop :=
  (st = XMatchStatusCore.Locked ∨ (st = XMatchStatusCore.Claiming ∧ localEq = false)) ∧
  evmTimeoutOpensAt D maxW S cwe < now

/-- Exact `plan_open_xclaim` branch provenance: either in-window (`now ≤ D + (k+1)*W`),
    or late-mirror (`isLoseAll = true ∧ now ≤ D + (k+2)*W ∧ bitLateMirror m' = true`). -/
theorem plan_open_xclaim_branch_provenance (m m' : CoreXMatch) (pool : CoreXPool)
    (cp : CoreCheckpoint) (now : Std.I64)
    (hop : plan_open_xclaim m pool cp now = ok (core.result.Result.Ok m')) :
    let raw := deriveClaimPure cp.step_count cp.p1_guess cp.p2_guess cp.first_committer cp.matchup_type
    m.status = XMatchStatusCore.Locked ∧ m.local_equivocated = false ∧
    cp.step_count.val ≤ 4 ∧
    now.val ≤ min (m.claim_window_end.val - (m.claim_window_secs.val : ℤ))
                  (m.match_deadline.val + 7 * (m.claim_window_secs.val : ℤ)) ∧
    (now.val ≤ m.match_deadline.val + ((cp.step_count.val : ℤ) + 1) * (m.claim_window_secs.val : ℤ) ∨
     (isLoseAllBool raw (bitIsP1 m.flags) = true ∧
      isWinAllBool raw (bitIsP1 m.flags) = false ∧
      bitLateMirror m'.flags = true ∧
      now.val ≤ min (min (m.match_deadline.val + ((cp.step_count.val : ℤ) + 2) * (m.claim_window_secs.val : ℤ))
                         (m.match_deadline.val + 6 * (m.claim_window_secs.val : ℤ)))
                    (min (m.claim_window_end.val - (m.claim_window_secs.val : ℤ))
                         (m.match_deadline.val + 7 * (m.claim_window_secs.val : ℤ))))) := by
  have hspec : plan_open_xclaim m pool cp now ⦃ resPost fun r =>
      let raw := deriveClaimPure cp.step_count cp.p1_guess cp.p2_guess cp.first_committer cp.matchup_type
      m.status = XMatchStatusCore.Locked ∧ m.local_equivocated = false ∧
      cp.step_count.val ≤ 4 ∧
      now.val ≤ min (m.claim_window_end.val - (m.claim_window_secs.val : ℤ))
                    (m.match_deadline.val + 7 * (m.claim_window_secs.val : ℤ)) ∧
      (now.val ≤ m.match_deadline.val + ((cp.step_count.val : ℤ) + 1) * (m.claim_window_secs.val : ℤ) ∨
       (isLoseAllBool raw (bitIsP1 m.flags) = true ∧
        isWinAllBool raw (bitIsP1 m.flags) = false ∧
        bitLateMirror r.flags = true ∧
        now.val ≤ min (min (m.match_deadline.val + ((cp.step_count.val : ℤ) + 2) * (m.claim_window_secs.val : ℤ))
                           (m.match_deadline.val + 6 * (m.claim_window_secs.val : ℤ)))
                      (min (m.claim_window_end.val - (m.claim_window_secs.val : ℤ))
                           (m.match_deadline.val + 7 * (m.claim_window_secs.val : ℤ))))) ⦄ := by
    unfold plan_open_xclaim
    step_res (validate_open_xclaim_window_spec m pool cp.step_count now)
    intro is_late ⟨hst, hleq, hstep, hdisp, hnotlate, hlate⟩
    rw [derive_claim_outcome_eq]
    simp only [bind_ok]
    set raw := deriveClaimPure cp.step_count cp.p1_guess cp.p2_guess cp.first_committer cp.matchup_type
    cases is_late with
    | false =>
      simp only [Bool.false_eq_true, ↓reduceIte, outcome_to_u8_spec, bind_ok]; open_res
      exact ⟨hst, hleq, hstep, hdisp, Or.inl (hnotlate rfl)⟩
    | true =>
      simp only [↓reduceIte, flag_is_p1_spec, is_xleg_lose_all_spec, bind_ok]
      cases hlos : isLoseAllBool raw (bitIsP1 m.flags) with
      | false => simp
      | true =>
        simp only [↓reduceIte]
        obtain ⟨f', hf'_eq, hf'_late, _, _, _⟩ := set_late_mirror_claim_flag_independence m.flags
        rw [flag_is_late_mirror_claim_spec] at hf'_late
        have hlate_t : bitLateMirror f' = true := ok_inj hf'_late
        have hnw : isWinAllBool raw (bitIsP1 m.flags) = false := by
          cases hw : isWinAllBool raw (bitIsP1 m.flags) with
          | false => rfl
          | true => exact False.elim ((win_all_lose_all_duality raw (bitIsP1 m.flags)).2.2.1 ⟨hw, hlos⟩)
        simp only [hf'_eq, outcome_to_u8_spec, bind_ok]; open_res
        exact ⟨hst, hleq, hstep, hdisp, Or.inr ⟨trivial, hnw, hlate_t, (hlate rfl).2⟩⟩
  have hres := ok_val_of_res_spec hspec hop
  exact hres

/-- **Solana (`XchainCore`) ↔ EVM (`CrossChainGame.sol`) Guard-Parity Theorem:**
    On any fresh 8-window match (`cwe = D + 8*W`, `W ≤ maxW`), EVERY successful dispute-phase
    `XchainCore.lean` transition (`open`, `supersede`, `counter_equivocation`, `local_equivocation`,
    `settle`, `settle_claim`) satisfies the EXACT corresponding `CrossChainGame.sol` guard predicate!
    Furthermore, EVM's ergonomic `refundTimeout` on `Claiming ∧ !localEquivocated` strictly
    implies `evmCanSettleClaim` (`cwe < now`), so it is 100% soundness-equivalent to `settleClaim`. -/
theorem solana_evm_8w_guard_parity (m : CoreXMatch) (pool : CoreXPool)
    (hce : m.claim_window_end.val = m.match_deadline.val + 8 * (m.claim_window_secs.val : ℤ))
    (hw_le : m.claim_window_secs.val ≤ pool.max_claim_window_secs.val) :
    let D := m.match_deadline.val
    let W := m.claim_window_secs.val
    let cwe := m.claim_window_end.val
    let maxW := pool.max_claim_window_secs.val
    let S := pool.skew_margin_secs.val
    (∀ cp now m', plan_open_xclaim m pool cp now = ok (core.result.Result.Ok m') →
      evmCanOpenClaim m.status m.local_equivocated cp.step_count.val
        (isLoseAllBool (deriveClaimPure cp.step_count cp.p1_guess cp.p2_guess
          cp.first_committer cp.matchup_type) (bitIsP1 m.flags))
        D W maxW S cwe now.val) ∧
    (∀ cp now m', plan_supersede_xclaim m cp now = ok (core.result.Result.Ok m') →
      ∃ prev_o, outcome_from_u8 m.best_outcome_kind = ok (some prev_o) ∧
        evmCanSupersedeClaim m.status m.local_equivocated (bitLateMirror m.flags)
          m.best_step_count.val cp.step_count.val
          (isWinAllBool prev_o (bitIsP1 m.flags))
          (isWinAllBool (deriveClaimPure cp.step_count cp.p1_guess cp.p2_guess
            cp.first_committer cp.matchup_type) (bitIsP1 m.flags))
          (isLoseAllBool (deriveClaimPure cp.step_count cp.p1_guess cp.p2_guess
            cp.first_committer cp.matchup_type) (bitIsP1 m.flags))
          D W cwe now.val) ∧
    (∀ sa sb dd now m', plan_counter_equivocation m sa sb dd now = ok (core.result.Result.Ok m') →
      evmCanSubmitCounterEquiv m.status m.counter_equivocated sa.val D W cwe now.val) ∧
    (∀ sa sb dd m', plan_local_equivocation m sa sb dd = ok (core.result.Result.Ok m') →
      evmCanProveLocalEquiv m.status m.local_equivocated sa.val) ∧
    (∀ okind sc now bps tfin pl pr xl xr plan,
      plan_settle_xmatch m pool okind sc now bps tfin pl pr xl xr = ok (core.result.Result.Ok plan) →
      (m.status = XMatchStatusCore.Locked → m.local_equivocated = false) →
      evmCanSettle m.status m.local_equivocated (isLoseAllBool plan.outcome (bitIsP1 m.flags))
        D W cwe now.val) ∧
    (∀ okind sc m',
      plan_downgrade_xclaim_with_cert m okind sc = ok (core.result.Result.Ok m') →
      ∃ o prev_o, outcome_from_u8 okind = ok (some o) ∧
        outcome_from_u8 m.best_outcome_kind = ok (some prev_o) ∧
        evmCanDowngradeClaim m.status m.local_equivocated
          (isWinAllBool prev_o (bitIsP1 m.flags))
          (isWinAllBool o (bitIsP1 m.flags))
          (isLoseAllBool o (bitIsP1 m.flags))) ∧
    (∀ now bps tfin pl pr xl xr plan,
      plan_settle_xclaim m pool now bps tfin pl pr xl xr = ok (core.result.Result.Ok plan) →
      evmCanSettleClaim m.status m.local_equivocated m.counter_equivocated cwe now.val) ∧
    (∀ now, m.status = XMatchStatusCore.Claiming → m.local_equivocated = false →
      evmCanRefundTimeout m.status m.local_equivocated D maxW S cwe now →
      evmCanSettleClaim m.status m.local_equivocated m.counter_equivocated cwe now) := by
  dsimp only
  refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · intro cp now m' hop
    obtain ⟨hst, hleq, hstep, hdisp, hbr⟩ := plan_open_xclaim_branch_provenance m m' pool cp now hop
    refine ⟨hst, hleq, hstep, ?_, ?_⟩
    · unfold evmTimeoutOpensAt; omega
    · rcases hbr with h1 | ⟨hlos, _, _, h2⟩
      · exact Or.inl h1
      · exact Or.inr ⟨hlos, by unfold evmLateMirrorOpenDeadline evmDisputeCloseDeadline; omega⟩
  · intro cp now m' hsup
    have hsp := ok_val_of_res_spec (plan_supersede_xclaim_spec m cp now) hsup
    obtain ⟨prev_o, o', hprev, _, _, hin, hout⟩ :=
      plan_supersede_xclaim_branch_provenance m m' cp now hsup
    have hne255 : m.best_step_count.val ≠ 255 := by
      intro heq; apply hsp.2.2.1
      have h255 : (EQUIVOCATION_FINAL_STEP : Std.U8).val = 255 := by
        unfold EQUIVOCATION_FINAL_STEP; decide
      exact UScalar.eq_of_val_eq (by omega)
    refine ⟨prev_o, hprev, hsp.1, hsp.2.1, hne255, hsp.2.2.2.1, hsp.2.2.2.2.1,
      by unfold evmDisputeCloseDeadline; exact hsp.2.2.2.2.2.1, ?_⟩
    by_cases hle : now.val ≤ evmStepDeadline m.match_deadline.val m.claim_window_secs.val cp.step_count.val
    · exact Or.inl hle
    · unfold evmStepDeadline at hle
      obtain ⟨_, hcase⟩ := hout (by omega)
      rcases hcase with ⟨hpw, hrnw, _⟩ | ⟨hlos, _, _, hld⟩ | ⟨hlm, _, _, hrc⟩
      · exact Or.inr (Or.inl ⟨hpw, hrnw⟩)
      · exact Or.inr (Or.inr (Or.inl ⟨hlos, by
          unfold evmLateMirrorOpenDeadline evmDisputeCloseDeadline; omega⟩))
      · exact Or.inr (Or.inr (Or.inr ⟨hlm, by
          unfold evmDisputeCloseDeadline; omega⟩))
  · intro sa sb dd now m' hceq
    have hsp := ok_val_of_res_spec (plan_counter_equivocation_spec m sa sb dd now) hceq
    exact ⟨hsp.1, hsp.2.1, hsp.2.2.2.1, by unfold evmDisputeCloseDeadline; exact hsp.2.2.1⟩
  · intro sa sb dd m' hleq
    have hsp := ok_val_of_res_spec (plan_local_equivocation_spec m sa sb dd) hleq
    exact ⟨hsp.1, hsp.2.1, hsp.2.2.1⟩
  · intro okind sc now bps tfin pl pr xl xr plan hset hlocked_nleq
    have hsp := ok_val_of_res_spec
      (plan_settle_xmatch_spec m pool okind sc now bps tfin pl pr xl xr) hset
    refine ⟨hsp.1, ?_, ?_⟩
    · cases hleq : m.local_equivocated with
      | false => exact Or.inl rfl
      | true =>
        cases hst : m.status with
        | Locked => exact False.elim (by have := hlocked_nleq hst; rw [hleq] at this; cases this)
        | Claiming => exact Or.inr (hsp.2.2.1 hleq hst)
        | None | Funded | Settled | ClaimSettled | RefundedNoCert | RefundedTimeout =>
          simp [isActiveLockedStatus, hst] at hsp
    · cases hlos : isLoseAllBool plan.outcome (bitIsP1 m.flags) with
      | true => exact Or.inl rfl
      | false => exact Or.inr (by unfold evmRebuttalCloseDeadline evmDisputeCloseDeadline; exact hsp.2.2.2.1 hlos)
  · intro okind sc m' hdown
    obtain ⟨hst, hleq, ⟨o, prev_o, ho, _, hprev, hpw, hnl, hnw, _, _⟩, _⟩ :=
      ok_val_of_res_spec (plan_downgrade_xclaim_with_cert_spec m okind sc) hdown
    exact ⟨o, prev_o, ho, hprev, hst, hleq, hpw, hnw, hnl⟩
  · intro now bps tfin pl pr xl xr plan hsc
    have hsp := ok_val_of_res_spec (plan_settle_xclaim_spec m pool now bps tfin pl pr xl xr) hsc
    exact ⟨hsp.1, hsp.2.2.1⟩
  · intro now hst hleq ⟨_, hgt⟩
    unfold evmTimeoutOpensAt at hgt
    exact ⟨hst, Or.inr (by omega)⟩

/-! ## 4. Coupled Asynchronous Two-Leg Transition System `AsyncXchainSystem` -/

/-- Helper: pure derived outcome of a `CoreCheckpoint`. -/
def deriveCp (cp : CoreCheckpoint) : XOutcomeCore :=
  deriveClaimPure cp.step_count cp.p1_guess cp.p2_guess cp.first_committer cp.matchup_type

/-- Recorded on-chain checkpoint submission with publication real time, local timestamp,
    and previous `best_step_count` seen before the transition (`0` for `open_xclaim`). -/
structure PublishedCp where
  cp : CoreCheckpoint
  τ_pub : ℤ
  t_local : ℤ
  prev_step : ℕ

/-- Recorded on-chain counter-equivocation proof submission. -/
structure PublishedEq where
  step : Std.U8
  τ_pub : ℤ
  t_local : ℤ

/-- Recorded on-chain 3-of-3 `OutcomeCert` settlement submission. -/
structure PublishedOC where
  outcome : XOutcomeCore
  step : Std.U8
  τ_pub : ℤ
  t_local : ℤ

/-- Recorded on-chain post-rebuttal `plan_downgrade_xclaim_with_cert` submission. -/
structure PublishedDowngrade where
  outcome : XOutcomeCore
  step : Std.U8
  τ_pub : ℤ
  t_local : ℤ
  prev_step : ℕ

/-- Immutable matched configuration and cryptographic authenticity oracle for a coupled
    two-leg match (`Leg A` = P1, `Leg B` = P2) under clock model `AsyncClockModel S`. -/
structure AsyncMatchConfig where
  W : ℕ
  S : ℕ
  Δ_relay : ℕ
  C : ℕ
  D : ℤ
  maxW_A : ℕ
  maxW_B : ℕ
  cm : AsyncClockModel S
  stakeA : ℕ
  stakeB : ℕ
  signedA : ℕ
  signedB : ℕ
  trancheA : ℕ
  trancheB : ℕ
  initPoolTotalA : ℕ
  initPoolTotalB : ℕ
  -- Parameter validity matching on-chain `lockTranche` invariants
  hW_gt_2S : 2 * S < W
  hW_le_maxA : W ≤ maxW_A
  hW_le_maxB : W ≤ maxW_B
  hD_lo : -(2 ^ 60 : ℤ) ≤ D
  hD_hi : D + 8 * (max maxW_A maxW_B : ℤ) + 2 * (S : ℤ) ≤ 2 ^ 60
  hstakeA_pos : 0 < stakeA
  hstakeB_pos : 0 < stakeB
  hsignedA_le_stakeB : signedA ≤ stakeB
  hsignedB_le_stakeA : signedB ≤ stakeA
  htrA_le_signedA : trancheA ≤ signedA
  htrB_le_signedB : trancheB ≤ signedB
  -- Cryptographic authenticity predicates (unforgeable signatures)
  ValidCp : CoreCheckpoint → Prop
  EqProofA : Std.U8 → Prop  -- P1 signed two distinct digests at step `k ≤ 4`
  EqProofB : Std.U8 → Prop  -- P2 signed two distinct digests at step `k ≤ 4`
  ValidOC : XOutcomeCore → Std.U8 → Prop
  -- Standard cryptographic soundness properties:
  -- 1. Operator signs at most ONE unique `OutcomeCert` outcome per match.
  hOC_unique : ∀ o1 s1 o2 s2, ValidOC o1 s1 → ValidOC o2 s2 → o1 = o2
  -- 2. Every checkpoint is 2-of-2 signed by BOTH P1 and P2 (`CrossChainGame.sol:1112-1120`),
  --    so two valid checkpoints at the same step with distinct derived outcomes imply BOTH
  --    P1 and P2 equivocated at that step!
  hSameStepEq : ∀ cp1 cp2, ValidCp cp1 → ValidCp cp2 →
    cp1.step_count = cp2.step_count → deriveCp cp1 ≠ deriveCp cp2 →
    EqProofA cp1.step_count ∧ EqProofB cp1.step_count

/-- Complete coupled asynchronous two-leg state linking ACTUAL Aeneas `CoreXMatch`, `CoreXPool`,
    `CoreXPoolShortfall`, and `CoreXMatchShortfall` records on BOTH chains alongside
    global real time `τ`, on-chain publication logs, and exact payout/shortfall ledgers. -/
structure AsyncTwoLegState where
  mA : CoreXMatch
  pA : CoreXPool
  psfA : CoreXPoolShortfall
  msfA : CoreXMatchShortfall
  mB : CoreXMatch
  pB : CoreXPool
  psfB : CoreXPoolShortfall
  msfB : CoreXMatchShortfall
  τ : ℤ
  pub_cpA : List PublishedCp
  pub_cpB : List PublishedCp
  pub_eqB_onA : Option PublishedEq
  pub_eqA_onB : Option PublishedEq
  pub_ocA : Option PublishedOC
  pub_ocB : Option PublishedOC
  pub_downA : List PublishedDowngrade
  pub_downB : List PublishedDowngrade
  -- Terminal settlement / timeout records: `(outcome, τ_term, t_local_term)`
  termA : Option (XOutcomeCore × ℤ × ℤ)
  termB : Option (XOutcomeCore × ℤ × ℤ)
  refundA : Option (ℤ × ℤ)
  refundB : Option (ℤ × ℤ)
  -- Exact `(τ, t_local)` when current `Claiming(WinAll)` was entered (if applicable)
  winA_at : Option (ℤ × ℤ)
  winB_at : Option (ℤ × ℤ)
  -- Exact cumulative payouts & pool reimbursements extracted from `XchainCore` outputs
  payA : ℕ
  payB : ℕ
  owedA : ℕ
  owedB : ℕ
  reimbA : ℕ
  reimbB : ℕ
  cfg_rotations : ℕ

/-- Whether a leg has reached a terminal status (`Settled | ClaimSettled | RefundedTimeout`). -/
def legIsTerminal (m : CoreXMatch) : Prop :=
  m.status = XMatchStatusCore.Settled ∨
  m.status = XMatchStatusCore.ClaimSettled ∨
  m.status = XMatchStatusCore.RefundedTimeout

/-- Matched initial locked state for both legs (allowing clamped mirror-locks with
    `trancheA + pendingA = signedA` and `trancheB + pendingB = signedB`!). -/
def AsyncInit (cfg : AsyncMatchConfig) (s : AsyncTwoLegState) : Prop :=
  s.mA.status = XMatchStatusCore.Locked ∧ s.mB.status = XMatchStatusCore.Locked ∧
  bitIsP1 s.mA.flags = true ∧ bitIsP1 s.mB.flags = false ∧
  bitLateMirror s.mA.flags = false ∧ bitLateMirror s.mB.flags = false ∧
  s.mA.local_equivocated = false ∧ s.mA.counter_equivocated = false ∧
  s.mB.local_equivocated = false ∧ s.mB.counter_equivocated = false ∧
  s.mA.best_step_count = 0#u8 ∧ s.mB.best_step_count = 0#u8 ∧
  s.mA.match_deadline.val = cfg.D ∧ s.mB.match_deadline.val = cfg.D ∧
  s.mA.claim_window_secs.val = cfg.W ∧ s.mB.claim_window_secs.val = cfg.W ∧
  s.mA.claim_window_end.val = cfg.D + 8 * (cfg.W : ℤ) ∧
  s.mB.claim_window_end.val = cfg.D + 8 * (cfg.W : ℤ) ∧
  s.mA.stake_lamports.val = cfg.stakeA ∧ s.mB.stake_lamports.val = cfg.stakeB ∧
  s.mA.tranche_lamports.val = cfg.trancheA ∧ s.mB.tranche_lamports.val = cfg.trancheB ∧
  s.pA.max_claim_window_secs.val = cfg.maxW_A ∧ s.pB.max_claim_window_secs.val = cfg.maxW_B ∧
  s.pA.skew_margin_secs.val = cfg.S ∧ s.pB.skew_margin_secs.val = cfg.S ∧
  s.pA.free_lamports.val + s.pA.locked_lamports.val = cfg.initPoolTotalA ∧
  s.pB.free_lamports.val + s.pB.locked_lamports.val = cfg.initPoolTotalB ∧
  s.msfA.pending_shortfall_lamports.val = cfg.signedA - cfg.trancheA ∧
  s.msfB.pending_shortfall_lamports.val = cfg.signedB - cfg.trancheB ∧
  s.msfA.owed_shortfall_lamports = 0#u64 ∧ s.msfB.owed_shortfall_lamports = 0#u64 ∧
  s.pub_cpA = [] ∧ s.pub_cpB = [] ∧
  s.pub_eqB_onA = none ∧ s.pub_eqA_onB = none ∧
  s.pub_ocA = none ∧ s.pub_ocB = none ∧
  s.pub_downA = [] ∧ s.pub_downB = [] ∧
  s.termA = none ∧ s.termB = none ∧
  s.refundA = none ∧ s.refundB = none ∧
  s.winA_at = none ∧ s.winB_at = none ∧
  s.payA = 0 ∧ s.payB = 0 ∧ s.owedA = 0 ∧ s.owedB = 0 ∧
  s.reimbA = 0 ∧ s.reimbB = 0

/-- Helper: updated `win_at` tracking after a checkpoint claim/supersede transition. -/
def nextWinAt (o : XOutcomeCore) (is_p1 : Bool) (τ t : ℤ) : Option (ℤ × ℤ) :=
  if isWinAllBool o is_p1 then some (τ, t) else none

/-- Full coupled asynchronous two-leg transition relation directly invoking the ACTUAL
    Aeneas-extracted `XchainCore.lean` transition functions on both Leg A and Leg B
    plus shortfall transitions (`plan_settle_shortfall`, `plan_clear_pending_shortfall`)
    and live `setConfig` pool parameter rotations! -/
inductive AsyncStep (cfg : AsyncMatchConfig) : AsyncTwoLegState → AsyncTwoLegState → Prop where
  | advance_time (s : AsyncTwoLegState) (τ' : ℤ) (hle : s.τ ≤ τ') :
      AsyncStep cfg s { s with τ := τ' }
  | live_config_rotate (s : AsyncTwoLegState) (newMaxA newMaxB : Std.U64) :
      AsyncStep cfg s { s with
        pA := { s.pA with max_tranche_lamports := newMaxA }
        pB := { s.pB with max_tranche_lamports := newMaxB }
        cfg_rotations := s.cfg_rotations + 1 }
  | open_claimA (s : AsyncTwoLegState) (cp : CoreCheckpoint) (now : Std.I64) (mA' : CoreXMatch)
      (hvalid : cfg.ValidCp cp)
      (hclk : now.val = cfg.cm.clockA s.τ)
      (hop : plan_open_xclaim s.mA s.pA cp now = ok (core.result.Result.Ok mA')) :
      AsyncStep cfg s { s with
        mA := mA'
        pub_cpA := { cp := cp, τ_pub := s.τ, t_local := now.val, prev_step := 0 } :: s.pub_cpA
        winA_at := nextWinAt (deriveCp cp) true s.τ now.val }
  | open_claimB (s : AsyncTwoLegState) (cp : CoreCheckpoint) (now : Std.I64) (mB' : CoreXMatch)
      (hvalid : cfg.ValidCp cp)
      (hclk : now.val = cfg.cm.clockB s.τ)
      (hop : plan_open_xclaim s.mB s.pB cp now = ok (core.result.Result.Ok mB')) :
      AsyncStep cfg s { s with
        mB := mB'
        pub_cpB := { cp := cp, τ_pub := s.τ, t_local := now.val, prev_step := 0 } :: s.pub_cpB
        winB_at := nextWinAt (deriveCp cp) false s.τ now.val }
  | supersede_claimA (s : AsyncTwoLegState) (cp : CoreCheckpoint) (now : Std.I64)
      (mA' : CoreXMatch) (o' : XOutcomeCore)
      (hvalid : cfg.ValidCp cp)
      (hclk : now.val = cfg.cm.clockA s.τ)
      (hsup : plan_supersede_xclaim s.mA cp now = ok (core.result.Result.Ok mA'))
      (ho' : outcome_from_u8 mA'.best_outcome_kind = ok (some o')) :
      AsyncStep cfg s { s with
        mA := mA'
        pub_cpA := { cp := cp, τ_pub := s.τ, t_local := now.val,
                     prev_step := s.mA.best_step_count.val } :: s.pub_cpA
        winA_at := nextWinAt o' true s.τ now.val }
  | supersede_claimB (s : AsyncTwoLegState) (cp : CoreCheckpoint) (now : Std.I64)
      (mB' : CoreXMatch) (o' : XOutcomeCore)
      (hvalid : cfg.ValidCp cp)
      (hclk : now.val = cfg.cm.clockB s.τ)
      (hsup : plan_supersede_xclaim s.mB cp now = ok (core.result.Result.Ok mB'))
      (ho' : outcome_from_u8 mB'.best_outcome_kind = ok (some o')) :
      AsyncStep cfg s { s with
        mB := mB'
        pub_cpB := { cp := cp, τ_pub := s.τ, t_local := now.val,
                     prev_step := s.mB.best_step_count.val } :: s.pub_cpB
        winB_at := nextWinAt o' false s.τ now.val }
  | counter_equivA (s : AsyncTwoLegState) (step : Std.U8) (now : Std.I64) (mA' : CoreXMatch)
      (heq : cfg.EqProofB step)
      (hclk : now.val = cfg.cm.clockA s.τ)
      (hce : plan_counter_equivocation s.mA step step true now = ok (core.result.Result.Ok mA')) :
      AsyncStep cfg s { s with
        mA := mA'
        pub_eqB_onA := some { step := step, τ_pub := s.τ, t_local := now.val }
        winA_at := nextWinAt (equivOutcome true s.mA.local_equivocated true) true s.τ now.val }
  | counter_equivB (s : AsyncTwoLegState) (step : Std.U8) (now : Std.I64) (mB' : CoreXMatch)
      (heq : cfg.EqProofA step)
      (hclk : now.val = cfg.cm.clockB s.τ)
      (hce : plan_counter_equivocation s.mB step step true now = ok (core.result.Result.Ok mB')) :
      AsyncStep cfg s { s with
        mB := mB'
        pub_eqA_onB := some { step := step, τ_pub := s.τ, t_local := now.val }
        winB_at := nextWinAt (equivOutcome false s.mB.local_equivocated true) false s.τ now.val }
  | local_equivA (s : AsyncTwoLegState) (step : Std.U8) (mA' : CoreXMatch)
      (heq : cfg.EqProofA step)
      (hle : plan_local_equivocation s.mA step step true = ok (core.result.Result.Ok mA')) :
      AsyncStep cfg s { s with
        mA := mA'
        winA_at := none }
  | local_equivB (s : AsyncTwoLegState) (step : Std.U8) (mB' : CoreXMatch)
      (heq : cfg.EqProofB step)
      (hle : plan_local_equivocation s.mB step step true = ok (core.result.Result.Ok mB')) :
      AsyncStep cfg s { s with
        mB := mB'
        winB_at := none }
  | downgrade_claimA (s : AsyncTwoLegState) (o : XOutcomeCore) (step : Std.U8) (now : Std.I64)
      (mA' : CoreXMatch)
      (hvalid : cfg.ValidOC o step)
      (hclk : now.val = cfg.cm.clockA s.τ)
      (hpast : cfg.D + 6 * (cfg.W : ℤ) < now.val)
      (hdown : plan_downgrade_xclaim_with_cert s.mA (outcomeCode o) step =
        ok (core.result.Result.Ok mA')) :
      AsyncStep cfg s { s with
        mA := mA'
        pub_downA := { outcome := o, step := step, τ_pub := s.τ, t_local := now.val,
                       prev_step := s.mA.best_step_count.val } :: s.pub_downA
        winA_at := none }
  | downgrade_claimB (s : AsyncTwoLegState) (o : XOutcomeCore) (step : Std.U8) (now : Std.I64)
      (mB' : CoreXMatch)
      (hvalid : cfg.ValidOC o step)
      (hclk : now.val = cfg.cm.clockB s.τ)
      (hpast : cfg.D + 6 * (cfg.W : ℤ) < now.val)
      (hdown : plan_downgrade_xclaim_with_cert s.mB (outcomeCode o) step =
        ok (core.result.Result.Ok mB')) :
      AsyncStep cfg s { s with
        mB := mB'
        pub_downB := { outcome := o, step := step, τ_pub := s.τ, t_local := now.val,
                       prev_step := s.mB.best_step_count.val } :: s.pub_downB
        winB_at := none }
  | settle_ocA (s : AsyncTwoLegState) (o : XOutcomeCore) (step : Std.U8) (now : Std.I64)
      (bps : Std.U16) (tfin : Bool) (pl pr xl xr : Std.U64)
      (plan : SettleXMatchPlan) (psfA' : CoreXPoolShortfall) (msfA' : CoreXMatchShortfall)
      (newly_owed : Std.U64)
      (hvalid : cfg.ValidOC o step)
      (hclk : now.val = cfg.cm.clockA s.τ)
      (hset : plan_settle_xmatch s.mA s.pA (outcomeCode o) step now bps tfin pl pr xl xr =
        ok (core.result.Result.Ok plan))
      (hsf : plan_settle_shortfall s.psfA s.msfA plan.outcome true =
        ok (core.result.Result.Ok (psfA', msfA', newly_owed))) :
      AsyncStep cfg s { s with
        mA := plan.xmatch
        pA := plan.pool
        psfA := psfA'
        msfA := msfA'
        pub_ocA := some { outcome := plan.outcome, step := step, τ_pub := s.τ, t_local := now.val }
        termA := some (plan.outcome, s.τ, now.val)
        refundA := none
        winA_at := none
        payA := plan.split.to_player.val
        owedA := newly_owed.val
        reimbA := plan.split.to_pool_reimburse.val }
  | settle_ocB (s : AsyncTwoLegState) (o : XOutcomeCore) (step : Std.U8) (now : Std.I64)
      (bps : Std.U16) (tfin : Bool) (pl pr xl xr : Std.U64)
      (plan : SettleXMatchPlan) (psfB' : CoreXPoolShortfall) (msfB' : CoreXMatchShortfall)
      (newly_owed : Std.U64)
      (hvalid : cfg.ValidOC o step)
      (hclk : now.val = cfg.cm.clockB s.τ)
      (hset : plan_settle_xmatch s.mB s.pB (outcomeCode o) step now bps tfin pl pr xl xr =
        ok (core.result.Result.Ok plan))
      (hsf : plan_settle_shortfall s.psfB s.msfB plan.outcome false =
        ok (core.result.Result.Ok (psfB', msfB', newly_owed))) :
      AsyncStep cfg s { s with
        mB := plan.xmatch
        pB := plan.pool
        psfB := psfB'
        msfB := msfB'
        pub_ocB := some { outcome := plan.outcome, step := step, τ_pub := s.τ, t_local := now.val }
        termB := some (plan.outcome, s.τ, now.val)
        refundB := none
        winB_at := none
        payB := plan.split.to_player.val
        owedB := newly_owed.val
        reimbB := plan.split.to_pool_reimburse.val }
  | settle_claimA (s : AsyncTwoLegState) (now : Std.I64)
      (bps : Std.U16) (tfin : Bool) (pl pr xl xr : Std.U64)
      (plan : SettleXMatchPlan) (psfA' : CoreXPoolShortfall) (msfA' : CoreXMatchShortfall)
      (newly_owed : Std.U64)
      (hclk : now.val = cfg.cm.clockA s.τ)
      (hset : plan_settle_xclaim s.mA s.pA now bps tfin pl pr xl xr =
        ok (core.result.Result.Ok plan))
      (hsf : plan_settle_shortfall s.psfA s.msfA plan.outcome true =
        ok (core.result.Result.Ok (psfA', msfA', newly_owed))) :
      AsyncStep cfg s { s with
        mA := plan.xmatch
        pA := plan.pool
        psfA := psfA'
        msfA := msfA'
        termA := some (plan.outcome, s.τ, now.val)
        refundA := none
        winA_at := none
        payA := plan.split.to_player.val
        owedA := newly_owed.val
        reimbA := plan.split.to_pool_reimburse.val }
  | settle_claimB (s : AsyncTwoLegState) (now : Std.I64)
      (bps : Std.U16) (tfin : Bool) (pl pr xl xr : Std.U64)
      (plan : SettleXMatchPlan) (psfB' : CoreXPoolShortfall) (msfB' : CoreXMatchShortfall)
      (newly_owed : Std.U64)
      (hclk : now.val = cfg.cm.clockB s.τ)
      (hset : plan_settle_xclaim s.mB s.pB now bps tfin pl pr xl xr =
        ok (core.result.Result.Ok plan))
      (hsf : plan_settle_shortfall s.psfB s.msfB plan.outcome false =
        ok (core.result.Result.Ok (psfB', msfB', newly_owed))) :
      AsyncStep cfg s { s with
        mB := plan.xmatch
        pB := plan.pool
        psfB := psfB'
        msfB := msfB'
        termB := some (plan.outcome, s.τ, now.val)
        refundB := none
        winB_at := none
        payB := plan.split.to_player.val
        owedB := newly_owed.val
        reimbB := plan.split.to_pool_reimburse.val }
  | refund_timeoutA (s : AsyncTwoLegState) (now : Std.I64) (pl pr xl xr : Std.U64)
      (plan : RefundXMatchPlan) (psfA' : CoreXPoolShortfall) (msfA' : CoreXMatchShortfall)
      (hclk : now.val = cfg.cm.clockA s.τ)
      (href : plan_refund_xmatch s.mA s.pA RefundKindCore.Timeout now pl pr xl xr =
        ok (core.result.Result.Ok plan))
      (hclr : plan_clear_pending_shortfall s.psfA s.msfA = ok (psfA', msfA')) :
      AsyncStep cfg s { s with
        mA := plan.xmatch
        pA := plan.pool
        psfA := psfA'
        msfA := msfA'
        termA := none
        refundA := some (s.τ, now.val)
        winA_at := none
        payA := plan.to_player.val
        owedA := 0
        reimbA := 0 }
  | refund_timeoutB (s : AsyncTwoLegState) (now : Std.I64) (pl pr xl xr : Std.U64)
      (plan : RefundXMatchPlan) (psfB' : CoreXPoolShortfall) (msfB' : CoreXMatchShortfall)
      (hclk : now.val = cfg.cm.clockB s.τ)
      (href : plan_refund_xmatch s.mB s.pB RefundKindCore.Timeout now pl pr xl xr =
        ok (core.result.Result.Ok plan))
      (hclr : plan_clear_pending_shortfall s.psfB s.msfB = ok (psfB', msfB')) :
      AsyncStep cfg s { s with
        mB := plan.xmatch
        pB := plan.pool
        psfB := psfB'
        msfB := msfB'
        termB := none
        refundB := some (s.τ, now.val)
        winB_at := none
        payB := plan.to_player.val
        owedB := 0
        reimbB := 0 }

/-- Reflexive-transitive reachability from a matched `AsyncInit` state. -/
inductive AsyncReachable (cfg : AsyncMatchConfig) : AsyncTwoLegState → Prop where
  | init {s : AsyncTwoLegState} (h : AsyncInit cfg s) : AsyncReachable cfg s
  | step {s s' : AsyncTwoLegState} (hr : AsyncReachable cfg s) (h : AsyncStep cfg s s') :
      AsyncReachable cfg s'

/-- Transitive continuation relation `s →* s'` (used for Honest-Winner Liveness). -/
inductive AsyncSteps (cfg : AsyncMatchConfig) : AsyncTwoLegState → AsyncTwoLegState → Prop where
  | refl (s : AsyncTwoLegState) : AsyncSteps cfg s s
  | step {s₁ s₂ s₃ : AsyncTwoLegState} (h : AsyncStep cfg s₁ s₂) (hs : AsyncSteps cfg s₂ s₃) :
      AsyncSteps cfg s₁ s₃

theorem asyncSteps_preserves_reachable {cfg : AsyncMatchConfig} {s s' : AsyncTwoLegState}
    (hr : AsyncReachable cfg s) (hs : AsyncSteps cfg s s') : AsyncReachable cfg s' := by
  induction hs with
  | refl _ => exact hr
  | step h1 _ ih => exact ih (AsyncReachable.step hr h1)

/-- **Watchtower Delivery Fairness (`WatchtowerFair`):**
    Captures bounded watchtower relay latency `Δ_relay` + single-chain censorship `≤ C`
    with extra latency offset `eps ∈ {0, 1}` (`eps = 0` for half-open censorship `[τ₀, τ₀ + C)`,
    `eps = 1` for closed-interval censorship `[τ₀, τ₀ + C]`):
    every cross-chain evidence item published on one leg at `τ_obs` is absorbed on the opposite
    leg by `τ_obs + Δ_relay + C + eps` unless the opposite leg already terminated before that
    deadline! Every single obligation below is proven constructively realizable on the actual
    Aeneas-extracted `XchainCore.lean` functions in `watchtower_obligations_realizable`. -/
structure WatchtowerFair (cfg : AsyncMatchConfig) (eps : ℕ) (s : AsyncTwoLegState) : Prop where
  -- 1. Cross-chain `OutcomeCert` relay (A → B and B → A):
  oc_A_to_B : ∀ oc, s.pub_ocA = some oc →
    (∀ τ_t t_t, s.refundB = some (τ_t, t_t) → τ_t < oc.τ_pub + (cfg.Δ_relay : ℤ) + (cfg.C : ℤ) + (eps : ℤ)) ∧
    (∀ oB τ_t t_t, s.termB = some (oB, τ_t, t_t) →
      (τ_t < oc.τ_pub + (cfg.Δ_relay : ℤ) + (cfg.C : ℤ) + (eps : ℤ)) ∨
      oB = oc.outcome ∨
      (s.mB.local_equivocated = true ∧ isLoseAllBool oc.outcome false = false))
  oc_B_to_A : ∀ oc, s.pub_ocB = some oc →
    (∀ τ_t t_t, s.refundA = some (τ_t, t_t) → τ_t < oc.τ_pub + (cfg.Δ_relay : ℤ) + (cfg.C : ℤ) + (eps : ℤ)) ∧
    (∀ oA τ_t t_t, s.termA = some (oA, τ_t, t_t) →
      (τ_t < oc.τ_pub + (cfg.Δ_relay : ℤ) + (cfg.C : ℤ) + (eps : ℤ)) ∨
      oA = oc.outcome ∨
      (s.mA.local_equivocated = true ∧ isLoseAllBool oc.outcome true = false))
  -- 2. Cross-chain `counter_equivocation → local_equivocation` relay (A → B and B → A):
  eq_A_to_B : ∀ eqB, s.pub_eqB_onA = some eqB →
    (∀ τ_t t_t, s.refundB = some (τ_t, t_t) → τ_t < eqB.τ_pub + (cfg.Δ_relay : ℤ) + (cfg.C : ℤ) + (eps : ℤ)) ∧
    (∀ oB τ_t t_t, s.termB = some (oB, τ_t, t_t) →
      (τ_t < eqB.τ_pub + (cfg.Δ_relay : ℤ) + (cfg.C : ℤ) + (eps : ℤ)) ∨
      s.mB.local_equivocated = true)
  eq_B_to_A : ∀ eqA, s.pub_eqA_onB = some eqA →
    (∀ τ_t t_t, s.refundA = some (τ_t, t_t) → τ_t < eqA.τ_pub + (cfg.Δ_relay : ℤ) + (cfg.C : ℤ) + (eps : ℤ)) ∧
    (∀ oA τ_t t_t, s.termA = some (oA, τ_t, t_t) →
      (τ_t < eqA.τ_pub + (cfg.Δ_relay : ℤ) + (cfg.C : ℤ) + (eps : ℤ)) ∨
      s.mA.local_equivocated = true)
  -- 3. Cross-chain `LoseAll` checkpoint mirror (A → B and B → A):
  cp_mirror_A_to_B : ∀ eA, eA ∈ s.pub_cpA →
    isWinAllBool (deriveCp eA.cp) true = true →
    eA.t_local ≤ cfg.D + ((eA.cp.step_count.val : ℤ) + 1) * (cfg.W : ℤ) →
    (∀ τ_t t_t, s.refundB = some (τ_t, t_t) → τ_t < eA.τ_pub + (cfg.Δ_relay : ℤ) + (cfg.C : ℤ) + (eps : ℤ)) ∧
    (∀ eB, eB ∈ s.pub_cpB → eB.prev_step < eA.cp.step_count.val →
      eB.τ_pub < eA.τ_pub + (cfg.Δ_relay : ℤ) + (cfg.C : ℤ) + (eps : ℤ)) ∧
    (∀ dB, dB ∈ s.pub_downB → dB.prev_step < eA.cp.step_count.val →
      dB.τ_pub < eA.τ_pub + (cfg.Δ_relay : ℤ) + (cfg.C : ℤ) + (eps : ℤ)) ∧
    (∀ oB τ_t t_t, s.termB = some (oB, τ_t, t_t) →
      s.mB.status = XMatchStatusCore.ClaimSettled → s.mB.local_equivocated = false →
      (τ_t < eA.τ_pub + (cfg.Δ_relay : ℤ) + (cfg.C : ℤ) + (eps : ℤ)) ∨
      eA.cp.step_count.val ≤ s.mB.best_step_count.val)
  cp_mirror_B_to_A : ∀ eB, eB ∈ s.pub_cpB →
    isWinAllBool (deriveCp eB.cp) false = true →
    eB.t_local ≤ cfg.D + ((eB.cp.step_count.val : ℤ) + 1) * (cfg.W : ℤ) →
    (∀ τ_t t_t, s.refundA = some (τ_t, t_t) → τ_t < eB.τ_pub + (cfg.Δ_relay : ℤ) + (cfg.C : ℤ) + (eps : ℤ)) ∧
    (∀ eA, eA ∈ s.pub_cpA → eA.prev_step < eB.cp.step_count.val →
      eA.τ_pub < eB.τ_pub + (cfg.Δ_relay : ℤ) + (cfg.C : ℤ) + (eps : ℤ)) ∧
    (∀ dA, dA ∈ s.pub_downA → dA.prev_step < eB.cp.step_count.val →
      dA.τ_pub < eB.τ_pub + (cfg.Δ_relay : ℤ) + (cfg.C : ℤ) + (eps : ℤ)) ∧
    (∀ oA τ_t t_t, s.termA = some (oA, τ_t, t_t) →
      s.mA.status = XMatchStatusCore.ClaimSettled → s.mA.local_equivocated = false →
      (τ_t < eB.τ_pub + (cfg.Δ_relay : ℤ) + (cfg.C : ℤ) + (eps : ℤ)) ∨
      eB.cp.step_count.val ≤ s.mA.best_step_count.val)
  -- 4. Cross-chain Branch-A checkpoint rebuttal (`WinAll → non-WinAll`, B → A and A → B):
  cp_rebut_B_to_A : ∀ eA eB, eA ∈ s.pub_cpA → eB ∈ s.pub_cpB →
    isWinAllBool (deriveCp eA.cp) true = true →
    eA.t_local ≤ cfg.D + ((eA.cp.step_count.val : ℤ) + 1) * (cfg.W : ℤ) →
    eA.cp.step_count.val < eB.cp.step_count.val →
    isWinAllBool (deriveCp eB.cp) true = false →
    eB.t_local ≤ cfg.D + 6 * (cfg.W : ℤ) →
    ∀ oA τ_t t_t, s.termA = some (oA, τ_t, t_t) →
      s.mA.status = XMatchStatusCore.ClaimSettled →
      s.mA.best_step_count = eA.cp.step_count →
      isWinAllBool oA true = true →
      τ_t < max eA.τ_pub eB.τ_pub + (cfg.Δ_relay : ℤ) + (cfg.C : ℤ) + (eps : ℤ)
  cp_rebut_A_to_B : ∀ eB eA, eB ∈ s.pub_cpB → eA ∈ s.pub_cpA →
    isWinAllBool (deriveCp eB.cp) false = true →
    eB.t_local ≤ cfg.D + ((eB.cp.step_count.val : ℤ) + 1) * (cfg.W : ℤ) →
    eB.cp.step_count.val < eA.cp.step_count.val →
    isWinAllBool (deriveCp eA.cp) false = false →
    eA.t_local ≤ cfg.D + 6 * (cfg.W : ℤ) →
    ∀ oB τ_t t_t, s.termB = some (oB, τ_t, t_t) →
      s.mB.status = XMatchStatusCore.ClaimSettled →
      s.mB.best_step_count = eB.cp.step_count →
      isWinAllBool oB false = true →
      τ_t < max eB.τ_pub eA.τ_pub + (cfg.Δ_relay : ℤ) + (cfg.C : ℤ) + (eps : ℤ)
  -- 5. Same-step 2-of-2 checkpoint equivocation detection (`cp_A ≠ cp_B` at step `k`):
  same_step_eq_detect : ∀ eA eB, eA ∈ s.pub_cpA → eB ∈ s.pub_cpB →
    eA.cp.step_count = eB.cp.step_count →
    deriveCp eA.cp ≠ deriveCp eB.cp →
    eA.t_local ≤ cfg.D + 7 * (cfg.W : ℤ) →
    eB.t_local ≤ cfg.D + 7 * (cfg.W : ℤ) →
    (∀ oA τ_t t_t, s.termA = some (oA, τ_t, t_t) →
      τ_t < max eA.τ_pub eB.τ_pub + (cfg.Δ_relay : ℤ) + (cfg.C : ℤ) + (eps : ℤ) ∨
      s.mA.local_equivocated = true) ∧
    (∀ oB τ_t t_t, s.termB = some (oB, τ_t, t_t) →
      τ_t < max eA.τ_pub eB.τ_pub + (cfg.Δ_relay : ℤ) + (cfg.C : ℤ) + (eps : ℤ) ∨
      s.mB.local_equivocated = true)

/-- **Constructive Watchtower Realizability Theorem on Actual `XchainCore.lean`:**
    Under the sharp threshold `C + Δ_relay + 2*S + eps ≤ W`, EVERY SINGLE watchtower obligation
    in `WatchtowerFair` returns `ok (core.result.Result.Ok ...)` on the actual Aeneas-extracted
    `XchainCore` functions at landing time `τ_land ≤ τ_obs + Δ_relay + C + eps`!
    This guarantees `WatchtowerFair` is 100% constructively realizable (never vacuous!). -/
theorem watchtower_obligations_realizable (cfg : AsyncMatchConfig) (eps : ℕ)
    (hthr : cfg.C + cfg.Δ_relay + 2 * cfg.S + eps ≤ cfg.W)
    (m : CoreXMatch) (pool : CoreXPool)
    (hD : m.match_deadline.val = cfg.D) (hW : m.claim_window_secs.val = cfg.W)
    (hce : m.claim_window_end.val = cfg.D + 8 * (cfg.W : ℤ))
    (hstake : 0 < m.stake_lamports.val)
    (htr_le_lock : m.tranche_lamports.val ≤ pool.locked_lamports.val)
    (hfree_cap : pool.free_lamports.val + m.tranche_lamports.val + m.stake_lamports.val ≤ 2 ^ 64 - 1)
    (pl pr xl xr : Std.U64) (bps : Std.U16) (tfin : Bool)
    (hbps_lo : 2000 ≤ bps.val) (hbps_hi : bps.val ≤ 8000)
    (hpl_rent : pr.val + m.tranche_lamports.val ≤ pl.val)
    (hxl_rent : xr.val + m.stake_lamports.val ≤ xl.val) :
    -- (1) LoseAll `OutcomeCert` relay succeeds at ANY timestamp `now`
    (∀ o sc now, isActiveLockedStatus m.status = true →
      (sc = TERMINAL_STEP_COUNT ∨ isTimeoutBool o = true) →
      isLoseAllBool o (bitIsP1 m.flags) = true →
      ∃ plan, plan_settle_xmatch m pool (outcomeCode o) sc now bps tfin pl pr xl xr =
        ok (core.result.Result.Ok plan)) ∧
    -- (2) Local equivocation relay succeeds at ANY timestamp (deadline-free!)
    (∀ step, isActiveLockedStatus m.status = true → m.local_equivocated = false → step.val ≤ 4 →
      ∃ m', plan_local_equivocation m step step true = ok (core.result.Result.Ok m')) ∧
    -- (3) LoseAll checkpoint mirror (`open` or `supersede` Branch B) succeeds at `τ_land ≤ τ_src + Δ + C + eps`
    (∀ cp τ_src τ_land (now : Std.I64),
      cp.step_count.val ≤ 4 →
      isLoseAllBool (deriveCp cp) (bitIsP1 m.flags) = true →
      cfg.cm.clockA τ_src ≤ cfg.D + ((cp.step_count.val : ℤ) + 1) * (cfg.W : ℤ) →
      τ_land ≤ τ_src + (cfg.Δ_relay : ℤ) + (cfg.C : ℤ) + (eps : ℤ) →
      now.val = cfg.cm.clockB τ_land →
      m.local_equivocated = false →
      (m.status = XMatchStatusCore.Locked →
        ∃ m', plan_open_xclaim m pool cp now = ok (core.result.Result.Ok m')) ∧
      (m.status = XMatchStatusCore.Claiming → m.best_outcome_kind.val ≤ 8 →
        m.best_step_count.val < cp.step_count.val →
        ∃ m', plan_supersede_xclaim m cp now = ok (core.result.Result.Ok m'))) ∧
    -- (4) Branch-A rebuttal (`WinAll → non-WinAll`) succeeds at `τ_land ≤ max τ_w τ_src + Δ + C + eps`
    (∀ cp prev_o τ_w τ_src τ_land (now : Std.I64),
      m.status = XMatchStatusCore.Claiming → m.local_equivocated = false →
      m.best_outcome_kind.val ≤ 8 →
      outcome_from_u8 m.best_outcome_kind = ok (some prev_o) →
      isWinAllBool prev_o (bitIsP1 m.flags) = true →
      isWinAllBool (deriveCp cp) (bitIsP1 m.flags) = false →
      m.best_step_count.val < cp.step_count.val → cp.step_count.val ≤ 4 →
      cfg.cm.clockA τ_w ≤ cfg.D + 6 * (cfg.W : ℤ) →
      cfg.cm.clockB τ_src ≤ cfg.D + 6 * (cfg.W : ℤ) →
      τ_land ≤ max τ_w τ_src + (cfg.Δ_relay : ℤ) + (cfg.C : ℤ) + (eps : ℤ) →
      now.val = cfg.cm.clockA τ_land →
      ∃ m', plan_supersede_xclaim m cp now = ok (core.result.Result.Ok m')) ∧
    -- (5) Non-LoseAll `OutcomeCert` relay succeeds:
    --     (5a) fast-settle via `plan_settle_xmatch` whenever `now ≤ D + 6*W`, AND
    --     (5b) deadline-free non-terminal downgrade of `Claiming(WinAll) → Claiming(!WinAll)`
    --          via `plan_downgrade_xclaim_with_cert` past `D + 6*W` (closing Attack 1C'!).
    ((∀ o sc (now : Std.I64),
      isActiveLockedStatus m.status = true → m.local_equivocated = false →
      (sc = TERMINAL_STEP_COUNT ∨ isTimeoutBool o = true) →
      isLoseAllBool o (bitIsP1 m.flags) = false →
      now.val ≤ cfg.D + 6 * (cfg.W : ℤ) →
      ∃ plan, plan_settle_xmatch m pool (outcomeCode o) sc now bps tfin pl pr xl xr =
        ok (core.result.Result.Ok plan)) ∧
     (∀ o prev_o sc,
      m.status = XMatchStatusCore.Claiming → m.local_equivocated = false →
      (sc = TERMINAL_STEP_COUNT ∨ isTimeoutBool o = true) →
      outcome_from_u8 m.best_outcome_kind = ok (some prev_o) →
      isWinAllBool prev_o (bitIsP1 m.flags) = true →
      isLoseAllBool o (bitIsP1 m.flags) = false →
      isWinAllBool o (bitIsP1 m.flags) = false →
      ∃ m', plan_downgrade_xclaim_with_cert m (outcomeCode o) sc =
        ok (core.result.Result.Ok m'))) := by
  have hlo : -(2 ^ 63 : ℤ) ≤ m.match_deadline.val := by have := cfg.hD_lo; omega
  have hhi : m.match_deadline.val + 8 * (m.claim_window_secs.val : ℤ) ≤ 2 ^ 63 - 1 := by
    have := cfg.hD_hi; have := cfg.hW_le_maxA; omega
  refine ⟨?_, ?_, ?_, ?_, ?_, ?_⟩
  · intro o sc now hact hsc hlos
    exact plan_settle_xmatch_loseall_ok m pool o sc now bps tfin pl pr xl xr
      hact hsc hlos hstake hbps_lo hbps_hi htr_le_lock hfree_cap hpl_rent hxl_rent
  · intro step hact hleq hstep
    obtain ⟨m', hm', _⟩ := plan_local_equivocation_ok m step hact hleq hstep
    exact ⟨m', hm'⟩
  · intro cp τ_src τ_land now hstep hlos hsrc hdel hclk hleq
    have hA_sk := cfg.cm.skewA τ_src
    have hB_sk := cfg.cm.skewB τ_land
    have hnow_le : now.val ≤ m.match_deadline.val +
        ((cp.step_count.val : ℤ) + 2) * (m.claim_window_secs.val : ℤ) := by nlinarith
    refine ⟨?_, ?_⟩
    · intro hst
      obtain ⟨m', hm', _⟩ := plan_open_xclaim_ok_fresh m pool cp now hst hleq hstep
        (by omega) hlo hhi (Or.inr ⟨hlos, hnow_le⟩)
      exact ⟨m', hm'⟩
    · intro hst hprev hlt
      obtain ⟨m', hm', _⟩ := plan_supersede_xclaim_ok_fresh m cp now hst hleq hprev hlt hstep
        (by omega) hlo hhi (Or.inr (Or.inl ⟨hlos, hnow_le⟩))
      exact ⟨m', hm'⟩
  · intro cp prev_o τ_w τ_src τ_land now hst hleq hprev_le hprev hpw hrnw hlt hstep
      htw htsrc hdel hclk
    have hA_tw := cfg.cm.skewA τ_w
    have hB_ts := cfg.cm.skewB τ_src
    have hA_tl := cfg.cm.skewA τ_land
    have hnow_le : now.val ≤ m.match_deadline.val + 7 * (m.claim_window_secs.val : ℤ) := by
      rcases le_total τ_w τ_src with hle | hle
      · have hmax : max τ_w τ_src = τ_src := max_eq_right hle
        rw [hmax] at hdel; nlinarith
      · have hmax : max τ_w τ_src = τ_w := max_eq_left hle
        rw [hmax] at hdel; nlinarith
    obtain ⟨m', hm', _⟩ := plan_supersede_xclaim_ok_fresh m cp now hst hleq hprev_le hlt hstep
      (by omega) hlo hhi (Or.inr (Or.inr ⟨prev_o, hprev, hpw, hrnw, hnow_le⟩))
    exact ⟨m', hm'⟩
  · intro o sc now hact hleq hsc hnlos hnow
    obtain ⟨plan, hplan, _⟩ := plan_settle_xmatch_nonlose_ok_fresh m pool o sc now bps tfin pl pr xl xr
      hact hleq hsc hnlos (by omega) hlo hhi (by omega) hstake hbps_lo hbps_hi htr_le_lock
      hfree_cap hpl_rent hxl_rent
    exact ⟨plan, hplan⟩
  · intro o prev_o sc hst hleq hsc hprev hpw hnl hnw
    obtain ⟨m', hm', _⟩ := plan_downgrade_xclaim_with_cert_ok m o prev_o sc hst hleq hsc hprev hpw hnl hnw
    exact ⟨m', hm'⟩

/-! ## 5. Conjecture 1 Part 1 — Sharp Safety Proof (No-Split-Brain & Zero Net Operator Float Loss) -/

/-- Per-leg inductive provenance & accounting invariant linking `CoreXMatch` / `CoreXPool` /
    `CoreXMatchShortfall` to the publication logs (`pub_cp`, `pub_eq`, `pub_oc`). -/
structure LegInv (cfg : AsyncMatchConfig) (is_p1 : Bool) (stake signed tr initPool : ℕ)
    (maxW : ℕ) (m : CoreXMatch) (p : CoreXPool) (msf : CoreXMatchShortfall)
    (pub_cp : List PublishedCp) (pub_eq : Option PublishedEq) (pub_oc : Option PublishedOC)
    (pub_down : List PublishedDowngrade)
    (term : Option (XOutcomeCore × ℤ × ℤ)) (ref : Option (ℤ × ℤ))
    (pay owed reimb : ℕ) (τ_now : ℤ) : Prop where
  is_p1_eq : bitIsP1 m.flags = is_p1
  md_eq : m.match_deadline.val = cfg.D
  w_eq : m.claim_window_secs.val = cfg.W
  cwe_eq : m.claim_window_end.val = cfg.D + 8 * (cfg.W : ℤ)
  stake_eq : m.stake_lamports.val = stake
  tr_eq : m.tranche_lamports.val = tr
  maxw_eq : p.max_claim_window_secs.val = maxW
  skew_eq : p.skew_margin_secs.val = cfg.S
  status_valid : m.status = XMatchStatusCore.Locked ∨ m.status = XMatchStatusCore.Claiming ∨
    m.status = XMatchStatusCore.Settled ∨ m.status = XMatchStatusCore.ClaimSettled ∨
    m.status = XMatchStatusCore.RefundedTimeout
  -- Publication log validity & clock coherence
  cp_valid : ∀ e ∈ pub_cp, cfg.ValidCp e.cp ∧ e.cp.step_count.val ≤ 4 ∧
    e.t_local = (if is_p1 then cfg.cm.clockA e.τ_pub else cfg.cm.clockB e.τ_pub) ∧
    e.τ_pub ≤ τ_now ∧ e.t_local ≤ cfg.D + 7 * (cfg.W : ℤ)
  eq_valid : ∀ eq, pub_eq = some eq →
    (if is_p1 then cfg.EqProofB eq.step else cfg.EqProofA eq.step) ∧
    eq.step.val ≤ 4 ∧
    eq.t_local = (if is_p1 then cfg.cm.clockA eq.τ_pub else cfg.cm.clockB eq.τ_pub) ∧
    eq.τ_pub ≤ τ_now ∧ eq.t_local ≤ cfg.D + 7 * (cfg.W : ℤ)
  oc_valid : ∀ oc, pub_oc = some oc →
    cfg.ValidOC oc.outcome oc.step ∧
    oc.t_local = (if is_p1 then cfg.cm.clockA oc.τ_pub else cfg.cm.clockB oc.τ_pub) ∧
    oc.τ_pub ≤ τ_now ∧
    (isLoseAllBool oc.outcome is_p1 = false → oc.t_local ≤ cfg.D + 6 * (cfg.W : ℤ))
  down_valid : ∀ d ∈ pub_down,
    cfg.ValidOC d.outcome d.step ∧
    d.t_local = (if is_p1 then cfg.cm.clockA d.τ_pub else cfg.cm.clockB d.τ_pub) ∧
    d.τ_pub ≤ τ_now ∧ cfg.D + 6 * (cfg.W : ℤ) < d.t_local
  -- Active vs terminal consistency
  locked_clean : m.status = XMatchStatusCore.Locked →
    m.local_equivocated = false ∧ m.counter_equivocated = false ∧
    term = none ∧ ref = none ∧ msf.pending_shortfall_lamports.val = signed - tr ∧
    p.free_lamports.val + p.locked_lamports.val = initPool
  claiming_clean : m.status = XMatchStatusCore.Claiming →
    term = none ∧ ref = none ∧ msf.pending_shortfall_lamports.val = signed - tr ∧
    p.free_lamports.val + p.locked_lamports.val = initPool
  -- Provenance of `Claiming` and `ClaimSettled` states!
  claim_prov : (m.status = XMatchStatusCore.Claiming ∨ m.status = XMatchStatusCore.ClaimSettled) →
    ∃ o, outcome_from_u8 m.best_outcome_kind = ok (some o) ∧
      -- (a) If `local_equivocated = true`: NEVER `WinAll`; if `counter_equivocated = false`, MUST be `LoseAll`!
      (m.local_equivocated = true →
        isWinAllBool o is_p1 = false ∧
        (m.counter_equivocated = false → isLoseAllBool o is_p1 = true) ∧
        (m.counter_equivocated = true → ∃ eq, pub_eq = some eq)) ∧
      -- (b) If `local_equivocated = false ∧ counter_equivocated = true`: `pub_eq` exists (at `t ≤ D + 7*W`),
      --     and outcome is either `WinAll` or downgraded by a valid 3-of-3 non-`WinAll`, non-`LoseAll` `OutcomeCert`!
      (m.local_equivocated = false → m.counter_equivocated = true →
        m.best_step_count = EQUIVOCATION_FINAL_STEP ∧
        (isWinAllBool o is_p1 = true ∨
          (∃ d ∈ pub_down, d.outcome = o ∧ cfg.ValidOC o d.step ∧
            isWinAllBool o is_p1 = false ∧ isLoseAllBool o is_p1 = false)) ∧
        ∃ eq, pub_eq = some eq) ∧
      -- (c) If neither equivocated: came from a published checkpoint `e ∈ pub_cp`, OR was downgraded
      --     from an in-window `WinAll` checkpoint `e_prev ∈ pub_cp` via `plan_downgrade_xclaim_with_cert`!
      (m.local_equivocated = false → m.counter_equivocated = false →
        m.best_step_count.val ≤ 4 ∧
        ((∃ e ∈ pub_cp, e.cp.step_count = m.best_step_count ∧
          (isWinAllBool o is_p1 = true →
            o = deriveCp e.cp ∧
            e.t_local ≤ cfg.D + ((e.cp.step_count.val : ℤ) + 1) * (cfg.W : ℤ)) ∧
          (isLoseAllBool o is_p1 = false →
            isWinAllBool (deriveCp e.cp) (!is_p1) = false ∧
            (e.t_local ≤ cfg.D + 6 * (cfg.W : ℤ) ∨
             ∃ e_prev ∈ pub_cp, e_prev.cp.step_count.val = e.prev_step ∧
               e_prev.cp.step_count.val < e.cp.step_count.val ∧
               isWinAllBool (deriveCp e_prev.cp) is_p1 = true ∧
               e_prev.t_local ≤ cfg.D + ((e_prev.cp.step_count.val : ℤ) + 1) * (cfg.W : ℤ)))) ∨
         (isWinAllBool o is_p1 = false ∧ isLoseAllBool o is_p1 = false ∧
          ∃ d ∈ pub_down, ∃ e_prev ∈ pub_cp,
            d.outcome = o ∧ cfg.ValidOC o d.step ∧
            e_prev.cp.step_count.val = d.prev_step ∧
            isWinAllBool (deriveCp e_prev.cp) is_p1 = true ∧
            e_prev.t_local ≤ cfg.D + ((e_prev.cp.step_count.val : ℤ) + 1) * (cfg.W : ℤ))))
  -- Terminal settlement provenance & exact payout / pool conservation
  settled_prov : m.status = XMatchStatusCore.Settled →
    ∃ o τ_t t_t oc, term = some (o, τ_t, t_t) ∧ ref = none ∧
      pub_oc = some oc ∧ oc.outcome = o ∧ oc.τ_pub = τ_t ∧ oc.t_local = t_t ∧
      (isWinAllBool o is_p1 = true →
        pay + owed = stake + signed ∧ reimb = 0 ∧
        p.free_lamports.val + p.locked_lamports.val + tr = initPool ∧
        owed = signed - tr) ∧
      (isLoseAllBool o is_p1 = true →
        pay = 0 ∧ owed = 0 ∧ reimb = stake ∧
        p.free_lamports.val + p.locked_lamports.val = initPool + stake) ∧
      (isWinAllBool o is_p1 = false →
        pay ≤ stake ∧ owed = 0 ∧
        initPool ≤ p.free_lamports.val + p.locked_lamports.val)
  claim_settled_prov : m.status = XMatchStatusCore.ClaimSettled →
    ∃ o τ_t t_t, term = some (o, τ_t, t_t) ∧ ref = none ∧
      outcome_from_u8 m.best_outcome_kind = ok (some o) ∧
      t_t = (if is_p1 then cfg.cm.clockA τ_t else cfg.cm.clockB τ_t) ∧
      τ_t ≤ τ_now ∧
      ((m.local_equivocated = true ∧ m.counter_equivocated = false) ∨
        cfg.D + 8 * (cfg.W : ℤ) < t_t) ∧
      (isWinAllBool o is_p1 = true →
        pay + owed = stake + signed ∧ reimb = 0 ∧
        p.free_lamports.val + p.locked_lamports.val + tr = initPool ∧
        owed = signed - tr) ∧
      (isLoseAllBool o is_p1 = true →
        pay = 0 ∧ owed = 0 ∧ reimb = stake ∧
        p.free_lamports.val + p.locked_lamports.val = initPool + stake) ∧
      (isWinAllBool o is_p1 = false →
        pay ≤ stake ∧ owed = 0 ∧
        initPool ≤ p.free_lamports.val + p.locked_lamports.val)
  refund_prov : m.status = XMatchStatusCore.RefundedTimeout →
    ∃ τ_r t_r, ref = some (τ_r, t_r) ∧ term = none ∧
      t_r = (if is_p1 then cfg.cm.clockA τ_r else cfg.cm.clockB τ_r) ∧
      τ_r ≤ τ_now ∧
      cfg.D + 8 * (cfg.W : ℤ) + 2 * (cfg.S : ℤ) < t_r ∧
      pay = stake ∧ owed = 0 ∧ reimb = 0 ∧
      p.free_lamports.val + p.locked_lamports.val = initPool

/-- Combined two-leg inductive invariant (`invA ∧ invB`). -/
structure AsyncInv (cfg : AsyncMatchConfig) (s : AsyncTwoLegState) : Prop where
  invA : LegInv cfg true cfg.stakeA cfg.signedA cfg.trancheA cfg.initPoolTotalA cfg.maxW_A
    s.mA s.pA s.msfA s.pub_cpA s.pub_eqB_onA s.pub_ocA s.pub_downA s.termA s.refundA
    s.payA s.owedA s.reimbA s.τ
  invB : LegInv cfg false cfg.stakeB cfg.signedB cfg.trancheB cfg.initPoolTotalB cfg.maxW_B
    s.mB s.pB s.msfB s.pub_cpB s.pub_eqA_onB s.pub_ocB s.pub_downB s.termB s.refundB
    s.payB s.owedB s.reimbB s.τ

/-- Helper: `LegInv` is preserved under pure time advancement `τ ≤ τ'` and live `max_tranche` rotation. -/
theorem legInv_mono_time_cfg {cfg : AsyncMatchConfig} {is_p1 : Bool}
    {stake signed tr initPool maxW : ℕ} {m : CoreXMatch} {p : CoreXPool} {msf : CoreXMatchShortfall}
    {pub_cp : List PublishedCp} {pub_eq : Option PublishedEq} {pub_oc : Option PublishedOC}
    {pub_down : List PublishedDowngrade}
    {term : Option (XOutcomeCore × ℤ × ℤ)} {ref : Option (ℤ × ℤ)}
    {pay owed reimb : ℕ} {τ τ' : ℤ} {newMax : Std.U64}
    (hinv : LegInv cfg is_p1 stake signed tr initPool maxW m p msf
      pub_cp pub_eq pub_oc pub_down term ref pay owed reimb τ)
    (hle : τ ≤ τ') :
    LegInv cfg is_p1 stake signed tr initPool maxW m { p with max_tranche_lamports := newMax } msf
      pub_cp pub_eq pub_oc pub_down term ref pay owed reimb τ' := by
  refine
    { is_p1_eq := hinv.is_p1_eq, md_eq := hinv.md_eq, w_eq := hinv.w_eq, cwe_eq := hinv.cwe_eq,
      stake_eq := hinv.stake_eq, tr_eq := hinv.tr_eq, maxw_eq := hinv.maxw_eq, skew_eq := hinv.skew_eq,
      status_valid := hinv.status_valid,
      cp_valid := fun e he => let h := hinv.cp_valid e he; ⟨h.1, h.2.1, h.2.2.1, by omega, h.2.2.2.2⟩,
      eq_valid := fun eq heq => let h := hinv.eq_valid eq heq; ⟨h.1, h.2.1, h.2.2.1, by omega, h.2.2.2.2⟩,
      oc_valid := fun oc hoc => let h := hinv.oc_valid oc hoc; ⟨h.1, h.2.1, by omega, h.2.2.2⟩,
      down_valid := fun d hd => let h := hinv.down_valid d hd; ⟨h.1, h.2.1, by omega, h.2.2.2⟩,
      locked_clean := hinv.locked_clean, claiming_clean := hinv.claiming_clean,
      claim_prov := hinv.claim_prov, settled_prov := hinv.settled_prov,
      claim_settled_prov := fun hst => by
        obtain ⟨o, τ_t, t_t, h1, h2, h3, h4, h5, h6, h7, h8, h9⟩ := hinv.claim_settled_prov hst
        exact ⟨o, τ_t, t_t, h1, h2, h3, h4, by omega, h6, h7, h8, h9⟩,
      refund_prov := fun hst => by
        obtain ⟨τ_r, t_r, h1, h2, h3, h4, h5, h6, h7, h8, h9⟩ := hinv.refund_prov hst
        exact ⟨τ_r, t_r, h1, h2, h3, by omega, h5, h6, h7, h8, h9⟩ }

/-- Helper: exact payout + pool conservation extracted from `SettlementPost` + `compute_xleg_payoff`
    + `plan_settle_shortfall` (ZERO unfolding of `plan_settle_xmatch` / `plan_settle_xclaim`!). -/
theorem settle_post_accounting {m : CoreXMatch} {p : CoreXPool} {psf psf' : CoreXPoolShortfall}
    {msf msf' : CoreXMatchShortfall} {o : XOutcomeCore} {is_p1 : Bool}
    {stake signed tr initPool : ℕ} {bps : Std.U16} {pl pr xl xr newly_owed : Std.U64}
    {plan : SettleXMatchPlan}
    (_hp1 : bitIsP1 m.flags = is_p1)
    (hst : m.stake_lamports.val = stake)
    (htr : m.tranche_lamports.val = tr)
    (htr_le : tr ≤ signed)
    (hpend : msf.pending_shortfall_lamports.val = signed - tr)
    (hinit : p.free_lamports.val + p.locked_lamports.val = initPool)
    (hsp : SettlementPost m p o pl pr xl xr plan)
    (hpay_eq : compute_xleg_payoff o is_p1 m.stake_lamports m.tranche_lamports bps =
      ok (core.result.Result.Ok plan.split))
    (hsf : plan_settle_shortfall psf msf plan.outcome is_p1 =
      ok (core.result.Result.Ok (psf', msf', newly_owed))) :
    plan.outcome = o ∧
    (isWinAllBool o is_p1 = true →
      plan.split.to_player.val + newly_owed.val = stake + signed ∧
      plan.split.to_pool_reimburse.val = 0 ∧
      plan.pool.free_lamports.val + plan.pool.locked_lamports.val + tr = initPool ∧
      newly_owed.val = signed - tr) ∧
    (isLoseAllBool o is_p1 = true →
      plan.split.to_player.val = 0 ∧ newly_owed.val = 0 ∧
      plan.split.to_pool_reimburse.val = stake ∧
      plan.pool.free_lamports.val + plan.pool.locked_lamports.val = initPool + stake) ∧
    (isWinAllBool o is_p1 = false →
      plan.split.to_player.val ≤ stake ∧ newly_owed.val = 0 ∧
      initPool ≤ plan.pool.free_lamports.val + plan.pool.locked_lamports.val) := by
  have hpay := ok_val_of_res_spec
    (compute_xleg_payoff_spec o is_p1 m.stake_lamports m.tranche_lamports bps) hpay_eq
  rcases hsp with ⟨_, ho_eq, hle_lock, hlock', hfree', _, _, _, _, _, _, _, _, _, _, _, _, _⟩
  rw [ho_eq] at hsf
  obtain ⟨_, _, _, _, _, hno_win, hno_nwin⟩ :=
    ok_val_of_res_spec (plan_settle_shortfall_spec psf msf o is_p1) hsf
  have h0v : (0#u64 : Std.U64).val = 0 := by decide
  refine ⟨ho_eq, ?_, ?_, ?_⟩
  · intro hw
    have hno : newly_owed = msf.pending_shortfall_lamports := hno_win hw
    obtain ⟨htp, _, _, hreim, hrel⟩ := hpay.2.2.2.2.2.1 hw
    rw [hno]; omega
  · intro hl
    have hnw : isWinAllBool o is_p1 = false := by
      cases hw : isWinAllBool o is_p1 with
      | false => rfl
      | true => exact False.elim ((win_all_lose_all_duality o is_p1).2.2.1 ⟨hw, hl⟩)
    have hno : newly_owed = 0#u64 := hno_nwin hnw
    obtain ⟨htp, _, _, hreim, hrel⟩ := hpay.2.2.2.2.2.2.2.1 hl
    rw [hno]; omega
  · intro hnw
    have hno : newly_owed = 0#u64 := hno_nwin hnw
    have hrel := (hpay.2.2.2.2.2.2.1 hnw).1
    have hcons := hpay.2.2.2.2.1
    rw [hno]; omega

/-- Fast WP spec extracting `compute_xleg_payoff` equality directly from `plan_settle_xmatch`. -/
theorem plan_settle_xmatch_split_spec
    (m : CoreXMatch) (pool : CoreXPool) (outcome_kind step_count : Std.U8) (o_exp : XOutcomeCore)
    (now : Std.I64) (bps : Std.U16) (tfin : Bool) (pl pr xl xr : Std.U64)
    (hcode : outcome_from_u8 outcome_kind = ok (some o_exp)) :
    plan_settle_xmatch m pool outcome_kind step_count now bps tfin pl pr xl xr
      ⦃ resPost fun plan =>
        compute_xleg_payoff o_exp (bitIsP1 m.flags) m.stake_lamports m.tranche_lamports bps =
          ok (core.result.Result.Ok plan.split) ⦄ := by
  have hval_spec : validate_terminal_outcome outcome_kind step_count ⦃ resPost fun o => o = o_exp ⦄ :=
    WP.spec_mono (validate_terminal_outcome_spec outcome_kind step_count) (resPost_mono fun o ho => by
      have h1 := ho.1; rw [hcode] at h1; exact (Option.some.inj (ok_inj h1)).symm)
  unfold plan_settle_xmatch
  cases hst : m.status with
  | None | Funded | Settled | ClaimSettled | RefundedNoCert | RefundedTimeout =>
    simp [bind_ok, uncurry]
  | Locked =>
    simp only [bind_ok, uncurry, ↓reduceIte]
    step_res hval_spec; intro o rfl
    rw [flag_is_p1_spec, can_settle_xmatch_spec]
    simp only [bind_ok, ↓reduceIte, is_xleg_lose_all_spec]
    cases isLoseAllBool o (bitIsP1 m.flags) with
    | true =>
      simp only [↓reduceIte]
      exact plan_execute_settlement_split_spec _ pool o bps tfin pl pr xl xr
    | false =>
      simp only [Bool.false_eq_true, ↓reduceIte]
      step_res (effective_rebuttal_close_deadline_spec _); intro ed _
      by_cases hgt : now > ed
      · simp [hgt]
      · simp only [hgt, ↓reduceIte]
        exact plan_execute_settlement_split_spec _ pool o bps tfin pl pr xl xr
  | Claiming =>
    simp only [bind_ok, uncurry, ↓reduceIte]
    step_res hval_spec; intro o rfl
    rw [flag_is_p1_spec, can_settle_xmatch_spec]
    simp only [bind_ok]
    cases m.local_equivocated with
    | true =>
      simp only [Bool.not_true, Bool.false_eq_true, ↓reduceIte, is_xleg_lose_all_spec, bind_ok]
      cases isLoseAllBool o (bitIsP1 m.flags) with
      | false => simp
      | true =>
        simp only [↓reduceIte]
        exact plan_execute_settlement_split_spec _ pool o bps tfin pl pr xl xr
    | false =>
      simp only [Bool.not_false, ↓reduceIte, is_xleg_lose_all_spec, bind_ok]
      cases isLoseAllBool o (bitIsP1 m.flags) with
      | true =>
        simp only [↓reduceIte]
        exact plan_execute_settlement_split_spec _ pool o bps tfin pl pr xl xr
      | false =>
        simp only [Bool.false_eq_true, ↓reduceIte]
        step_res (effective_rebuttal_close_deadline_spec _); intro ed _
        by_cases hgt : now > ed
        · simp [hgt]
        · simp only [hgt, ↓reduceIte]
          exact plan_execute_settlement_split_spec _ pool o bps tfin pl pr xl xr

/-- Fast WP spec extracting `compute_xleg_payoff` equality directly from `plan_settle_xclaim`. -/
theorem plan_settle_xclaim_split_spec
    (m : CoreXMatch) (pool : CoreXPool) (o_exp : XOutcomeCore) (now : Std.I64)
    (bps : Std.U16) (tfin : Bool) (pl pr xl xr : Std.U64)
    (hbo : outcome_from_u8 m.best_outcome_kind = ok (some o_exp)) :
    plan_settle_xclaim m pool now bps tfin pl pr xl xr
      ⦃ resPost fun plan =>
        compute_xleg_payoff o_exp (bitIsP1 m.flags) m.stake_lamports m.tranche_lamports bps =
          ok (core.result.Result.Ok plan.split) ⦄ := by
  unfold plan_settle_xclaim
  cases m.status with
  | None | Funded | Locked | Settled | ClaimSettled | RefundedNoCert | RefundedTimeout =>
    simp [bind_ok]
  | Claiming =>
    simp only [bind_ok, ↓reduceIte]
    cases m.local_equivocated <;> cases m.counter_equivocated
    · simp only [Bool.false_eq_true, ↓reduceIte, bind_ok]
      by_cases hle : now <= m.claim_window_end
      · simp [hle]
      · simp only [hle, ↓reduceIte, hbo, core.option.Option.ok_or,
          core.result.Result.Insts.CoreOpsTry.branch, bind_ok]
        exact plan_execute_settlement_split_spec _ pool o_exp bps tfin pl pr xl xr
    · simp only [Bool.false_eq_true, ↓reduceIte, bind_ok]
      by_cases hle : now <= m.claim_window_end
      · simp [hle]
      · simp only [hle, ↓reduceIte, hbo, core.option.Option.ok_or,
          core.result.Result.Insts.CoreOpsTry.branch, bind_ok]
        exact plan_execute_settlement_split_spec _ pool o_exp bps tfin pl pr xl xr
    · simp only [↓reduceIte, bind_ok, hbo,
        core.option.Option.ok_or, core.result.Result.Insts.CoreOpsTry.branch]
      exact plan_execute_settlement_split_spec _ pool o_exp bps tfin pl pr xl xr
    · simp only [not_true_eq_false, decide_false, Bool.false_eq_true, ↓reduceIte, bind_ok]
      by_cases hle : now <= m.claim_window_end
      · simp [hle]
      · simp only [hle, ↓reduceIte, hbo, core.option.Option.ok_or,
          core.result.Result.Insts.CoreOpsTry.branch, bind_ok]
        exact plan_execute_settlement_split_spec _ pool o_exp bps tfin pl pr xl xr

/-- Helper: `LegInv` step preservation for `open_xclaim` (symmetric for both legs!). -/
theorem legInv_open_claim {cfg : AsyncMatchConfig} {is_p1 : Bool}
    {stake signed tr initPool maxW : ℕ} {m m' : CoreXMatch} {p : CoreXPool} {msf : CoreXMatchShortfall}
    {pub_cp : List PublishedCp} {pub_eq : Option PublishedEq} {pub_oc : Option PublishedOC}
    {pub_down : List PublishedDowngrade}
    {term : Option (XOutcomeCore × ℤ × ℤ)} {ref : Option (ℤ × ℤ)}
    {pay owed reimb : ℕ} {τ : ℤ} {cp : CoreCheckpoint} {now : Std.I64}
    (hinv : LegInv cfg is_p1 stake signed tr initPool maxW m p msf
      pub_cp pub_eq pub_oc pub_down term ref pay owed reimb τ)
    (hvalid : cfg.ValidCp cp)
    (hclk : now.val = (if is_p1 then cfg.cm.clockA τ else cfg.cm.clockB τ))
    (hop : plan_open_xclaim m p cp now = ok (core.result.Result.Ok m')) :
    LegInv cfg is_p1 stake signed tr initPool maxW m' p msf
      ({ cp := cp, τ_pub := τ, t_local := now.val, prev_step := 0 } :: pub_cp) pub_eq pub_oc pub_down
      term ref pay owed reimb τ := by
  have hsp := ok_val_of_res_spec (plan_open_xclaim_spec m p cp now) hop
  obtain ⟨hst, hleq, hstep, hdisp, hbr⟩ := plan_open_xclaim_branch_provenance m m' p cp now hop
  have hlc := hinv.locked_clean hst
  have hm_md := hinv.md_eq; have hm_w := hinv.w_eq; have hm_cwe := hinv.cwe_eq
  have hm_p1 := hinv.is_p1_eq
  have hm'_st : m'.status = XMatchStatusCore.Claiming := hsp.2.2.2.2.1
  have hm'_bs : m'.best_step_count = cp.step_count := hsp.2.2.2.2.2.1
  have hm'_bo_ok : outcome_from_u8 m'.best_outcome_kind = ok (some (deriveCp cp)) := hsp.2.2.2.2.2.2.2.1
  have hm'_p1 : bitIsP1 m'.flags = is_p1 := by rw [hsp.2.2.2.2.2.2.2.2.1, hm_p1]
  have hm'_leq : m'.local_equivocated = false := by rw [hsp.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.1, hleq]
  have hm'_ceq : m'.counter_equivocated = false := by
    rw [hsp.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2, hlc.2.1]
  refine
    { is_p1_eq := hm'_p1
      md_eq := by rw [hsp.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.1, hm_md]
      w_eq := by rw [hsp.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.1, hm_w]
      cwe_eq := by rw [hsp.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.1, hm_cwe]
      stake_eq := by rw [hsp.2.2.2.2.2.2.2.2.2.2.2.2.2.1, hinv.stake_eq]
      tr_eq := by rw [hsp.2.2.2.2.2.2.2.2.2.2.2.2.2.2.1, hinv.tr_eq]
      maxw_eq := hinv.maxw_eq, skew_eq := hinv.skew_eq
      status_valid := Or.inr (Or.inl hm'_st)
      cp_valid := by
        intro e he
        rcases List.mem_cons.mp he with rfl | hmem
        · exact ⟨hvalid, hstep, hclk, le_refl _, by dsimp only; omega⟩
        · exact hinv.cp_valid e hmem
      eq_valid := hinv.eq_valid, oc_valid := hinv.oc_valid, down_valid := hinv.down_valid
      locked_clean := fun h => by rw [hm'_st] at h; cases h
      claiming_clean := fun _ => ⟨hlc.2.2.1, hlc.2.2.2.1, hlc.2.2.2.2.1, hlc.2.2.2.2.2⟩
      claim_prov := fun _ => by
        refine ⟨deriveCp cp, hm'_bo_ok, (fun h => by rw [hm'_leq] at h; cases h),
          (fun _ h => by rw [hm'_ceq] at h; cases h), fun _ _ => ⟨by rw [hm'_bs]; exact hstep,
            Or.inl ⟨{ cp := cp, τ_pub := τ, t_local := now.val, prev_step := 0 }, List.mem_cons_self,
            hm'_bs.symm, ?_, ?_⟩⟩⟩
        · intro hw
          rcases hbr with hin | ⟨_, hnw, _, _⟩
          · rw [hm_md, hm_w] at hin; exact ⟨rfl, hin⟩
          · rw [hm_p1] at hnw; change isWinAllBool (deriveCp cp) is_p1 = false at hnw
            rw [hw] at hnw; cases hnw
        · intro hnl
          rcases hbr with hin | ⟨hlos, _, _, _⟩
          · rw [hm_md, hm_w] at hin
            refine ⟨?_, Or.inl (by dsimp only; nlinarith)⟩
            have h1 := (opposite_leg_win_lose_iff (deriveCp cp) is_p1).2.1
            cases hw' : isWinAllBool (deriveCp cp) (!is_p1) with
            | false => rfl
            | true => have := h1.mpr hw'; rw [hnl] at this; cases this
          · rw [hm_p1] at hlos; change isLoseAllBool (deriveCp cp) is_p1 = true at hlos
            rw [hnl] at hlos; cases hlos
      settled_prov := fun h => by rw [hm'_st] at h; cases h
      claim_settled_prov := fun h => by rw [hm'_st] at h; cases h
      refund_prov := fun h => by rw [hm'_st] at h; cases h }

/-- Helper: `LegInv` step preservation for `supersede_xclaim` (symmetric for both legs!). -/
theorem legInv_supersede_claim {cfg : AsyncMatchConfig} {is_p1 : Bool}
    {stake signed tr initPool maxW : ℕ} {m m' : CoreXMatch} {p : CoreXPool} {msf : CoreXMatchShortfall}
    {pub_cp : List PublishedCp} {pub_eq : Option PublishedEq} {pub_oc : Option PublishedOC}
    {pub_down : List PublishedDowngrade}
    {term : Option (XOutcomeCore × ℤ × ℤ)} {ref : Option (ℤ × ℤ)}
    {pay owed reimb : ℕ} {τ : ℤ} {cp : CoreCheckpoint} {now : Std.I64}
    (hinv : LegInv cfg is_p1 stake signed tr initPool maxW m p msf
      pub_cp pub_eq pub_oc pub_down term ref pay owed reimb τ)
    (hvalid : cfg.ValidCp cp)
    (hclk : now.val = (if is_p1 then cfg.cm.clockA τ else cfg.cm.clockB τ))
    (hsup : plan_supersede_xclaim m cp now = ok (core.result.Result.Ok m')) :
    LegInv cfg is_p1 stake signed tr initPool maxW m' p msf
      ({ cp := cp, τ_pub := τ, t_local := now.val, prev_step := m.best_step_count.val } :: pub_cp)
      pub_eq pub_oc pub_down term ref pay owed reimb τ := by
  have hsp := ok_val_of_res_spec (plan_supersede_xclaim_spec m cp now) hsup
  obtain ⟨prev_o, o', hprev_eq, ho'_code, ho'_ok, hin, hout⟩ :=
    plan_supersede_xclaim_branch_provenance m m' cp now hsup
  have hst : m.status = XMatchStatusCore.Claiming := hsp.1
  have hleq : m.local_equivocated = false := hsp.2.1
  have hne_eq : m.best_step_count ≠ EQUIVOCATION_FINAL_STEP := hsp.2.2.1
  have hlt_step : m.best_step_count.val < cp.step_count.val := hsp.2.2.2.1
  have hstep : cp.step_count.val ≤ 4 := hsp.2.2.2.2.1
  have hdisp := hsp.2.2.2.2.2.1
  have hm'_st : m'.status = XMatchStatusCore.Claiming := hsp.2.2.2.2.2.2.1
  have hm'_bs : m'.best_step_count = cp.step_count := hsp.2.2.2.2.2.2.2.1
  have hcc := hinv.claiming_clean hst
  obtain ⟨o_old, ho_old_ok, _, hceq_old, hcp_old⟩ := hinv.claim_prov (Or.inl hst)
  have hceq : m.counter_equivocated = false := by
    cases hc : m.counter_equivocated with
    | false => rfl
    | true =>
      obtain ⟨h255, _⟩ := hceq_old hleq hc
      exact False.elim (hne_eq h255)
  have ho_old_eq : o_old = prev_o := by
    rw [hprev_eq] at ho_old_ok
    have h1 := ok_inj ho_old_ok; injection h1 with h2; exact h2.symm
  subst ho_old_eq
  have hm_md := hinv.md_eq; have hm_w := hinv.w_eq; have hm_cwe := hinv.cwe_eq
  have hm_p1 := hinv.is_p1_eq
  have hm'_p1 : bitIsP1 m'.flags = is_p1 := by rw [hsp.2.2.2.2.2.2.2.2.2.1, hm_p1]
  have hm'_leq : m'.local_equivocated = false := by
    rw [hsp.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.1, hleq]
  have hm'_ceq : m'.counter_equivocated = false := by
    rw [hsp.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2, hceq]
  refine
    { is_p1_eq := hm'_p1
      md_eq := by rw [hsp.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.1, hm_md]
      w_eq := by rw [hsp.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.1, hm_w]
      cwe_eq := by rw [hsp.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.1, hm_cwe]
      stake_eq := by rw [hsp.2.2.2.2.2.2.2.2.2.2.2.2.1, hinv.stake_eq]
      tr_eq := by rw [hsp.2.2.2.2.2.2.2.2.2.2.2.2.2.1, hinv.tr_eq]
      maxw_eq := hinv.maxw_eq, skew_eq := hinv.skew_eq
      status_valid := Or.inr (Or.inl hm'_st)
      cp_valid := by
        intro e he
        rcases List.mem_cons.mp he with rfl | hmem
        · exact ⟨hvalid, hstep, hclk, le_refl _, by dsimp only; omega⟩
        · exact hinv.cp_valid e hmem
      eq_valid := hinv.eq_valid, oc_valid := hinv.oc_valid, down_valid := hinv.down_valid
      locked_clean := fun h => by rw [hm'_st] at h; cases h
      claiming_clean := fun _ => hcc
      claim_prov := fun _ => by
        refine ⟨o', ho'_ok, (fun h => by rw [hm'_leq] at h; cases h),
          (fun _ h => by rw [hm'_ceq] at h; cases h), fun _ _ => ⟨by rw [hm'_bs]; exact hstep,
            Or.inl ⟨{ cp := cp, τ_pub := τ, t_local := now.val, prev_step := m.best_step_count.val },
            List.mem_cons_self, hm'_bs.symm, ?_, ?_⟩⟩⟩
        · intro hw
          by_cases hle : now.val ≤ m.match_deadline.val +
              ((cp.step_count.val : ℤ) + 1) * (m.claim_window_secs.val : ℤ)
          · obtain ⟨ho_raw, _⟩ := hin hle
            rw [hm_md, hm_w] at hle
            exact ⟨ho_raw, hle⟩
          · obtain ⟨hnw, _⟩ := hout (by omega)
            rw [hm_p1] at hnw; rw [hw] at hnw; cases hnw
        · intro hnl
          by_cases hle : now.val ≤ m.match_deadline.val +
              ((cp.step_count.val : ℤ) + 1) * (m.claim_window_secs.val : ℤ)
          · obtain ⟨ho_raw, _⟩ := hin hle
            change o' = deriveCp cp at ho_raw
            rw [ho_raw] at hnl
            rw [hm_md, hm_w] at hle
            refine ⟨?_, Or.inl (by dsimp only; nlinarith)⟩
            have h1 := (opposite_leg_win_lose_iff (deriveCp cp) is_p1).2.1
            cases hw' : isWinAllBool (deriveCp cp) (!is_p1) with
            | false => rfl
            | true => have := h1.mpr hw'; rw [hnl] at this; cases this
          · obtain ⟨_, hbr⟩ := hout (by omega)
            rw [hm_p1] at hbr
            rcases hbr with ⟨hpw, hrnw, ho_raw⟩ | ⟨hlos, ho_raw, _, _⟩ | ⟨_, _, ho_cap, hrc⟩
            · -- Branch A (`prev_o = WinAll`, `raw = non-WinAll`, `o' = raw`):
              change o' = deriveCp cp at ho_raw
              rw [ho_raw] at hnl
              have hnw_opp : isWinAllBool (deriveCp cp) (!is_p1) = false := by
                have h1 := (opposite_leg_win_lose_iff (deriveCp cp) is_p1).2.1
                cases hw' : isWinAllBool (deriveCp cp) (!is_p1) with
                | false => rfl
                | true => have := h1.mpr hw'; rw [hnl] at this; cases this
              obtain ⟨_, hcp_cases⟩ := hcp_old hleq hceq
              rcases hcp_cases with ⟨e_prev, he_mem, he_step, he_win, _⟩ | ⟨hnw_old, _⟩
              · obtain ⟨he_eq, he_inw⟩ := he_win hpw
                refine ⟨hnw_opp, Or.inr ⟨e_prev, List.mem_cons_of_mem _ he_mem,
                  by rw [he_step], by rw [he_step]; exact hlt_step, by rw [← he_eq]; exact hpw, he_inw⟩⟩
              · rw [hpw] at hnw_old; cases hnw_old
            · -- Branch B (`LoseAll`): contradicts `hnl`!
              change o' = deriveCp cp at ho_raw
              change isLoseAllBool (deriveCp cp) is_p1 = true at hlos
              rw [ho_raw] at hnl; rw [hnl] at hlos; cases hlos
            · -- Branch C (`bitLateMirror = true`, `now ≤ D + 6*W`, `o' = capLateMirror true raw is_p1`):
              change o' = capLateMirror true (deriveCp cp) is_p1 at ho_cap
              have hnw_opp : isWinAllBool (deriveCp cp) (!is_p1) = false := by
                have h1 := (opposite_leg_win_lose_iff (deriveCp cp) is_p1).2.1
                cases hw' : isWinAllBool (deriveCp cp) (!is_p1) with
                | false => rfl
                | true =>
                  have hlos_raw : isLoseAllBool (deriveCp cp) is_p1 = true := h1.mpr hw'
                  have hcap_los : isLoseAllBool (capLateMirror true (deriveCp cp) is_p1) is_p1 = true := by
                    generalize deriveCp cp = r at hlos_raw ⊢
                    cases r <;> cases is_p1 <;>
                      simp [isLoseAllBool, capLateMirror, isWinAllBool] at hlos_raw ⊢
                  rw [ho_cap] at hnl; rw [hcap_los] at hnl; cases hnl
              rw [hm_md, hm_w, hm_cwe] at hrc
              exact ⟨hnw_opp, Or.inl (by dsimp only; omega)⟩
      settled_prov := fun h => by rw [hm'_st] at h; cases h
      claim_settled_prov := fun h => by rw [hm'_st] at h; cases h
      refund_prov := fun h => by rw [hm'_st] at h; cases h }

/-- Helper: `LegInv` step preservation for `counter_equivocation` (symmetric for both legs!). -/
theorem legInv_counter_equiv {cfg : AsyncMatchConfig} {is_p1 : Bool}
    {stake signed tr initPool maxW : ℕ} {m m' : CoreXMatch} {p : CoreXPool} {msf : CoreXMatchShortfall}
    {pub_cp : List PublishedCp} {pub_eq : Option PublishedEq} {pub_oc : Option PublishedOC}
    {pub_down : List PublishedDowngrade}
    {term : Option (XOutcomeCore × ℤ × ℤ)} {ref : Option (ℤ × ℤ)}
    {pay owed reimb : ℕ} {τ : ℤ} {step : Std.U8} {now : Std.I64}
    (hinv : LegInv cfg is_p1 stake signed tr initPool maxW m p msf
      pub_cp pub_eq pub_oc pub_down term ref pay owed reimb τ)
    (heq_pr : if is_p1 then cfg.EqProofB step else cfg.EqProofA step)
    (hclk : now.val = (if is_p1 then cfg.cm.clockA τ else cfg.cm.clockB τ))
    (hce : plan_counter_equivocation m step step true now = ok (core.result.Result.Ok m')) :
    LegInv cfg is_p1 stake signed tr initPool maxW m' p msf
      pub_cp (some { step := step, τ_pub := τ, t_local := now.val }) pub_oc pub_down
      term ref pay owed reimb τ := by
  have hsp := ok_val_of_res_spec (plan_counter_equivocation_spec m step step true now) hce
  have hact := hsp.1
  have hdisp := hsp.2.2.1
  have hstep := hsp.2.2.2.1
  have hm'_st : m'.status = XMatchStatusCore.Claiming := hsp.2.2.2.2.2.2.1
  have hm'_ceq : m'.counter_equivocated = true := hsp.2.2.2.2.2.2.2.1
  have hm'_leq : m'.local_equivocated = m.local_equivocated := hsp.2.2.2.2.2.2.2.2.1
  have hm'_bs : m'.best_step_count = EQUIVOCATION_FINAL_STEP := hsp.2.2.2.2.2.2.2.2.2.1
  have hm'_bo_ok : outcome_from_u8 m'.best_outcome_kind =
      ok (some (equivOutcome (bitIsP1 m.flags) m.local_equivocated true)) :=
    hsp.2.2.2.2.2.2.2.2.2.2.2.1
  have hm_p1 := hinv.is_p1_eq
  rw [hm_p1] at hm'_bo_ok
  have hm_md := hinv.md_eq; have hm_w := hinv.w_eq; have hm_cwe := hinv.cwe_eq
  have hact_clean : term = none ∧ ref = none ∧ msf.pending_shortfall_lamports.val = signed - tr ∧
      p.free_lamports.val + p.locked_lamports.val = initPool := by
    cases hst : m.status with
    | Locked => have h := hinv.locked_clean hst; exact ⟨h.2.2.1, h.2.2.2.1, h.2.2.2.2.1, h.2.2.2.2.2⟩
    | Claiming => exact hinv.claiming_clean hst
    | None | Funded | Settled | ClaimSettled | RefundedNoCert | RefundedTimeout =>
      simp [isActiveLockedStatus, hst] at hact
  refine
    { is_p1_eq := by rw [hsp.2.2.2.2.2.2.2.2.2.2.2.2.2.2.1, hm_p1]
      md_eq := by rw [hsp.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.1, hm_md]
      w_eq := by rw [hsp.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2, hm_w]
      cwe_eq := by rw [hsp.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.1, hm_cwe]
      stake_eq := by rw [hsp.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.1, hinv.stake_eq]
      tr_eq := by rw [hsp.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.1, hinv.tr_eq]
      maxw_eq := hinv.maxw_eq, skew_eq := hinv.skew_eq
      status_valid := Or.inr (Or.inl hm'_st)
      cp_valid := hinv.cp_valid
      eq_valid := by
        intro eq heq; injection heq with h; subst h
        exact ⟨heq_pr, hstep, hclk, le_refl _, by dsimp only; omega⟩
      oc_valid := hinv.oc_valid, down_valid := hinv.down_valid
      locked_clean := fun h => by rw [hm'_st] at h; cases h
      claiming_clean := fun _ => hact_clean
      claim_prov := fun _ => by
        refine ⟨equivOutcome is_p1 m.local_equivocated true, hm'_bo_ok, ?_, ?_,
          (fun _ hc => by rw [hm'_ceq] at hc; cases hc)⟩
        · intro hleq'
          have hleq_m : m.local_equivocated = true := by rw [← hm'_leq, hleq']
          refine ⟨?_, (fun hf => by rw [hm'_ceq] at hf; cases hf), fun _ => ⟨_, rfl⟩⟩
          rw [hleq_m]; cases is_p1 <;> decide
        · intro hleq' _
          have hleq_m : m.local_equivocated = false := by rw [← hm'_leq, hleq']
          refine ⟨hm'_bs, Or.inl ?_, ⟨_, rfl⟩⟩
          rw [hleq_m]; cases is_p1 <;> decide
      settled_prov := fun h => by rw [hm'_st] at h; cases h
      claim_settled_prov := fun h => by rw [hm'_st] at h; cases h
      refund_prov := fun h => by rw [hm'_st] at h; cases h }

/-- Helper: `LegInv` step preservation for `local_equivocation` (symmetric for both legs!). -/
theorem legInv_local_equiv {cfg : AsyncMatchConfig} {is_p1 : Bool}
    {stake signed tr initPool maxW : ℕ} {m m' : CoreXMatch} {p : CoreXPool} {msf : CoreXMatchShortfall}
    {pub_cp : List PublishedCp} {pub_eq : Option PublishedEq} {pub_oc : Option PublishedOC}
    {pub_down : List PublishedDowngrade}
    {term : Option (XOutcomeCore × ℤ × ℤ)} {ref : Option (ℤ × ℤ)}
    {pay owed reimb : ℕ} {τ : ℤ} {step : Std.U8}
    (hinv : LegInv cfg is_p1 stake signed tr initPool maxW m p msf
      pub_cp pub_eq pub_oc pub_down term ref pay owed reimb τ)
    (hle : plan_local_equivocation m step step true = ok (core.result.Result.Ok m')) :
    LegInv cfg is_p1 stake signed tr initPool maxW m' p msf
      pub_cp pub_eq pub_oc pub_down term ref pay owed reimb τ := by
  have hsp := ok_val_of_res_spec (plan_local_equivocation_spec m step step true) hle
  have hact := hsp.1
  have hleq_old := hsp.2.1
  have hm'_st : m'.status = XMatchStatusCore.Claiming := hsp.2.2.2.2.2.1
  have hm'_leq : m'.local_equivocated = true := hsp.2.2.2.2.2.2.1
  have hm'_ceq : m'.counter_equivocated = m.counter_equivocated := hsp.2.2.2.2.2.2.2.1
  have hm'_bo_ok : outcome_from_u8 m'.best_outcome_kind =
      ok (some (equivOutcome (bitIsP1 m.flags) true m.counter_equivocated)) :=
    hsp.2.2.2.2.2.2.2.2.2.2.1
  have hm_p1 := hinv.is_p1_eq
  rw [hm_p1] at hm'_bo_ok
  have hact_clean : term = none ∧ ref = none ∧ msf.pending_shortfall_lamports.val = signed - tr ∧
      p.free_lamports.val + p.locked_lamports.val = initPool := by
    cases hst : m.status with
    | Locked => have h := hinv.locked_clean hst; exact ⟨h.2.2.1, h.2.2.2.1, h.2.2.2.2.1, h.2.2.2.2.2⟩
    | Claiming => exact hinv.claiming_clean hst
    | None | Funded | Settled | ClaimSettled | RefundedNoCert | RefundedTimeout =>
      simp [isActiveLockedStatus, hst] at hact
  have hceq_pub : m.counter_equivocated = true → ∃ eq, pub_eq = some eq := by
    intro hc
    cases hst : m.status with
    | Locked => have := (hinv.locked_clean hst).2.1; rw [hc] at this; cases this
    | Claiming =>
      obtain ⟨_, _, _, hcb, _⟩ := hinv.claim_prov (Or.inl hst)
      exact (hcb hleq_old hc).2.2
    | None | Funded | Settled | ClaimSettled | RefundedNoCert | RefundedTimeout =>
      simp [isActiveLockedStatus, hst] at hact
  refine
    { is_p1_eq := by rw [hsp.2.2.2.2.2.2.2.2.2.2.2.2.2.1, hm_p1]
      md_eq := by rw [hsp.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.1, hinv.md_eq]
      w_eq := by rw [hsp.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2, hinv.w_eq]
      cwe_eq := by rw [hsp.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.1, hinv.cwe_eq]
      stake_eq := by rw [hsp.2.2.2.2.2.2.2.2.2.2.2.2.2.2.1, hinv.stake_eq]
      tr_eq := by rw [hsp.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.1, hinv.tr_eq]
      maxw_eq := hinv.maxw_eq, skew_eq := hinv.skew_eq
      status_valid := Or.inr (Or.inl hm'_st)
      cp_valid := hinv.cp_valid, eq_valid := hinv.eq_valid, oc_valid := hinv.oc_valid
      down_valid := hinv.down_valid
      locked_clean := fun h => by rw [hm'_st] at h; cases h
      claiming_clean := fun _ => hact_clean
      claim_prov := fun _ => by
        refine ⟨equivOutcome is_p1 true m.counter_equivocated, hm'_bo_ok, ?_,
          (fun hf => by rw [hm'_leq] at hf; cases hf), (fun hf => by rw [hm'_leq] at hf; cases hf)⟩
        intro _
        refine ⟨by cases is_p1 <;> cases m.counter_equivocated <;> decide,
          fun hcf => by rw [hm'_ceq] at hcf; rw [hcf]; cases is_p1 <;> decide,
          fun hct => hceq_pub (by rw [← hm'_ceq, hct])⟩
      settled_prov := fun h => by rw [hm'_st] at h; cases h
      claim_settled_prov := fun h => by rw [hm'_st] at h; cases h
      refund_prov := fun h => by rw [hm'_st] at h; cases h }

/-- Helper: `LegInv` step preservation for `downgrade_claim` (`plan_downgrade_xclaim_with_cert`). -/
theorem legInv_downgrade_claim {cfg : AsyncMatchConfig} {is_p1 : Bool}
    {stake signed tr initPool maxW : ℕ} {m m' : CoreXMatch} {p : CoreXPool} {msf : CoreXMatchShortfall}
    {pub_cp : List PublishedCp} {pub_eq : Option PublishedEq} {pub_oc : Option PublishedOC}
    {pub_down : List PublishedDowngrade}
    {term : Option (XOutcomeCore × ℤ × ℤ)} {ref : Option (ℤ × ℤ)}
    {pay owed reimb : ℕ} {τ : ℤ} {o : XOutcomeCore} {step : Std.U8} {now : Std.I64}
    (hinv : LegInv cfg is_p1 stake signed tr initPool maxW m p msf
      pub_cp pub_eq pub_oc pub_down term ref pay owed reimb τ)
    (hvalid : cfg.ValidOC o step)
    (hclk : now.val = (if is_p1 then cfg.cm.clockA τ else cfg.cm.clockB τ))
    (hpast : cfg.D + 6 * (cfg.W : ℤ) < now.val)
    (hdown : plan_downgrade_xclaim_with_cert m (outcomeCode o) step =
      ok (core.result.Result.Ok m')) :
    LegInv cfg is_p1 stake signed tr initPool maxW m' p msf
      pub_cp pub_eq pub_oc
      ({ outcome := o, step := step, τ_pub := τ, t_local := now.val,
         prev_step := m.best_step_count.val } :: pub_down)
      term ref pay owed reimb τ := by
  obtain ⟨hst, hleq, ⟨o1, prev_o, ho1, _, hprev, hpw, hnl, hnw, _, hm'_bo⟩,
    hm'_st, hm'_lt4, hm'_ge4, _, hm'_fl, hm'_sk, hm'_tr, _, hm'_md, _, hm'_cwe, hm'_w,
    hm'_leq, hm'_ceq⟩ := ok_val_of_res_spec (plan_downgrade_xclaim_with_cert_spec m (outcomeCode o) step) hdown
  have hcode : outcome_from_u8 (outcomeCode o) = ok (some o) :=
    (outcome_u8_bijection (outcomeCode o) o).mpr (outcome_to_u8_spec o)
  have ho_eq : o1 = o := by
    rw [hcode] at ho1; exact (Option.some.inj (ok_inj ho1)).symm
  subst o1
  have hm_p1 := hinv.is_p1_eq
  rw [hm_p1] at hpw hnl hnw
  have hcc := hinv.claiming_clean hst
  obtain ⟨o_old, ho_old_ok, _, hceq_old, hcp_old⟩ := hinv.claim_prov (Or.inl hst)
  have ho_old_eq : o_old = prev_o := by
    rw [hprev] at ho_old_ok; exact (Option.some.inj (ok_inj ho_old_ok)).symm
  subst ho_old_eq
  let d_new : PublishedDowngrade :=
    { outcome := o, step := step, τ_pub := τ, t_local := now.val, prev_step := m.best_step_count.val }
  have hterm4 : (TERMINAL_STEP_COUNT : Std.U8).val = 4 := by unfold TERMINAL_STEP_COUNT; decide
  refine
    { is_p1_eq := by rw [hm'_fl, hm_p1]
      md_eq := by rw [hm'_md, hinv.md_eq]
      w_eq := by rw [hm'_w, hinv.w_eq]
      cwe_eq := by rw [hm'_cwe, hinv.cwe_eq]
      stake_eq := by rw [hm'_sk, hinv.stake_eq]
      tr_eq := by rw [hm'_tr, hinv.tr_eq]
      maxw_eq := hinv.maxw_eq, skew_eq := hinv.skew_eq
      status_valid := Or.inr (Or.inl hm'_st)
      cp_valid := hinv.cp_valid, eq_valid := hinv.eq_valid, oc_valid := hinv.oc_valid
      down_valid := by
        intro d hd
        rcases List.mem_cons.mp hd with rfl | hmem
        · exact ⟨hvalid, hclk, le_refl _, hpast⟩
        · exact hinv.down_valid d hmem
      locked_clean := fun h => by rw [hm'_st] at h; cases h
      claiming_clean := fun _ => hcc
      claim_prov := fun _ => by
        refine ⟨o, hm'_bo, (fun h => by rw [hm'_leq] at h; cases h), ?_, ?_⟩
        · intro _ hceq'
          have hceq_m : m.counter_equivocated = true := by rw [← hm'_ceq, hceq']
          obtain ⟨h255, _, heq_ex⟩ := hceq_old hleq hceq_m
          have hge4 : 4 ≤ m.best_step_count.val := by
            rw [h255]; unfold EQUIVOCATION_FINAL_STEP; decide
          exact ⟨by rw [hm'_ge4 hge4, h255],
            Or.inr ⟨d_new, List.mem_cons_self, rfl, hvalid, hnw, hnl⟩, heq_ex⟩
        · intro _ hceq'
          have hceq_m : m.counter_equivocated = false := by rw [← hm'_ceq, hceq']
          obtain ⟨hbs_le4, hcp_cases⟩ := hcp_old hleq hceq_m
          have hbs'_le4 : m'.best_step_count.val ≤ 4 := by
            by_cases hlt : m.best_step_count.val < 4
            · rw [hm'_lt4 hlt, hterm4]
            · rw [hm'_ge4 (by omega)]; exact hbs_le4
          rcases hcp_cases with ⟨e_prev, he_mem, he_step, he_win, _⟩ | ⟨hnw_old, _⟩
          · obtain ⟨he_eq, he_inw⟩ := he_win hpw
            exact ⟨hbs'_le4, Or.inr ⟨hnw, hnl, d_new, List.mem_cons_self, e_prev, he_mem,
              rfl, hvalid, by rw [he_step], by rw [← he_eq]; exact hpw, he_inw⟩⟩
          · rw [hpw] at hnw_old; cases hnw_old
      settled_prov := fun h => by rw [hm'_st] at h; cases h
      claim_settled_prov := fun h => by rw [hm'_st] at h; cases h
      refund_prov := fun h => by rw [hm'_st] at h; cases h }

/-- Helper: `LegInv` step preservation for `settle_oc` (`plan_settle_xmatch`) — ZERO side assumptions!
    `plan_settle_xmatch_spec` on patched `XchainCore.lean` directly proves `now.val ≤ D + 6*W`! -/
theorem legInv_settle_oc {cfg : AsyncMatchConfig} {is_p1 : Bool}
    {stake signed tr initPool maxW : ℕ} {m : CoreXMatch} {p : CoreXPool}
    {psf psf' : CoreXPoolShortfall} {msf msf' : CoreXMatchShortfall}
    {pub_cp : List PublishedCp} {pub_eq : Option PublishedEq} {pub_oc : Option PublishedOC}
    {pub_down : List PublishedDowngrade}
    {term : Option (XOutcomeCore × ℤ × ℤ)} {ref : Option (ℤ × ℤ)}
    {pay owed reimb : ℕ} {τ : ℤ} {o : XOutcomeCore} {step : Std.U8} {now : Std.I64}
    {bps : Std.U16} {tfin : Bool} {pl pr xl xr newly_owed : Std.U64} {plan : SettleXMatchPlan}
    (hinv : LegInv cfg is_p1 stake signed tr initPool maxW m p msf
      pub_cp pub_eq pub_oc pub_down term ref pay owed reimb τ)
    (htr_le : tr ≤ signed)
    (hvalid : cfg.ValidOC o step)
    (hclk : now.val = (if is_p1 then cfg.cm.clockA τ else cfg.cm.clockB τ))
    (hset : plan_settle_xmatch m p (outcomeCode o) step now bps tfin pl pr xl xr =
      ok (core.result.Result.Ok plan))
    (hsf : plan_settle_shortfall psf msf plan.outcome is_p1 =
      ok (core.result.Result.Ok (psf', msf', newly_owed))) :
    LegInv cfg is_p1 stake signed tr initPool maxW plan.xmatch plan.pool msf'
      pub_cp pub_eq (some { outcome := plan.outcome, step := step, τ_pub := τ, t_local := now.val })
      pub_down (some (plan.outcome, τ, now.val)) none
      plan.split.to_player.val newly_owed.val plan.split.to_pool_reimburse.val τ := by
  have hsp := ok_val_of_res_spec
    (plan_settle_xmatch_spec m p (outcomeCode o) step now bps tfin pl pr xl xr) hset
  have hcode : outcome_from_u8 (outcomeCode o) = ok (some o) :=
    (outcome_u8_bijection (outcomeCode o) o).mpr (outcome_to_u8_spec o)
  have ho_eq : plan.outcome = o := by
    have h1 := hsp.2.1; rw [hcode] at h1
    have h2 := ok_inj h1; injection h2 with h3; exact h3.symm
  have hact_clean : msf.pending_shortfall_lamports.val = signed - tr ∧
      p.free_lamports.val + p.locked_lamports.val = initPool := by
    cases hst : m.status with
    | Locked => have h := hinv.locked_clean hst; exact ⟨h.2.2.2.2.1, h.2.2.2.2.2⟩
    | Claiming => have h := hinv.claiming_clean hst; exact ⟨h.2.2.1, h.2.2.2⟩
    | None | Funded | Settled | ClaimSettled | RefundedNoCert | RefundedTimeout =>
      simp [isActiveLockedStatus, hst] at hsp
  have hpay_eq := ok_val_of_res_spec
    (plan_settle_xmatch_split_spec m p (outcomeCode o) step o now bps tfin pl pr xl xr hcode) hset
  rw [hinv.is_p1_eq] at hpay_eq
  obtain ⟨_, hwin_acc, hlos_acc, hnwin_acc⟩ := settle_post_accounting
    (m := { m with status := XMatchStatusCore.Settled }) (p := p) (psf := psf) (msf := msf)
    (o := o) (is_p1 := is_p1) hinv.is_p1_eq hinv.stake_eq hinv.tr_eq htr_le
    hact_clean.1 hact_clean.2 (by rw [← ho_eq]; exact hsp.2.2.2.2) hpay_eq hsf
  have hbound_6w : isLoseAllBool plan.outcome is_p1 = false → now.val ≤ cfg.D + 6 * (cfg.W : ℤ) := by
    intro hnl
    have hle := hsp.2.2.2.1 (by rw [hinv.is_p1_eq]; exact hnl)
    rw [hinv.cwe_eq, hinv.md_eq, hinv.w_eq] at hle
    omega
  rcases hsp.2.2.2.2 with ⟨hxm, _, _, _, _, _, hmw, hsk, _⟩
  have hmd := hinv.md_eq; have hw := hinv.w_eq; have hcwe := hinv.cwe_eq
  refine
    { is_p1_eq := by rw [hxm]; exact hinv.is_p1_eq
      md_eq := by rw [hxm]; exact hmd
      w_eq := by rw [hxm]; exact hw
      cwe_eq := by rw [hxm]; exact hcwe
      stake_eq := by rw [hxm]; exact hinv.stake_eq
      tr_eq := by rw [hxm]; exact hinv.tr_eq
      maxw_eq := by rw [hmw]; exact hinv.maxw_eq
      skew_eq := by rw [hsk]; exact hinv.skew_eq
      status_valid := Or.inr (Or.inr (Or.inl (by rw [hxm])))
      cp_valid := hinv.cp_valid, eq_valid := hinv.eq_valid
      oc_valid := by
        intro oc hoc; injection hoc with h; subst h
        exact ⟨by rw [ho_eq]; exact hvalid, hclk, le_refl _, hbound_6w⟩
      down_valid := hinv.down_valid
      locked_clean := fun h => by rw [hxm] at h; cases h
      claiming_clean := fun h => by rw [hxm] at h; cases h
      claim_prov := fun h => by rw [hxm] at h; rcases h with h1 | h1 <;> cases h1
      settled_prov := fun _ =>
        ⟨plan.outcome, τ, now.val, { outcome := plan.outcome, step := step, τ_pub := τ, t_local := now.val },
          rfl, rfl, rfl, rfl, rfl, rfl,
          by rw [ho_eq]; exact hwin_acc, by rw [ho_eq]; exact hlos_acc, by rw [ho_eq]; exact hnwin_acc⟩
      claim_settled_prov := fun h => by rw [hxm] at h; cases h
      refund_prov := fun h => by rw [hxm] at h; cases h }

/-- Helper: `LegInv` step preservation for `settle_claim` (`plan_settle_xclaim`). -/
theorem legInv_settle_claim {cfg : AsyncMatchConfig} {is_p1 : Bool}
    {stake signed tr initPool maxW : ℕ} {m : CoreXMatch} {p : CoreXPool}
    {psf psf' : CoreXPoolShortfall} {msf msf' : CoreXMatchShortfall}
    {pub_cp : List PublishedCp} {pub_eq : Option PublishedEq} {pub_oc : Option PublishedOC}
    {pub_down : List PublishedDowngrade}
    {term : Option (XOutcomeCore × ℤ × ℤ)} {ref : Option (ℤ × ℤ)}
    {pay owed reimb : ℕ} {τ : ℤ} {now : Std.I64}
    {bps : Std.U16} {tfin : Bool} {pl pr xl xr newly_owed : Std.U64} {plan : SettleXMatchPlan}
    (hinv : LegInv cfg is_p1 stake signed tr initPool maxW m p msf
      pub_cp pub_eq pub_oc pub_down term ref pay owed reimb τ)
    (htr_le : tr ≤ signed)
    (hclk : now.val = (if is_p1 then cfg.cm.clockA τ else cfg.cm.clockB τ))
    (hset : plan_settle_xclaim m p now bps tfin pl pr xl xr = ok (core.result.Result.Ok plan))
    (hsf : plan_settle_shortfall psf msf plan.outcome is_p1 =
      ok (core.result.Result.Ok (psf', msf', newly_owed))) :
    LegInv cfg is_p1 stake signed tr initPool maxW plan.xmatch plan.pool msf'
      pub_cp pub_eq pub_oc pub_down (some (plan.outcome, τ, now.val)) none
      plan.split.to_player.val newly_owed.val plan.split.to_pool_reimburse.val τ := by
  have hsp := ok_val_of_res_spec (plan_settle_xclaim_spec m p now bps tfin pl pr xl xr) hset
  have hst : m.status = XMatchStatusCore.Claiming := hsp.1
  have hbo : outcome_from_u8 m.best_outcome_kind = ok (some plan.outcome) := hsp.2.1
  have htime := hsp.2.2.1
  have hcc := hinv.claiming_clean hst
  have hpay_eq := ok_val_of_res_spec
    (plan_settle_xclaim_split_spec m p plan.outcome now bps tfin pl pr xl xr hbo) hset
  rw [hinv.is_p1_eq] at hpay_eq
  obtain ⟨_, hwin_acc, hlos_acc, hnwin_acc⟩ := settle_post_accounting
    (m := { m with status := XMatchStatusCore.ClaimSettled }) (p := p) (psf := psf) (msf := msf)
    (o := plan.outcome) (is_p1 := is_p1) hinv.is_p1_eq hinv.stake_eq hinv.tr_eq htr_le
    hcc.2.2.1 hcc.2.2.2 hsp.2.2.2 hpay_eq hsf
  rcases hsp.2.2.2 with ⟨hxm, _, _, _, _, _, hmw, hsk, _⟩
  have hcwe := hinv.cwe_eq
  refine
    { is_p1_eq := by rw [hxm]; exact hinv.is_p1_eq
      md_eq := by rw [hxm]; exact hinv.md_eq
      w_eq := by rw [hxm]; exact hinv.w_eq
      cwe_eq := by rw [hxm]; exact hcwe
      stake_eq := by rw [hxm]; exact hinv.stake_eq
      tr_eq := by rw [hxm]; exact hinv.tr_eq
      maxw_eq := by rw [hmw]; exact hinv.maxw_eq
      skew_eq := by rw [hsk]; exact hinv.skew_eq
      status_valid := Or.inr (Or.inr (Or.inr (Or.inl (by rw [hxm]))))
      cp_valid := hinv.cp_valid, eq_valid := hinv.eq_valid, oc_valid := hinv.oc_valid
      down_valid := hinv.down_valid
      locked_clean := fun h => by rw [hxm] at h; cases h
      claiming_clean := fun h => by rw [hxm] at h; cases h
      claim_prov := fun _ => by
        rw [hxm]; exact hinv.claim_prov (Or.inl hst)
      settled_prov := fun h => by rw [hxm] at h; cases h
      claim_settled_prov := fun _ =>
        ⟨plan.outcome, τ, now.val, rfl, rfl, by rw [hxm]; exact hbo, hclk, le_refl _,
          by rw [hxm]; rcases htime with h1 | h2
             · exact Or.inl h1
             · exact Or.inr (by omega),
          hwin_acc, hlos_acc, hnwin_acc⟩
      refund_prov := fun h => by rw [hxm] at h; cases h }

/-- Helper: `LegInv` step preservation for `refund_timeout` (`plan_refund_xmatch`). -/
theorem legInv_refund_timeout {cfg : AsyncMatchConfig} {is_p1 : Bool}
    {stake signed tr initPool maxW : ℕ} {m : CoreXMatch} {p : CoreXPool}
    {msf msf' : CoreXMatchShortfall}
    {pub_cp : List PublishedCp} {pub_eq : Option PublishedEq} {pub_oc : Option PublishedOC}
    {pub_down : List PublishedDowngrade}
    {term : Option (XOutcomeCore × ℤ × ℤ)} {ref : Option (ℤ × ℤ)}
    {pay owed reimb : ℕ} {τ : ℤ} {now : Std.I64} {pl pr xl xr : Std.U64}
    {plan : RefundXMatchPlan}
    (hinv : LegInv cfg is_p1 stake signed tr initPool maxW m p msf
      pub_cp pub_eq pub_oc pub_down term ref pay owed reimb τ)
    (hclk : now.val = (if is_p1 then cfg.cm.clockA τ else cfg.cm.clockB τ))
    (href : plan_refund_xmatch m p RefundKindCore.Timeout now pl pr xl xr =
      ok (core.result.Result.Ok plan)) :
    LegInv cfg is_p1 stake signed tr initPool maxW plan.xmatch plan.pool msf'
      pub_cp pub_eq pub_oc pub_down none (some (τ, now.val)) plan.to_player.val 0 0 τ := by
  have hsp := ok_val_of_res_spec
    (plan_refund_xmatch_spec m p RefundKindCore.Timeout now pl pr xl xr) href
  obtain ⟨hst, hgt, hxm, _, _, _, _, hptot, _, hmw, hsk⟩ := hsp.2.2.2 rfl
  have hlc := hinv.locked_clean hst
  have hcwe := hinv.cwe_eq; have hskew := hinv.skew_eq
  refine
    { is_p1_eq := by rw [hxm]; exact hinv.is_p1_eq
      md_eq := by rw [hxm]; exact hinv.md_eq
      w_eq := by rw [hxm]; exact hinv.w_eq
      cwe_eq := by rw [hxm]; exact hcwe
      stake_eq := by rw [hxm]; exact hinv.stake_eq
      tr_eq := by rw [hxm]; exact hinv.tr_eq
      maxw_eq := by rw [hmw]; exact hinv.maxw_eq
      skew_eq := by rw [hsk]; exact hskew
      status_valid := Or.inr (Or.inr (Or.inr (Or.inr (by rw [hxm]))))
      cp_valid := hinv.cp_valid, eq_valid := hinv.eq_valid, oc_valid := hinv.oc_valid
      down_valid := hinv.down_valid
      locked_clean := fun h => by rw [hxm] at h; cases h
      claiming_clean := fun h => by rw [hxm] at h; cases h
      claim_prov := fun h => by rw [hxm] at h; rcases h with h1 | h1 <;> cases h1
      settled_prov := fun h => by rw [hxm] at h; cases h
      claim_settled_prov := fun h => by rw [hxm] at h; cases h
      refund_prov := fun _ =>
        ⟨τ, now.val, rfl, rfl, hclk, le_refl _, by omega,
          by rw [hsp.1, hinv.stake_eq], rfl, rfl, by rw [hptot, hlc.2.2.2.2.2]⟩ }

theorem asyncInit_inv {cfg : AsyncMatchConfig} {s : AsyncTwoLegState} (h : AsyncInit cfg s) :
    AsyncInv cfg s := by
  rcases h with ⟨hA_st, hB_st, hA_p1, hB_p1, _, _, hA_leq, hA_ceq, hB_leq, hB_ceq, _, _,
    hA_md, hB_md, hA_w, hB_w, hA_cwe, hB_cwe, hA_sk, hB_sk, hA_tr, hB_tr,
    hA_mw, hB_mw, hA_sw, hB_sw, hA_pt, hB_pt, hA_pd, hB_pd, _, _,
    hA_cp, hB_cp, hA_eq, hB_eq, hA_oc, hB_oc, hA_dn, hB_dn, hA_tm, hB_tm, hA_rf, hB_rf, _, _, _⟩
  exact
    { invA :=
        { is_p1_eq := hA_p1, md_eq := hA_md, w_eq := hA_w, cwe_eq := hA_cwe,
          stake_eq := hA_sk, tr_eq := hA_tr, maxw_eq := hA_mw, skew_eq := hA_sw,
          status_valid := Or.inl hA_st,
          cp_valid := (fun e he => by rw [hA_cp] at he; cases he),
          eq_valid := (fun eq heq => by rw [hA_eq] at heq; cases heq),
          oc_valid := (fun oc hoc => by rw [hA_oc] at hoc; cases hoc),
          down_valid := (fun d hd => by rw [hA_dn] at hd; cases hd),
          locked_clean := (fun _ => ⟨hA_leq, hA_ceq, hA_tm, hA_rf, hA_pd, hA_pt⟩),
          claiming_clean := (fun h => by rw [hA_st] at h; cases h),
          claim_prov := (fun h => by rw [hA_st] at h; rcases h with h1 | h1 <;> cases h1),
          settled_prov := (fun h => by rw [hA_st] at h; cases h),
          claim_settled_prov := (fun h => by rw [hA_st] at h; cases h),
          refund_prov := (fun h => by rw [hA_st] at h; cases h) }
      invB :=
        { is_p1_eq := hB_p1, md_eq := hB_md, w_eq := hB_w, cwe_eq := hB_cwe,
          stake_eq := hB_sk, tr_eq := hB_tr, maxw_eq := hB_mw, skew_eq := hB_sw,
          status_valid := Or.inl hB_st,
          cp_valid := (fun e he => by rw [hB_cp] at he; cases he),
          eq_valid := (fun eq heq => by rw [hB_eq] at heq; cases heq),
          oc_valid := (fun oc hoc => by rw [hB_oc] at hoc; cases hoc),
          down_valid := (fun d hd => by rw [hB_dn] at hd; cases hd),
          locked_clean := (fun _ => ⟨hB_leq, hB_ceq, hB_tm, hB_rf, hB_pd, hB_pt⟩),
          claiming_clean := (fun h => by rw [hB_st] at h; cases h),
          claim_prov := (fun h => by rw [hB_st] at h; rcases h with h1 | h1 <;> cases h1),
          settled_prov := (fun h => by rw [hB_st] at h; cases h),
          claim_settled_prov := (fun h => by rw [hB_st] at h; cases h),
          refund_prov := (fun h => by rw [hB_st] at h; cases h) } }

theorem asyncStep_inv {cfg : AsyncMatchConfig} {s s' : AsyncTwoLegState}
    (hinv : AsyncInv cfg s) (hstep : AsyncStep cfg s s') : AsyncInv cfg s' := by
  cases hstep with
  | advance_time τ' hle =>
    exact
      { invA := by
          have := legInv_mono_time_cfg (newMax := s.pA.max_tranche_lamports) hinv.invA hle
          simpa using this
        invB := by
          have := legInv_mono_time_cfg (newMax := s.pB.max_tranche_lamports) hinv.invB hle
          simpa using this }
  | live_config_rotate newMaxA newMaxB =>
    exact
      { invA := legInv_mono_time_cfg hinv.invA (le_refl _)
        invB := legInv_mono_time_cfg hinv.invB (le_refl _) }
  | open_claimA cp now mA' hv hclk hop =>
    exact ⟨legInv_open_claim hinv.invA hv hclk hop, hinv.invB⟩
  | open_claimB cp now mB' hv hclk hop =>
    exact ⟨hinv.invA, legInv_open_claim hinv.invB hv hclk hop⟩
  | supersede_claimA cp now mA' _ hv hclk hsup _ =>
    exact ⟨legInv_supersede_claim hinv.invA hv hclk hsup, hinv.invB⟩
  | supersede_claimB cp now mB' _ hv hclk hsup _ =>
    exact ⟨hinv.invA, legInv_supersede_claim hinv.invB hv hclk hsup⟩
  | counter_equivA step now mA' heq hclk hce =>
    exact ⟨legInv_counter_equiv hinv.invA heq hclk hce, hinv.invB⟩
  | counter_equivB step now mB' heq hclk hce =>
    exact ⟨hinv.invA, legInv_counter_equiv hinv.invB heq hclk hce⟩
  | local_equivA step mA' _ hle =>
    exact ⟨legInv_local_equiv hinv.invA hle, hinv.invB⟩
  | local_equivB step mB' _ hle =>
    exact ⟨hinv.invA, legInv_local_equiv hinv.invB hle⟩
  | downgrade_claimA o step now mA' hv hclk hpast hdown =>
    exact ⟨legInv_downgrade_claim hinv.invA hv hclk hpast hdown, hinv.invB⟩
  | downgrade_claimB o step now mB' hv hclk hpast hdown =>
    exact ⟨hinv.invA, legInv_downgrade_claim hinv.invB hv hclk hpast hdown⟩
  | settle_ocA o step now bps tfin pl pr xl xr plan psfA' msfA' no hv hclk hset hsf =>
    exact ⟨legInv_settle_oc hinv.invA cfg.htrA_le_signedA hv hclk hset hsf, hinv.invB⟩
  | settle_ocB o step now bps tfin pl pr xl xr plan psfB' msfB' no hv hclk hset hsf =>
    exact ⟨hinv.invA, legInv_settle_oc hinv.invB cfg.htrB_le_signedB hv hclk hset hsf⟩
  | settle_claimA now bps tfin pl pr xl xr plan psfA' msfA' no hclk hset hsf =>
    exact ⟨legInv_settle_claim hinv.invA cfg.htrA_le_signedA hclk hset hsf, hinv.invB⟩
  | settle_claimB now bps tfin pl pr xl xr plan psfB' msfB' no hclk hset hsf =>
    exact ⟨hinv.invA, legInv_settle_claim hinv.invB cfg.htrB_le_signedB hclk hset hsf⟩
  | refund_timeoutA now pl pr xl xr plan psfA' msfA' hclk href _ =>
    exact ⟨legInv_refund_timeout hinv.invA hclk href, hinv.invB⟩
  | refund_timeoutB now pl pr xl xr plan psfB' msfB' hclk href _ =>
    exact ⟨hinv.invA, legInv_refund_timeout hinv.invB hclk href⟩

theorem asyncReachable_inv {cfg : AsyncMatchConfig} {s : AsyncTwoLegState}
    (hr : AsyncReachable cfg s) : AsyncInv cfg s := by
  induction hr with
  | init h => exact asyncInit_inv h
  | step _ hstep ih => exact asyncStep_inv ih hstep

/-- Predicate: leg settled with `WinAll`. -/
def legWonAll (is_p1 : Bool) (term : Option (XOutcomeCore × ℤ × ℤ)) : Prop :=
  ∃ o τ_t t_t, term = some (o, τ_t, t_t) ∧ isWinAllBool o is_p1 = true

/-- Predicate: leg settled with `LoseAll`. -/
def legLostAll (is_p1 : Bool) (term : Option (XOutcomeCore × ℤ × ℤ)) : Prop :=
  ∃ o τ_t t_t, term = some (o, τ_t, t_t) ∧ isLoseAllBool o is_p1 = true

/-- Helper for `winAll_A_implies_loseAll_B`: Subcase 2b (`ClaimSettled` on Leg A from in-window
    checkpoint `eA` vs `ClaimSettled` non-`LoseAll` on Leg B) is impossible under `WatchtowerFair`. -/
private theorem winAll_A_cp_claimSettled_B_contra
    {cfg : AsyncMatchConfig} {eps : ℕ} {s : AsyncTwoLegState}
    (hthr : cfg.C + cfg.Δ_relay + 2 * cfg.S + eps ≤ cfg.W)
    (hinv : AsyncInv cfg s)
    (hfair : WatchtowerFair cfg eps s)
    {oA : XOutcomeCore} {τA tA : ℤ} {eA : PublishedCp}
    (hstA : s.mA.status = XMatchStatusCore.ClaimSettled)
    (htmA : s.termA = some (oA, τA, tA))
    (hwA : isWinAllBool oA true = true)
    (hleqA : s.mA.local_equivocated = false)
    (htA_clk : tA = cfg.cm.clockA τA)
    (htA_gt8W : cfg.D + 8 * (cfg.W : ℤ) < tA)
    (h_no_eqA_onB : ∀ eqA, s.pub_eqA_onB = some eqA → False)
    (heA_mem : eA ∈ s.pub_cpA)
    (heA_step : eA.cp.step_count = s.mA.best_step_count)
    (hw_eA : isWinAllBool (deriveCp eA.cp) true = true)
    (heA_inw : eA.t_local ≤ cfg.D + ((eA.cp.step_count.val : ℤ) + 1) * (cfg.W : ℤ))
    (heA_le4 : eA.cp.step_count.val ≤ 4)
    (heA_clk : eA.t_local = cfg.cm.clockA eA.τ_pub)
    (heA_7W : eA.t_local ≤ cfg.D + 7 * (cfg.W : ℤ))
    {oB : XOutcomeCore} {τB tB : ℤ}
    (hstB : s.mB.status = XMatchStatusCore.ClaimSettled)
    (htmB : s.termB = some (oB, τB, tB))
    (hboB : outcome_from_u8 s.mB.best_outcome_kind = ok (some oB))
    (htB_clk : tB = cfg.cm.clockB τB)
    (htimeB : (s.mB.local_equivocated = true ∧ s.mB.counter_equivocated = false) ∨
      cfg.D + 8 * (cfg.W : ℤ) < tB)
    (hlosB : isLoseAllBool oB false = false) : False := by
  have hfair_cp := hfair.cp_mirror_A_to_B eA heA_mem hw_eA heA_inw
  obtain ⟨oB', hboB', hleqB_p, hceqB_p, hcpB_p⟩ := hinv.invB.claim_prov (Or.inr hstB)
  have hoB_eq : oB = oB' := by
    rw [hboB] at hboB'; exact Option.some.inj (ok_inj hboB')
  subst hoB_eq
  cases hleqB : s.mB.local_equivocated with
  | true =>
    cases hceqB : s.mB.counter_equivocated with
    | false =>
      have := (hleqB_p hleqB).2.1 hceqB; rw [hlosB] at this; cases this
    | true =>
      obtain ⟨eqA, heqA⟩ := (hleqB_p hleqB).2.2 hceqB
      exact h_no_eqA_onB eqA heqA
  | false =>
    have htB_gt8W : cfg.D + 8 * (cfg.W : ℤ) < tB := by
      rcases htimeB with ⟨h1, _⟩ | h2
      · rw [hleqB] at h1; cases h1
      · exact h2
    cases hceqB : s.mB.counter_equivocated with
    | true =>
      obtain ⟨_, _, eqA, heqA⟩ := hceqB_p hleqB hceqB
      exact h_no_eqA_onB eqA heqA
    | false =>
      have hstep_le : eA.cp.step_count.val ≤ s.mB.best_step_count.val := by
        rcases hfair_cp.2.2.2 oB τB tB htmB hstB hleqB with hlt | hge
        · have hA_sk := cfg.cm.skewA eA.τ_pub
          have hB_sk := cfg.cm.skewB τB
          nlinarith
        · exact hge
      have h_rebut_contra : ∀ eW ∈ s.pub_cpB,
          eA.cp.step_count.val < eW.cp.step_count.val →
          isWinAllBool (deriveCp eW.cp) true = false →
          eW.t_local ≤ cfg.D + 6 * (cfg.W : ℤ) → False := by
        intro eW heW hlt_st hnw_eW h6W
        have hrebut := hfair.cp_rebut_B_to_A eA eW heA_mem heW hw_eA heA_inw
          hlt_st hnw_eW h6W oA τA tA htmA hstA heA_step.symm hwA
        have heW_clk := (hinv.invB.cp_valid eW heW).2.2.1
        simp only [Bool.false_eq_true, ↓reduceIte] at heW_clk
        have hA_eA := cfg.cm.skewA eA.τ_pub
        have hB_eW := cfg.cm.skewB eW.τ_pub
        have hA_tA := cfg.cm.skewA τA
        rcases le_total eA.τ_pub eW.τ_pub with hle | hle
        · rw [max_eq_right hle] at hrebut; omega
        · rw [max_eq_left hle] at hrebut; nlinarith
      have h_same_step_contra : ∀ eS ∈ s.pub_cpB,
          eA.cp.step_count = eS.cp.step_count →
          deriveCp eA.cp ≠ deriveCp eS.cp → False := by
        intro eS heS hseq hne
        obtain ⟨_, _, heS_clk, _, heS_7W⟩ := hinv.invB.cp_valid eS heS
        simp only [Bool.false_eq_true, ↓reduceIte] at heS_clk
        rcases (hfair.same_step_eq_detect eA eS heA_mem heS hseq hne heA_7W heS_7W).1
            oA τA tA htmA with hlt | hleq_t
        · have hA_eA := cfg.cm.skewA eA.τ_pub
          have hB_eS := cfg.cm.skewB eS.τ_pub
          have hA_tA := cfg.cm.skewA τA
          rcases le_total eA.τ_pub eS.τ_pub with hle | hle
          · rw [max_eq_right hle] at hlt; omega
          · rw [max_eq_left hle] at hlt; omega
        · rw [hleqA] at hleq_t; cases hleq_t
      obtain ⟨hstepB_le4, hcpB_cases⟩ := hcpB_p hleqB hceqB
      rcases hcpB_cases with ⟨eB, heB_mem, heB_step, _, heB_nl⟩ |
        ⟨_, _, dB, hdB_mem, e_prev, hep_mem, _, _, hep_prev, hep_winB, hep_inw⟩
      · obtain ⟨heB_nwA, heB_wit⟩ := heB_nl hlosB
        obtain ⟨_, heB_le4, heB_clk, _, heB_7W⟩ := hinv.invB.cp_valid eB heB_mem
        simp only [Bool.false_eq_true, ↓reduceIte] at heB_clk
        simp only [Bool.not_false] at heB_nwA
        rcases Nat.eq_or_lt_of_le (show eA.cp.step_count.val ≤ eB.cp.step_count.val by
          rw [heB_step]; exact hstep_le) with heq_st | hlt_st
        · have hseq : eA.cp.step_count = eB.cp.step_count := UScalar.eq_of_val_eq heq_st
          have hne : deriveCp eA.cp ≠ deriveCp eB.cp := by
            intro h; rw [h] at hw_eA; rw [heB_nwA] at hw_eA; cases hw_eA
          exact h_same_step_contra eB heB_mem hseq hne
        · rcases heB_wit with heB_6W | ⟨e_prev, hep_mem, hep_prev, hep_lt, hep_winB, hep_inw⟩
          · exact h_rebut_contra eB heB_mem hlt_st heB_nwA heB_6W
          · rcases lt_trichotomy e_prev.cp.step_count.val eA.cp.step_count.val with hj_lt | hj_eq | hj_gt
            · have hlt_τ := hfair_cp.2.1 eB heB_mem (by omega)
              have hA_sk := cfg.cm.skewA eA.τ_pub
              have hB_sk := cfg.cm.skewB eB.τ_pub
              have heB_6W : eB.t_local ≤ cfg.D + 6 * (cfg.W : ℤ) := by nlinarith
              exact h_rebut_contra eB heB_mem hlt_st heB_nwA heB_6W
            · have hseq : eA.cp.step_count = e_prev.cp.step_count := UScalar.eq_of_val_eq hj_eq.symm
              have hne : deriveCp eA.cp ≠ deriveCp e_prev.cp := by
                intro h; rw [h] at hw_eA
                have hlosB_ep := (opposite_leg_win_lose_iff (deriveCp e_prev.cp) true).1.mp hw_eA
                exact (win_all_lose_all_duality (deriveCp e_prev.cp) false).2.2.1 ⟨hep_winB, hlosB_ep⟩
              exact h_same_step_contra e_prev hep_mem hseq hne
            · have hep_le4 := (hinv.invB.cp_valid e_prev hep_mem).2.1
              have hep_nwA : isWinAllBool (deriveCp e_prev.cp) true = false := by
                have hlosA := (opposite_leg_win_lose_iff (deriveCp e_prev.cp) false).1.mp hep_winB
                cases hw : isWinAllBool (deriveCp e_prev.cp) true with
                | false => rfl
                | true => exact False.elim ((win_all_lose_all_duality _ true).2.2.1 ⟨hw, hlosA⟩)
              exact h_rebut_contra e_prev hep_mem hj_gt hep_nwA (by nlinarith)
      · obtain ⟨_, hdB_clk, _, hdB_6W⟩ := hinv.invB.down_valid dB hdB_mem
        simp only [Bool.false_eq_true, ↓reduceIte] at hdB_clk
        rcases lt_trichotomy e_prev.cp.step_count.val eA.cp.step_count.val with hj_lt | hj_eq | hj_gt
        · have hlt_τ := hfair_cp.2.2.1 dB hdB_mem (by omega)
          have hA_sk := cfg.cm.skewA eA.τ_pub
          have hB_sk := cfg.cm.skewB dB.τ_pub
          nlinarith
        · have hseq : eA.cp.step_count = e_prev.cp.step_count := UScalar.eq_of_val_eq hj_eq.symm
          have hne : deriveCp eA.cp ≠ deriveCp e_prev.cp := by
            intro h; rw [h] at hw_eA
            have hlosB_ep := (opposite_leg_win_lose_iff (deriveCp e_prev.cp) true).1.mp hw_eA
            exact (win_all_lose_all_duality (deriveCp e_prev.cp) false).2.2.1 ⟨hep_winB, hlosB_ep⟩
          exact h_same_step_contra e_prev hep_mem hseq hne
        · have hep_le4 := (hinv.invB.cp_valid e_prev hep_mem).2.1
          have hep_nwA : isWinAllBool (deriveCp e_prev.cp) true = false := by
            have hlosA := (opposite_leg_win_lose_iff (deriveCp e_prev.cp) false).1.mp hep_winB
            cases hw : isWinAllBool (deriveCp e_prev.cp) true with
            | false => rfl
            | true => exact False.elim ((win_all_lose_all_duality _ true).2.2.1 ⟨hw, hlosA⟩)
          exact h_rebut_contra e_prev hep_mem hj_gt hep_nwA (by nlinarith)

/-- Core directional safety theorem: under `C + Δ_relay + 2*S + eps ≤ W`, if BOTH legs are
    terminal on a reachable watchtower-fair trace and Leg A won `WinAll`, then Leg B MUST
    have settled `LoseAll` (never `WinAll`, never `KeepStake`/`HalfSplit`, never `RefundedTimeout`)! -/
theorem winAll_A_implies_loseAll_B {cfg : AsyncMatchConfig} {eps : ℕ} {s : AsyncTwoLegState}
    (hthr : cfg.C + cfg.Δ_relay + 2 * cfg.S + eps ≤ cfg.W)
    (hr : AsyncReachable cfg s)
    (hfair : WatchtowerFair cfg eps s)
    (htermA : legIsTerminal s.mA) (htermB : legIsTerminal s.mB)
    (hwinA : legWonAll true s.termA) :
    legLostAll false s.termB := by
  have hinv := asyncReachable_inv hr
  obtain ⟨oA, τA, tA, htmA, hwA⟩ := hwinA
  have hlosA_f : isLoseAllBool oA true = false := by
    cases hl : isLoseAllBool oA true with
    | false => rfl
    | true => exact False.elim ((win_all_lose_all_duality oA true).2.2.1 ⟨hwA, hl⟩)
  -- Helper: from any non-`LoseAll` `Settled(ocB)` on Leg B, derive contradiction against Leg A `ClaimSettled(WinAll)`!
  have h_no_settled_nonloseB_vs_claimA :
      s.mA.local_equivocated = false →
      tA = cfg.cm.clockA τA →
      cfg.D + 8 * (cfg.W : ℤ) < tA →
      s.mB.status = XMatchStatusCore.Settled →
      ∀ oB τB tB, s.termB = some (oB, τB, tB) → isLoseAllBool oB false = false → False := by
    intro hleqA htA_clk htA_gt hstB oB τB tB htmB hnlB
    obtain ⟨oB', τB', tB', ocB, htmB', _, hocB_eq, hocB_o, _, _, _, _, _⟩ :=
      hinv.invB.settled_prov hstB
    rw [htmB] at htmB'; injection htmB' with hpair; cases hpair
    obtain ⟨_, hocB_clk, _, hocB_tbound⟩ := hinv.invB.oc_valid ocB hocB_eq
    have hnl_oc : isLoseAllBool ocB.outcome false = false := by rw [hocB_o]; exact hnlB
    have hnw_ocA : isWinAllBool ocB.outcome true = false := by
      have h1 := (opposite_leg_win_lose_iff ocB.outcome false).2.1
      cases hw' : isWinAllBool ocB.outcome true with
      | false => rfl
      | true => have := h1.mpr (by simpa using hw'); rw [hnl_oc] at this; cases this
    have hocB_6W : ocB.t_local ≤ cfg.D + 6 * (cfg.W : ℤ) := hocB_tbound hnl_oc
    rcases (hfair.oc_B_to_A ocB hocB_eq).2 oA τA tA htmA with hlt | heq | ⟨hleq_t, _⟩
    · have hB_sk := cfg.cm.skewB ocB.τ_pub
      have hA_sk := cfg.cm.skewA τA
      simp only [Bool.false_eq_true, ↓reduceIte] at hocB_clk
      omega
    · rw [heq] at hwA; rw [hwA] at hnw_ocA; cases hnw_ocA
    · rw [hleqA] at hleq_t; cases hleq_t
  -- Now split on how Leg A terminated (`Settled`, `ClaimSettled`, `RefundedTimeout`):
  rcases htermA with hstA | hstA | hstA
  · -- Case 1: Leg A terminated via `Settled(ocA)` (`plan_settle_xmatch`)!
    obtain ⟨oA', τA', tA', ocA, htmA', _, hocA_eq, hocA_o, _, _, _, _, _⟩ :=
      hinv.invA.settled_prov hstA
    rw [htmA] at htmA'; injection htmA' with hpair; cases hpair
    obtain ⟨hocA_val, hocA_clk, _, hocA_tb⟩ := hinv.invA.oc_valid ocA hocA_eq
    have hocA_t6W : ocA.t_local ≤ cfg.D + 6 * (cfg.W : ℤ) := hocA_tb (by rw [hocA_o]; exact hlosA_f)
    have hlosB_oA : isLoseAllBool oA false = true :=
      (opposite_leg_win_lose_iff oA true).1.mp hwA
    have hfair_oc := hfair.oc_A_to_B ocA hocA_eq
    rcases htermB with hstB | hstB | hstB
    · -- B is `Settled(ocB)`: by `OperatorUniqueOC`, `oB = oA` → `LoseAll`!
      obtain ⟨oB, τB, tB, ocB, htmB, _, hocB_eq, hocB_o, _, _, _, _, _⟩ := hinv.invB.settled_prov hstB
      obtain ⟨hocB_val, _, _, _⟩ := hinv.invB.oc_valid ocB hocB_eq
      have ho_eq : ocB.outcome = ocA.outcome := cfg.hOC_unique _ _ _ _ hocB_val hocA_val
      exact ⟨oB, τB, tB, htmB, by rw [← hocB_o, ho_eq, hocA_o]; exact hlosB_oA⟩
    · -- B is `ClaimSettled(oB)`:
      obtain ⟨oB, τB, tB, htmB, _, hboB, htB_clk, _, htimeB, _, _, _⟩ := hinv.invB.claim_settled_prov hstB
      rcases htimeB with ⟨hleqB, hceqB⟩ | htB_gt8W
      · obtain ⟨oB', hboB', hleq_p, _, _⟩ := hinv.invB.claim_prov (Or.inr hstB)
        have hoB_eq : oB = oB' := by
          rw [hboB] at hboB'; exact Option.some.inj (ok_inj hboB')
        exact ⟨oB, τB, tB, htmB, by rw [hoB_eq]; exact (hleq_p hleqB).2.1 hceqB⟩
      · rcases hfair_oc.2 oB τB tB htmB with hlt | heq | ⟨_, hnl_ocB⟩
        · have hA_sk := cfg.cm.skewA ocA.τ_pub
          have hB_sk := cfg.cm.skewB τB
          simp only [↓reduceIte, Bool.false_eq_true] at hocA_clk htB_clk
          omega
        · exact ⟨oB, τB, tB, htmB, by rw [heq, hocA_o]; exact hlosB_oA⟩
        · rw [hocA_o] at hnl_ocB; rw [hlosB_oA] at hnl_ocB; cases hnl_ocB
    · -- B is `RefundedTimeout` (`tB > D + 8*W + 2*S`): contradicts `oc_A_to_B`!
      obtain ⟨τB, tB, hrefB, _, htB_clk, _, htB_gt, _, _, _, _⟩ := hinv.invB.refund_prov hstB
      have hlt := hfair_oc.1 τB tB hrefB
      have hA_sk := cfg.cm.skewA ocA.τ_pub
      have hB_sk := cfg.cm.skewB τB
      simp only [↓reduceIte, Bool.false_eq_true] at hocA_clk htB_clk
      omega
  · -- Case 2: Leg A terminated via `ClaimSettled(oA)` (`isWinAllBool oA true = true`)!
    obtain ⟨oA', τA', tA', htmA', _, hboA, htA_clk, _, htimeA, _, _, _⟩ :=
      hinv.invA.claim_settled_prov hstA
    rw [htmA] at htmA'; injection htmA' with hpair; cases hpair
    obtain ⟨oA'', hboA'', hleqA_p, hceqA_p, hcpA_p⟩ := hinv.invA.claim_prov (Or.inr hstA)
    have hoA_eq : oA = oA'' := by
      rw [hboA] at hboA''; exact Option.some.inj (ok_inj hboA'')
    subst hoA_eq
    have hleqA : s.mA.local_equivocated = false := by
      cases hl : s.mA.local_equivocated with
      | false => rfl
      | true => have := (hleqA_p hl).1; rw [hwA] at this; cases this
    have htA_gt8W : cfg.D + 8 * (cfg.W : ℤ) < tA := by
      rcases htimeA with ⟨h1, _⟩ | h2
      · rw [hleqA] at h1; cases h1
      · exact h2
    simp only [↓reduceIte] at htA_clk
    -- Helper: Leg B can NEVER have `pub_eqA_onB = some eqA` (else `eq_B_to_A` sets `local_eq_A = true` before `τA`!)
    have h_no_eqA_onB : ∀ eqA, s.pub_eqA_onB = some eqA → False := by
      intro eqA heqA
      obtain ⟨_, _, heqA_clk, _, heqA_7W⟩ := hinv.invB.eq_valid eqA heqA
      simp only [Bool.false_eq_true, ↓reduceIte] at heqA_clk
      rcases (hfair.eq_B_to_A eqA heqA).2 oA τA tA htmA with hlt | hleq_t
      · have hB_sk := cfg.cm.skewB eqA.τ_pub
        have hA_sk := cfg.cm.skewA τA
        omega
      · rw [hleqA] at hleq_t; cases hleq_t
    -- Split Case 2 into Subcase 2a (`counter_equivocated_A = true`) vs Subcase 2b (in-window checkpoint `eA`)!
    cases hceqA : s.mA.counter_equivocated with
    | true =>
      -- Subcase 2a: Leg A's `WinAll` came from `counter_equivA` (`pub_eqB_onA = some eqB`, `t ≤ D + 7*W`)!
      obtain ⟨_, _, eqB, heqB⟩ := hceqA_p hleqA hceqA
      obtain ⟨_, _, heqB_clk, _, heqB_7W⟩ := hinv.invA.eq_valid eqB heqB
      simp only [↓reduceIte] at heqB_clk
      have hfair_eq := hfair.eq_A_to_B eqB heqB
      rcases htermB with hstB | hstB | hstB
      · -- B is `Settled(oB)`: if `LoseAll` done; else contradicts `h_no_settled_nonloseB_vs_claimA`!
        obtain ⟨oB, τB, tB, _, htmB, _, _, _, _, _, _, _, _⟩ := hinv.invB.settled_prov hstB
        cases hlosB : isLoseAllBool oB false with
        | true => exact ⟨oB, τB, tB, htmB, hlosB⟩
        | false =>
          exact False.elim (h_no_settled_nonloseB_vs_claimA hleqA htA_clk htA_gt8W hstB oB τB tB htmB hlosB)
      · -- B is `ClaimSettled(oB)`: `eq_A_to_B` forces `local_equivocated_B = true` (or `τB < eqB + Δ + C + eps`)!
        obtain ⟨oB, τB, tB, htmB, _, hboB, htB_clk, _, htimeB, _, _, _⟩ := hinv.invB.claim_settled_prov hstB
        obtain ⟨oB', hboB', hleqB_p, _, _⟩ := hinv.invB.claim_prov (Or.inr hstB)
        have hoB_eq : oB = oB' := by
          rw [hboB] at hboB'; exact Option.some.inj (ok_inj hboB')
        have hleqB : s.mB.local_equivocated = true := by
          rcases hfair_eq.2 oB τB tB htmB with hlt | hlt_eq
          · rcases htimeB with ⟨hl, _⟩ | htB_gt8W
            · exact hl
            · have hA_sk := cfg.cm.skewA eqB.τ_pub
              have hB_sk := cfg.cm.skewB τB
              simp only [Bool.false_eq_true, ↓reduceIte] at htB_clk
              omega
          · exact hlt_eq
        have hceqB : s.mB.counter_equivocated = false := by
          cases hc : s.mB.counter_equivocated with
          | false => rfl
          | true =>
            obtain ⟨eqA, heqA⟩ := (hleqB_p hleqB).2.2 hc
            exact False.elim (h_no_eqA_onB eqA heqA)
        exact ⟨oB, τB, tB, htmB, by rw [hoB_eq]; exact (hleqB_p hleqB).2.1 hceqB⟩
      · -- B is `RefundedTimeout`: contradicts `eq_A_to_B`!
        obtain ⟨τB, tB, hrefB, _, htB_clk, _, htB_gt, _, _, _, _⟩ := hinv.invB.refund_prov hstB
        have hlt := hfair_eq.1 τB tB hrefB
        have hA_sk := cfg.cm.skewA eqB.τ_pub
        have hB_sk := cfg.cm.skewB τB
        simp only [Bool.false_eq_true, ↓reduceIte] at htB_clk
        omega
    | false =>
      -- Subcase 2b: Leg A's `WinAll` came from an in-window checkpoint `eA ∈ pub_cpA`!
      obtain ⟨hstepA_le4, hcpA_cases⟩ := hcpA_p hleqA hceqA
      rcases hcpA_cases with ⟨eA, heA_mem, heA_step, heA_win, _⟩ | ⟨hnwA_contra, _⟩
      swap
      · rw [hwA] at hnwA_contra; cases hnwA_contra
      obtain ⟨hoA_der, heA_inw⟩ := heA_win hwA
      obtain ⟨_, heA_le4, heA_clk, _, heA_7W⟩ := hinv.invA.cp_valid eA heA_mem
      simp only [↓reduceIte] at heA_clk
      have hw_eA : isWinAllBool (deriveCp eA.cp) true = true := by rw [← hoA_der]; exact hwA
      have hfair_cp := hfair.cp_mirror_A_to_B eA heA_mem hw_eA heA_inw
      rcases htermB with hstB | hstB | hstB
      · -- B is `Settled(oB)`:
        obtain ⟨oB, τB, tB, _, htmB, _, _, _, _, _, _, _, _⟩ := hinv.invB.settled_prov hstB
        cases hlosB : isLoseAllBool oB false with
        | true => exact ⟨oB, τB, tB, htmB, hlosB⟩
        | false =>
          exact False.elim (h_no_settled_nonloseB_vs_claimA hleqA htA_clk htA_gt8W hstB oB τB tB htmB hlosB)
      · -- B is `ClaimSettled(oB)`:
        obtain ⟨oB, τB, tB, htmB, _, hboB, htB_clk, _, htimeB, _, _, _⟩ := hinv.invB.claim_settled_prov hstB
        simp only [Bool.false_eq_true, ↓reduceIte] at htB_clk
        cases hlosB : isLoseAllBool oB false with
        | true => exact ⟨oB, τB, tB, htmB, hlosB⟩
        | false =>
          exact False.elim (winAll_A_cp_claimSettled_B_contra hthr hinv hfair
            hstA htmA hwA hleqA htA_clk htA_gt8W h_no_eqA_onB
            heA_mem heA_step hw_eA heA_inw heA_le4 heA_clk heA_7W
            hstB htmB hboB htB_clk htimeB hlosB)
      · -- B is `RefundedTimeout` (`tB > D + 8*W + 2*S`): contradicts `cp_mirror_A_to_B`!
        obtain ⟨τB, tB, hrefB, _, htB_clk, _, htB_gt, _, _, _, _⟩ := hinv.invB.refund_prov hstB
        have hlt := hfair_cp.1 τB tB hrefB
        have hA_sk := cfg.cm.skewA eA.τ_pub
        have hB_sk := cfg.cm.skewB τB
        simp only [Bool.false_eq_true, ↓reduceIte] at htB_clk
        nlinarith
  · -- Case 3: Leg A is `RefundedTimeout` → `termA = none`, contradicts `htmA`!
    obtain ⟨_, _, _, hnone, _⟩ := hinv.invA.refund_prov hstA
    rw [hnone] at htmA; cases htmA

/-- Helper for `winAll_B_implies_loseAll_A`: symmetric Subcase 2b contradiction. -/
private theorem winAll_B_cp_claimSettled_A_contra
    {cfg : AsyncMatchConfig} {eps : ℕ} {s : AsyncTwoLegState}
    (hthr : cfg.C + cfg.Δ_relay + 2 * cfg.S + eps ≤ cfg.W)
    (hinv : AsyncInv cfg s)
    (hfair : WatchtowerFair cfg eps s)
    {oB : XOutcomeCore} {τB tB : ℤ} {eB : PublishedCp}
    (hstB : s.mB.status = XMatchStatusCore.ClaimSettled)
    (htmB : s.termB = some (oB, τB, tB))
    (hwB : isWinAllBool oB false = true)
    (hleqB : s.mB.local_equivocated = false)
    (htB_clk : tB = cfg.cm.clockB τB)
    (htB_gt8W : cfg.D + 8 * (cfg.W : ℤ) < tB)
    (h_no_eqB_onA : ∀ eqB, s.pub_eqB_onA = some eqB → False)
    (heB_mem : eB ∈ s.pub_cpB)
    (heB_step : eB.cp.step_count = s.mB.best_step_count)
    (hw_eB : isWinAllBool (deriveCp eB.cp) false = true)
    (heB_inw : eB.t_local ≤ cfg.D + ((eB.cp.step_count.val : ℤ) + 1) * (cfg.W : ℤ))
    (heB_le4 : eB.cp.step_count.val ≤ 4)
    (heB_clk : eB.t_local = cfg.cm.clockB eB.τ_pub)
    (heB_7W : eB.t_local ≤ cfg.D + 7 * (cfg.W : ℤ))
    {oA : XOutcomeCore} {τA tA : ℤ}
    (hstA : s.mA.status = XMatchStatusCore.ClaimSettled)
    (htmA : s.termA = some (oA, τA, tA))
    (hboA : outcome_from_u8 s.mA.best_outcome_kind = ok (some oA))
    (htA_clk : tA = cfg.cm.clockA τA)
    (htimeA : (s.mA.local_equivocated = true ∧ s.mA.counter_equivocated = false) ∨
      cfg.D + 8 * (cfg.W : ℤ) < tA)
    (hlosA : isLoseAllBool oA true = false) : False := by
  have hfair_cp := hfair.cp_mirror_B_to_A eB heB_mem hw_eB heB_inw
  obtain ⟨oA', hboA', hleqA_p, hceqA_p, hcpA_p⟩ := hinv.invA.claim_prov (Or.inr hstA)
  have hoA_eq : oA = oA' := by rw [hboA] at hboA'; exact Option.some.inj (ok_inj hboA')
  subst hoA_eq
  cases hleqA : s.mA.local_equivocated with
  | true =>
    cases hceqA : s.mA.counter_equivocated with
    | false => have := (hleqA_p hleqA).2.1 hceqA; rw [hlosA] at this; cases this
    | true => obtain ⟨eqB, heqB⟩ := (hleqA_p hleqA).2.2 hceqA; exact h_no_eqB_onA eqB heqB
  | false =>
    have htA_gt8W : cfg.D + 8 * (cfg.W : ℤ) < tA := by
      rcases htimeA with ⟨h1, _⟩ | h2
      · rw [hleqA] at h1; cases h1
      · exact h2
    cases hceqA : s.mA.counter_equivocated with
    | true => obtain ⟨_, _, eqB, heqB⟩ := hceqA_p hleqA hceqA; exact h_no_eqB_onA eqB heqB
    | false =>
      have hstep_le : eB.cp.step_count.val ≤ s.mA.best_step_count.val := by
        rcases hfair_cp.2.2.2 oA τA tA htmA hstA hleqA with hlt | hge
        · have hB_sk := cfg.cm.skewB eB.τ_pub
          have hA_sk := cfg.cm.skewA τA
          nlinarith
        · exact hge
      have h_rebut_contra : ∀ eW ∈ s.pub_cpA,
          eB.cp.step_count.val < eW.cp.step_count.val →
          isWinAllBool (deriveCp eW.cp) false = false →
          eW.t_local ≤ cfg.D + 6 * (cfg.W : ℤ) → False := by
        intro eW heW hlt_st hnw_eW h6W
        have hrebut := hfair.cp_rebut_A_to_B eB eW heB_mem heW hw_eB heB_inw
          hlt_st hnw_eW h6W oB τB tB htmB hstB heB_step.symm hwB
        have heW_clk := (hinv.invA.cp_valid eW heW).2.2.1
        simp only [↓reduceIte] at heW_clk
        have hB_eB := cfg.cm.skewB eB.τ_pub
        have hA_eW := cfg.cm.skewA eW.τ_pub
        have hB_tB := cfg.cm.skewB τB
        rcases le_total eB.τ_pub eW.τ_pub with hle | hle
        · rw [max_eq_right hle] at hrebut; omega
        · rw [max_eq_left hle] at hrebut; nlinarith
      have h_same_step_contra : ∀ eS ∈ s.pub_cpA,
          eS.cp.step_count = eB.cp.step_count →
          deriveCp eS.cp ≠ deriveCp eB.cp → False := by
        intro eS heS hseq hne
        obtain ⟨_, _, heS_clk, _, heS_7W⟩ := hinv.invA.cp_valid eS heS
        simp only [↓reduceIte] at heS_clk
        rcases (hfair.same_step_eq_detect eS eB heS heB_mem hseq hne heS_7W heB_7W).2
            oB τB tB htmB with hlt | hleq_t
        · have hA_eS := cfg.cm.skewA eS.τ_pub
          have hB_eB := cfg.cm.skewB eB.τ_pub
          have hB_tB := cfg.cm.skewB τB
          rcases le_total eS.τ_pub eB.τ_pub with hle | hle
          · rw [max_eq_right hle] at hlt; omega
          · rw [max_eq_left hle] at hlt; omega
        · rw [hleqB] at hleq_t; cases hleq_t
      obtain ⟨hstepA_le4, hcpA_cases⟩ := hcpA_p hleqA hceqA
      rcases hcpA_cases with ⟨eA, heA_mem, heA_step, _, heA_nl⟩ |
        ⟨_, _, dA, hdA_mem, e_prev, hep_mem, _, _, hep_prev, hep_winA, hep_inw⟩
      · obtain ⟨heA_nwB, heA_wit⟩ := heA_nl hlosA
        obtain ⟨_, heA_le4, heA_clk, _, heA_7W⟩ := hinv.invA.cp_valid eA heA_mem
        simp only [↓reduceIte] at heA_clk
        simp only [Bool.not_true] at heA_nwB
        rcases Nat.eq_or_lt_of_le (show eB.cp.step_count.val ≤ eA.cp.step_count.val by
          rw [heA_step]; exact hstep_le) with heq_st | hlt_st
        · have hseq : eA.cp.step_count = eB.cp.step_count := UScalar.eq_of_val_eq heq_st.symm
          have hne : deriveCp eA.cp ≠ deriveCp eB.cp := by
            intro h; rw [← h] at hw_eB; rw [heA_nwB] at hw_eB; cases hw_eB
          exact h_same_step_contra eA heA_mem hseq hne
        · rcases heA_wit with heA_6W | ⟨e_prev, hep_mem, hep_prev, hep_lt, hep_winA, hep_inw⟩
          · exact h_rebut_contra eA heA_mem hlt_st heA_nwB heA_6W
          · rcases lt_trichotomy e_prev.cp.step_count.val eB.cp.step_count.val with hj_lt | hj_eq | hj_gt
            · have hlt_τ := hfair_cp.2.1 eA heA_mem (by omega)
              have hB_sk := cfg.cm.skewB eB.τ_pub
              have hA_sk := cfg.cm.skewA eA.τ_pub
              have heA_6W : eA.t_local ≤ cfg.D + 6 * (cfg.W : ℤ) := by nlinarith
              exact h_rebut_contra eA heA_mem hlt_st heA_nwB heA_6W
            · have hseq : e_prev.cp.step_count = eB.cp.step_count := UScalar.eq_of_val_eq hj_eq
              have hne : deriveCp e_prev.cp ≠ deriveCp eB.cp := by
                intro h; rw [h] at hep_winA
                have hlosB_ep := (opposite_leg_win_lose_iff (deriveCp eB.cp) true).1.mp hep_winA
                exact (win_all_lose_all_duality (deriveCp eB.cp) false).2.2.1 ⟨hw_eB, hlosB_ep⟩
              exact h_same_step_contra e_prev hep_mem hseq hne
            · have hep_le4 := (hinv.invA.cp_valid e_prev hep_mem).2.1
              have hep_nwB : isWinAllBool (deriveCp e_prev.cp) false = false := by
                have hlosB := (opposite_leg_win_lose_iff (deriveCp e_prev.cp) true).1.mp hep_winA
                cases hw : isWinAllBool (deriveCp e_prev.cp) false with
                | false => rfl
                | true => exact False.elim ((win_all_lose_all_duality _ false).2.2.1 ⟨hw, hlosB⟩)
              exact h_rebut_contra e_prev hep_mem hj_gt hep_nwB (by nlinarith)
      · obtain ⟨_, hdA_clk, _, hdA_6W⟩ := hinv.invA.down_valid dA hdA_mem
        simp only [↓reduceIte] at hdA_clk
        rcases lt_trichotomy e_prev.cp.step_count.val eB.cp.step_count.val with hj_lt | hj_eq | hj_gt
        · have hlt_τ := hfair_cp.2.2.1 dA hdA_mem (by omega)
          have hB_sk := cfg.cm.skewB eB.τ_pub
          have hA_sk := cfg.cm.skewA dA.τ_pub
          nlinarith
        · have hseq : e_prev.cp.step_count = eB.cp.step_count := UScalar.eq_of_val_eq hj_eq
          have hne : deriveCp e_prev.cp ≠ deriveCp eB.cp := by
            intro h; rw [h] at hep_winA
            have hlosB_ep := (opposite_leg_win_lose_iff (deriveCp eB.cp) true).1.mp hep_winA
            exact (win_all_lose_all_duality (deriveCp eB.cp) false).2.2.1 ⟨hw_eB, hlosB_ep⟩
          exact h_same_step_contra e_prev hep_mem hseq hne
        · have hep_le4 := (hinv.invA.cp_valid e_prev hep_mem).2.1
          have hep_nwB : isWinAllBool (deriveCp e_prev.cp) false = false := by
            have hlosB := (opposite_leg_win_lose_iff (deriveCp e_prev.cp) true).1.mp hep_winA
            cases hw : isWinAllBool (deriveCp e_prev.cp) false with
            | false => rfl
            | true => exact False.elim ((win_all_lose_all_duality _ false).2.2.1 ⟨hw, hlosB⟩)
          exact h_rebut_contra e_prev hep_mem hj_gt hep_nwB (by nlinarith)

/-- Symmetric directional safety theorem: if Leg B won `WinAll`, Leg A MUST have settled `LoseAll`! -/
theorem winAll_B_implies_loseAll_A {cfg : AsyncMatchConfig} {eps : ℕ} {s : AsyncTwoLegState}
    (hthr : cfg.C + cfg.Δ_relay + 2 * cfg.S + eps ≤ cfg.W)
    (hr : AsyncReachable cfg s)
    (hfair : WatchtowerFair cfg eps s)
    (htermA : legIsTerminal s.mA) (htermB : legIsTerminal s.mB)
    (hwinB : legWonAll false s.termB) :
    legLostAll true s.termA := by
  have hinv := asyncReachable_inv hr
  obtain ⟨oB, τB, tB, htmB, hwB⟩ := hwinB
  have hlosB_f : isLoseAllBool oB false = false := by
    cases hl : isLoseAllBool oB false with
    | false => rfl
    | true => exact False.elim ((win_all_lose_all_duality oB false).2.2.1 ⟨hwB, hl⟩)
  have h_no_settled_nonloseA_vs_claimB :
      s.mB.local_equivocated = false →
      tB = cfg.cm.clockB τB →
      cfg.D + 8 * (cfg.W : ℤ) < tB →
      s.mA.status = XMatchStatusCore.Settled →
      ∀ oA τA tA, s.termA = some (oA, τA, tA) → isLoseAllBool oA true = false → False := by
    intro hleqB htB_clk htB_gt hstA oA τA tA htmA hnlA
    obtain ⟨oA', τA', tA', ocA, htmA', _, hocA_eq, hocA_o, _, _, _, _, _⟩ :=
      hinv.invA.settled_prov hstA
    rw [htmA] at htmA'; injection htmA' with hpair; cases hpair
    obtain ⟨_, hocA_clk, _, hocA_tbound⟩ := hinv.invA.oc_valid ocA hocA_eq
    have hnl_oc : isLoseAllBool ocA.outcome true = false := by rw [hocA_o]; exact hnlA
    have hnw_ocB : isWinAllBool ocA.outcome false = false := by
      have h1 := (opposite_leg_win_lose_iff ocA.outcome true).2.1
      cases hw' : isWinAllBool ocA.outcome false with
      | false => rfl
      | true => have := h1.mpr (by simpa using hw'); rw [hnl_oc] at this; cases this
    have hocA_6W : ocA.t_local ≤ cfg.D + 6 * (cfg.W : ℤ) := hocA_tbound hnl_oc
    rcases (hfair.oc_A_to_B ocA hocA_eq).2 oB τB tB htmB with hlt | heq | ⟨hleq_t, _⟩
    · have hA_sk := cfg.cm.skewA ocA.τ_pub
      have hB_sk := cfg.cm.skewB τB
      simp only [↓reduceIte] at hocA_clk
      omega
    · rw [heq] at hwB; rw [hwB] at hnw_ocB; cases hnw_ocB
    · rw [hleqB] at hleq_t; cases hleq_t
  rcases htermB with hstB | hstB | hstB
  · -- Case 1: Leg B terminated via `Settled(ocB)`
    obtain ⟨oB', τB', tB', ocB, htmB', _, hocB_eq, hocB_o, _, _, _, _, _⟩ :=
      hinv.invB.settled_prov hstB
    rw [htmB] at htmB'; injection htmB' with hpair; cases hpair
    obtain ⟨hocB_val, hocB_clk, _, hocB_tb⟩ := hinv.invB.oc_valid ocB hocB_eq
    have hocB_t6W : ocB.t_local ≤ cfg.D + 6 * (cfg.W : ℤ) := hocB_tb (by rw [hocB_o]; exact hlosB_f)
    have hlosA_oB : isLoseAllBool oB true = true :=
      (opposite_leg_win_lose_iff oB false).1.mp hwB
    have hfair_oc := hfair.oc_B_to_A ocB hocB_eq
    rcases htermA with hstA | hstA | hstA
    · obtain ⟨oA, τA, tA, ocA, htmA, _, hocA_eq, hocA_o, _, _, _, _, _⟩ := hinv.invA.settled_prov hstA
      obtain ⟨hocA_val, _, _, _⟩ := hinv.invA.oc_valid ocA hocA_eq
      have ho_eq : ocA.outcome = ocB.outcome := cfg.hOC_unique _ _ _ _ hocA_val hocB_val
      exact ⟨oA, τA, tA, htmA, by rw [← hocA_o, ho_eq, hocB_o]; exact hlosA_oB⟩
    · obtain ⟨oA, τA, tA, htmA, _, hboA, htA_clk, _, htimeA, _, _, _⟩ := hinv.invA.claim_settled_prov hstA
      rcases htimeA with ⟨hleqA, hceqA⟩ | htA_gt8W
      · obtain ⟨oA', hboA', hleq_p, _, _⟩ := hinv.invA.claim_prov (Or.inr hstA)
        have hoA_eq : oA = oA' := by rw [hboA] at hboA'; exact Option.some.inj (ok_inj hboA')
        exact ⟨oA, τA, tA, htmA, by rw [hoA_eq]; exact (hleq_p hleqA).2.1 hceqA⟩
      · rcases hfair_oc.2 oA τA tA htmA with hlt | heq | ⟨_, hnl_ocA⟩
        · have hB_sk := cfg.cm.skewB ocB.τ_pub
          have hA_sk := cfg.cm.skewA τA
          simp only [↓reduceIte, Bool.false_eq_true] at hocB_clk htA_clk
          omega
        · exact ⟨oA, τA, tA, htmA, by rw [heq, hocB_o]; exact hlosA_oB⟩
        · rw [hocB_o] at hnl_ocA; rw [hlosA_oB] at hnl_ocA; cases hnl_ocA
    · obtain ⟨τA, tA, hrefA, _, htA_clk, _, htA_gt, _, _, _, _⟩ := hinv.invA.refund_prov hstA
      have hlt := hfair_oc.1 τA tA hrefA
      have hB_sk := cfg.cm.skewB ocB.τ_pub
      have hA_sk := cfg.cm.skewA τA
      simp only [↓reduceIte, Bool.false_eq_true] at hocB_clk htA_clk
      omega
  · -- Case 2: Leg B terminated via `ClaimSettled(oB)`
    obtain ⟨oB', τB', tB', htmB', _, hboB, htB_clk, _, htimeB, _, _, _⟩ :=
      hinv.invB.claim_settled_prov hstB
    rw [htmB] at htmB'; injection htmB' with hpair; cases hpair
    obtain ⟨oB'', hboB'', hleqB_p, hceqB_p, hcpB_p⟩ := hinv.invB.claim_prov (Or.inr hstB)
    have hoB_eq : oB = oB'' := by rw [hboB] at hboB''; exact Option.some.inj (ok_inj hboB'')
    subst hoB_eq
    have hleqB : s.mB.local_equivocated = false := by
      cases hl : s.mB.local_equivocated with
      | false => rfl
      | true => have := (hleqB_p hl).1; rw [hwB] at this; cases this
    have htB_gt8W : cfg.D + 8 * (cfg.W : ℤ) < tB := by
      rcases htimeB with ⟨h1, _⟩ | h2
      · rw [hleqB] at h1; cases h1
      · exact h2
    simp only [Bool.false_eq_true, ↓reduceIte] at htB_clk
    have h_no_eqB_onA : ∀ eqB, s.pub_eqB_onA = some eqB → False := by
      intro eqB heqB
      obtain ⟨_, _, heqB_clk, _, heqB_7W⟩ := hinv.invA.eq_valid eqB heqB
      simp only [↓reduceIte] at heqB_clk
      rcases (hfair.eq_A_to_B eqB heqB).2 oB τB tB htmB with hlt | hleq_t
      · have hA_sk := cfg.cm.skewA eqB.τ_pub
        have hB_sk := cfg.cm.skewB τB
        omega
      · rw [hleqB] at hleq_t; cases hleq_t
    cases hceqB : s.mB.counter_equivocated with
    | true =>
      obtain ⟨_, _, eqA, heqA⟩ := hceqB_p hleqB hceqB
      obtain ⟨_, _, heqA_clk, _, heqA_7W⟩ := hinv.invB.eq_valid eqA heqA
      simp only [Bool.false_eq_true, ↓reduceIte] at heqA_clk
      have hfair_eq := hfair.eq_B_to_A eqA heqA
      rcases htermA with hstA | hstA | hstA
      · obtain ⟨oA, τA, tA, _, htmA, _, _, _, _, _, _, _, _⟩ := hinv.invA.settled_prov hstA
        cases hlosA : isLoseAllBool oA true with
        | true => exact ⟨oA, τA, tA, htmA, hlosA⟩
        | false =>
          exact False.elim (h_no_settled_nonloseA_vs_claimB hleqB htB_clk htB_gt8W hstA oA τA tA htmA hlosA)
      · obtain ⟨oA, τA, tA, htmA, _, hboA, htA_clk, _, htimeA, _, _, _⟩ := hinv.invA.claim_settled_prov hstA
        obtain ⟨oA', hboA', hleqA_p, _, _⟩ := hinv.invA.claim_prov (Or.inr hstA)
        have hoA_eq : oA = oA' := by rw [hboA] at hboA'; exact Option.some.inj (ok_inj hboA')
        have hleqA : s.mA.local_equivocated = true := by
          rcases hfair_eq.2 oA τA tA htmA with hlt | hlt_eq
          · rcases htimeA with ⟨hl, _⟩ | htA_gt8W
            · exact hl
            · have hB_sk := cfg.cm.skewB eqA.τ_pub
              have hA_sk := cfg.cm.skewA τA
              simp only [↓reduceIte] at htA_clk
              omega
          · exact hlt_eq
        have hceqA : s.mA.counter_equivocated = false := by
          cases hc : s.mA.counter_equivocated with
          | false => rfl
          | true =>
            obtain ⟨eqB, heqB⟩ := (hleqA_p hleqA).2.2 hc
            exact False.elim (h_no_eqB_onA eqB heqB)
        exact ⟨oA, τA, tA, htmA, by rw [hoA_eq]; exact (hleqA_p hleqA).2.1 hceqA⟩
      · obtain ⟨τA, tA, hrefA, _, htA_clk, _, htA_gt, _, _, _, _⟩ := hinv.invA.refund_prov hstA
        have hlt := hfair_eq.1 τA tA hrefA
        have hB_sk := cfg.cm.skewB eqA.τ_pub
        have hA_sk := cfg.cm.skewA τA
        simp only [↓reduceIte] at htA_clk
        omega
    | false =>
      obtain ⟨hstepB_le4, hcpB_cases⟩ := hcpB_p hleqB hceqB
      rcases hcpB_cases with ⟨eB, heB_mem, heB_step, heB_win, _⟩ | ⟨hnwB_contra, _⟩
      swap
      · rw [hwB] at hnwB_contra; cases hnwB_contra
      obtain ⟨hoB_der, heB_inw⟩ := heB_win hwB
      obtain ⟨_, heB_le4, heB_clk, _, heB_7W⟩ := hinv.invB.cp_valid eB heB_mem
      simp only [Bool.false_eq_true, ↓reduceIte] at heB_clk
      have hw_eB : isWinAllBool (deriveCp eB.cp) false = true := by rw [← hoB_der]; exact hwB
      have hfair_cp := hfair.cp_mirror_B_to_A eB heB_mem hw_eB heB_inw
      rcases htermA with hstA | hstA | hstA
      · obtain ⟨oA, τA, tA, _, htmA, _, _, _, _, _, _, _, _⟩ := hinv.invA.settled_prov hstA
        cases hlosA : isLoseAllBool oA true with
        | true => exact ⟨oA, τA, tA, htmA, hlosA⟩
        | false =>
          exact False.elim (h_no_settled_nonloseA_vs_claimB hleqB htB_clk htB_gt8W hstA oA τA tA htmA hlosA)
      · obtain ⟨oA, τA, tA, htmA, _, hboA, htA_clk, _, htimeA, _, _, _⟩ := hinv.invA.claim_settled_prov hstA
        simp only [↓reduceIte] at htA_clk
        cases hlosA : isLoseAllBool oA true with
        | true => exact ⟨oA, τA, tA, htmA, hlosA⟩
        | false =>
          exact False.elim (winAll_B_cp_claimSettled_A_contra hthr hinv hfair
            hstB htmB hwB hleqB htB_clk htB_gt8W h_no_eqB_onA
            heB_mem heB_step hw_eB heB_inw heB_le4 heB_clk heB_7W
            hstA htmA hboA htA_clk htimeA hlosA)
      · obtain ⟨τA, tA, hrefA, _, htA_clk, _, htA_gt, _, _, _, _⟩ := hinv.invA.refund_prov hstA
        have hlt := hfair_cp.1 τA tA hrefA
        have hB_sk := cfg.cm.skewB eB.τ_pub
        have hA_sk := cfg.cm.skewA τA
        simp only [↓reduceIte] at htA_clk
        nlinarith
  · obtain ⟨_, _, _, hnone, _⟩ := hinv.invB.refund_prov hstB
    rw [hnone] at htmB; cases htmB

/-- Helper: extract per-leg accounting inequalities for any terminal leg (`Settled | ClaimSettled | RefundedTimeout`). -/
theorem leg_terminal_accounting {cfg : AsyncMatchConfig} {is_p1 : Bool}
    {stake signed tr initPool maxW : ℕ} {m : CoreXMatch} {p : CoreXPool} {msf : CoreXMatchShortfall}
    {pub_cp : List PublishedCp} {pub_eq : Option PublishedEq} {pub_oc : Option PublishedOC}
    {pub_down : List PublishedDowngrade}
    {term : Option (XOutcomeCore × ℤ × ℤ)} {ref : Option (ℤ × ℤ)}
    {pay owed reimb : ℕ} {τ : ℤ}
    (hinv : LegInv cfg is_p1 stake signed tr initPool maxW m p msf
      pub_cp pub_eq pub_oc pub_down term ref pay owed reimb τ)
    (hterm : legIsTerminal m) :
    (legWonAll is_p1 term →
      pay + owed = stake + signed ∧ reimb = 0 ∧
      p.free_lamports.val + p.locked_lamports.val + tr = initPool ∧ owed = signed - tr) ∧
    (legLostAll is_p1 term →
      pay = 0 ∧ owed = 0 ∧ reimb = stake ∧
      p.free_lamports.val + p.locked_lamports.val = initPool + stake) ∧
    (¬ legWonAll is_p1 term →
      pay ≤ stake ∧ owed = 0 ∧ initPool ≤ p.free_lamports.val + p.locked_lamports.val) := by
  rcases hterm with hst | hst | hst
  · obtain ⟨o, τ_t, t_t, _, htm, _, _, _, _, _, hw, hl, hnw⟩ := hinv.settled_prov hst
    refine ⟨fun ⟨o', _, _, htm', hw'⟩ => ?_, fun ⟨o', _, _, htm', hl'⟩ => ?_, fun hnotw => ?_⟩
    · rw [htm] at htm'; injection htm' with hp; cases hp; exact hw hw'
    · rw [htm] at htm'; injection htm' with hp; cases hp; exact hl hl'
    · apply hnw
      cases hwo : isWinAllBool o is_p1 with
      | false => rfl
      | true => exact False.elim (hnotw ⟨o, τ_t, t_t, htm, hwo⟩)
  · obtain ⟨o, τ_t, t_t, htm, _, _, _, _, _, hw, hl, hnw⟩ := hinv.claim_settled_prov hst
    refine ⟨fun ⟨o', _, _, htm', hw'⟩ => ?_, fun ⟨o', _, _, htm', hl'⟩ => ?_, fun hnotw => ?_⟩
    · rw [htm] at htm'; injection htm' with hp; cases hp; exact hw hw'
    · rw [htm] at htm'; injection htm' with hp; cases hp; exact hl hl'
    · apply hnw
      cases hwo : isWinAllBool o is_p1 with
      | false => rfl
      | true => exact False.elim (hnotw ⟨o, τ_t, t_t, htm, hwo⟩)
  · obtain ⟨_, _, _, hnone, _, _, _, hpay, howed, _, hpool⟩ := hinv.refund_prov hst
    exact ⟨(fun ⟨_, _, _, htm, _⟩ => by rw [hnone] at htm; cases htm),
           (fun ⟨_, _, _, htm, _⟩ => by rw [hnone] at htm; cases htm),
           (fun _ => ⟨by omega, howed, by omega⟩)⟩

/-- **🏆 CONJECTURE 1 PART 1 — SHARP COUPLED ASYNCHRONOUS SAFETY THEOREM (General `eps ∈ {0, 1}`):**
    Dropping the "same outcome `o`" premise from `XchainCoreSoundness`, across **ARBITRARY
    interleaved asynchronous two-leg traces** of actual Aeneas-extracted `XchainCore.lean`
    functions (with mirror-lock clamping, `ISA-CHAIN-1` late-mirror claims, shortfall seniority,
    equivocation proofs, and arbitrary live `setConfig` rotations!), under:
    - **Half-open censorship (`eps = 0`):** `C + Δ_relay + 2*S ≤ W`
    - **Closed-interval censorship (`eps = 1`):** `C + Δ_relay + 2*S < W`
    we prove:
    1. **No-Dual-`WinAll`:** `¬ (legWonAll true s.termA ∧ legWonAll false s.termB)`
    2. **`WinAll` Forces Opposite `LoseAll`:**
       `legWonAll true s.termA → legLostAll false s.termB` and
       `legWonAll false s.termB → legLostAll true s.termA`
    3. **Zero Net Operator Float Extraction (Player + Shortfall-Creditor Payout Bound):**
       `(s.payA + s.owedA) + (s.payB + s.owedB) ≤ cfg.stakeA + cfg.stakeB`
       (and therefore `≤ (cfg.stakeA + cfg.stakeB) + (s.reimbA + s.reimbB)`)
    4. **Zero Net Operator Float Extraction (Combined Two-Pool Float Equity Neutrality):**
       `(cfg.initPoolTotalA + cfg.initPoolTotalB) + (s.owedA + s.owedB) ≤`
       `(s.pA.free_lamports.val + s.pA.locked_lamports.val) + (s.pB.free_lamports.val + s.pB.locked_lamports.val)`! -/
theorem conjecture1_sharp_safety {cfg : AsyncMatchConfig} {eps : ℕ} {s : AsyncTwoLegState}
    (hthr : cfg.C + cfg.Δ_relay + 2 * cfg.S + eps ≤ cfg.W)
    (hr : AsyncReachable cfg s)
    (hfair : WatchtowerFair cfg eps s)
    (htermA : legIsTerminal s.mA) (htermB : legIsTerminal s.mB) :
    ¬ (legWonAll true s.termA ∧ legWonAll false s.termB) ∧
    (legWonAll true s.termA → legLostAll false s.termB) ∧
    (legWonAll false s.termB → legLostAll true s.termA) ∧
    (s.payA + s.owedA) + (s.payB + s.owedB) ≤ cfg.stakeA + cfg.stakeB ∧
    (cfg.initPoolTotalA + cfg.initPoolTotalB) + (s.owedA + s.owedB) ≤
      (s.pA.free_lamports.val + s.pA.locked_lamports.val) +
      (s.pB.free_lamports.val + s.pB.locked_lamports.val) := by
  have hinv := asyncReachable_inv hr
  have hAB : legWonAll true s.termA → legLostAll false s.termB :=
    winAll_A_implies_loseAll_B hthr hr hfair htermA htermB
  have hBA : legWonAll false s.termB → legLostAll true s.termA :=
    winAll_B_implies_loseAll_A hthr hr hfair htermA htermB
  have hnodual : ¬ (legWonAll true s.termA ∧ legWonAll false s.termB) := by
    intro ⟨hwA, hwB⟩
    obtain ⟨oB1, _, _, ht1, hlB⟩ := hAB hwA
    obtain ⟨oB2, _, _, ht2, hwB'⟩ := hwB
    rw [ht1] at ht2; injection ht2 with hp; cases hp
    exact (win_all_lose_all_duality oB1 false).2.2.1 ⟨hwB', hlB⟩
  obtain ⟨hAw, hAl, hAnw⟩ := leg_terminal_accounting hinv.invA htermA
  obtain ⟨hBw, hBl, hBnw⟩ := leg_terminal_accounting hinv.invB htermB
  have htrA_le := cfg.htrA_le_signedA; have htrB_le := cfg.htrB_le_signedB
  have hsA_le := cfg.hsignedA_le_stakeB; have hsB_le := cfg.hsignedB_le_stakeA
  refine ⟨hnodual, hAB, hBA, ?_, ?_⟩
  · by_cases hwA : legWonAll true s.termA
    · have hlB := hAB hwA
      obtain ⟨hA1, _, _, _⟩ := hAw hwA
      obtain ⟨hB1, hB2, _, _⟩ := hBl hlB
      omega
    · by_cases hwB : legWonAll false s.termB
      · have hlA := hBA hwB
        obtain ⟨hA1, hA2, _, _⟩ := hAl hlA
        obtain ⟨hB1, _, _, _⟩ := hBw hwB
        omega
      · obtain ⟨hA1, hA2, _⟩ := hAnw hwA
        obtain ⟨hB1, hB2, _⟩ := hBnw hwB
        omega
  · by_cases hwA : legWonAll true s.termA
    · have hlB := hAB hwA
      obtain ⟨_, _, hAp, hAo⟩ := hAw hwA
      obtain ⟨_, hBo, _, hBp⟩ := hBl hlB
      omega
    · by_cases hwB : legWonAll false s.termB
      · have hlA := hBA hwB
        obtain ⟨_, hAo, _, hAp⟩ := hAl hlA
        obtain ⟨_, _, hBp, hBo⟩ := hBw hwB
        omega
      · obtain ⟨_, hAo, hAp⟩ := hAnw hwA
        obtain ⟨_, hBo, hBp⟩ := hBnw hwB
        omega

/-- Corollary for closed-interval single-chain censorship `[τ₀, τ₀ + C]` (`eps = 1`):
    strict inequality `C + Δ_relay + 2*S < W` implies full coupled safety! -/
theorem conjecture1_sharp_safety_closed {cfg : AsyncMatchConfig} {s : AsyncTwoLegState}
    (hthr : cfg.C + cfg.Δ_relay + 2 * cfg.S < cfg.W)
    (hr : AsyncReachable cfg s)
    (hfair : WatchtowerFair cfg 1 s)
    (htermA : legIsTerminal s.mA) (htermB : legIsTerminal s.mB) :
    ¬ (legWonAll true s.termA ∧ legWonAll false s.termB) ∧
    (legWonAll true s.termA → legLostAll false s.termB) ∧
    (legWonAll false s.termB → legLostAll true s.termA) ∧
    (s.payA + s.owedA) + (s.payB + s.owedB) ≤ cfg.stakeA + cfg.stakeB ∧
    (cfg.initPoolTotalA + cfg.initPoolTotalB) + (s.owedA + s.owedB) ≤
      (s.pA.free_lamports.val + s.pA.locked_lamports.val) +
      (s.pB.free_lamports.val + s.pB.locked_lamports.val) :=
  conjecture1_sharp_safety (by omega) hr hfair htermA htermB

/-! ## 6. Conjecture 1 Part 2 — Constructive Honest-Winner Liveness Theorem -/

/-- Helper: `local_equivocated = true` on either leg implies an equivocation proof exists
    for that leg's player (`EqProofA` on Leg A, `EqProofB` on Leg B). -/
theorem asyncReachable_local_eq_implies_proof {cfg : AsyncMatchConfig} {s : AsyncTwoLegState}
    (hr : AsyncReachable cfg s) :
    (s.mA.local_equivocated = true → ∃ st, cfg.EqProofA st) ∧
    (s.mB.local_equivocated = true → ∃ st, cfg.EqProofB st) := by
  induction hr with
  | init h =>
    rcases h with ⟨_, _, _, _, _, _, hA, _, hB, _⟩
    exact ⟨(fun ht => by rw [hA] at ht; cases ht), (fun ht => by rw [hB] at ht; cases ht)⟩
  | step hr_prev hstep ih =>
    cases hstep with
    | advance_time _ _ | live_config_rotate _ _ => exact ih
    | open_claimA cp now mA' _ _ hop =>
      have hsp := ok_val_of_res_spec (plan_open_xclaim_spec _ _ cp now) hop
      exact ⟨fun ht => ih.1 (by rw [← hsp.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.1]; exact ht), ih.2⟩
    | open_claimB cp now mB' _ _ hop =>
      have hsp := ok_val_of_res_spec (plan_open_xclaim_spec _ _ cp now) hop
      exact ⟨ih.1, fun ht => ih.2 (by rw [← hsp.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.1]; exact ht)⟩
    | supersede_claimA cp now mA' _ _ _ hsup _ =>
      have hsp := ok_val_of_res_spec (plan_supersede_xclaim_spec _ cp now) hsup
      exact ⟨fun ht => ih.1 (by rw [← hsp.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.1]; exact ht), ih.2⟩
    | supersede_claimB cp now mB' _ _ _ hsup _ =>
      have hsp := ok_val_of_res_spec (plan_supersede_xclaim_spec _ cp now) hsup
      exact ⟨ih.1, fun ht => ih.2 (by rw [← hsp.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.1]; exact ht)⟩
    | counter_equivA step now mA' _ _ hce =>
      have hsp := ok_val_of_res_spec (plan_counter_equivocation_spec _ step step true now) hce
      exact ⟨fun ht => ih.1 (by rw [← hsp.2.2.2.2.2.2.2.2.1]; exact ht), ih.2⟩
    | counter_equivB step now mB' _ _ hce =>
      have hsp := ok_val_of_res_spec (plan_counter_equivocation_spec _ step step true now) hce
      exact ⟨ih.1, fun ht => ih.2 (by rw [← hsp.2.2.2.2.2.2.2.2.1]; exact ht)⟩
    | local_equivA step _ heq _ => exact ⟨fun _ => ⟨step, heq⟩, ih.2⟩
    | local_equivB step _ heq _ => exact ⟨ih.1, fun _ => ⟨step, heq⟩⟩
    | downgrade_claimA _ _ _ _ _ _ _ hdown =>
      have hsp := ok_val_of_res_spec (plan_downgrade_xclaim_with_cert_spec _ _ _) hdown
      exact ⟨(fun ht => by rw [hsp.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.1] at ht; cases ht), ih.2⟩
    | downgrade_claimB _ _ _ _ _ _ _ hdown =>
      have hsp := ok_val_of_res_spec (plan_downgrade_xclaim_with_cert_spec _ _ _) hdown
      exact ⟨ih.1, (fun ht => by rw [hsp.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.1] at ht; cases ht)⟩
    | settle_ocA _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ hset _ =>
      have hsp := ok_val_of_res_spec (plan_settle_xmatch_spec _ _ _ _ _ _ _ _ _ _ _) hset
      exact ⟨fun ht => ih.1 (by rw [hsp.2.2.2.2.1] at ht; exact ht), ih.2⟩
    | settle_ocB _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ hset _ =>
      have hsp := ok_val_of_res_spec (plan_settle_xmatch_spec _ _ _ _ _ _ _ _ _ _ _) hset
      exact ⟨ih.1, fun ht => ih.2 (by rw [hsp.2.2.2.2.1] at ht; exact ht)⟩
    | settle_claimA _ _ _ _ _ _ _ _ _ _ _ _ hset _ =>
      have hsp := ok_val_of_res_spec (plan_settle_xclaim_spec _ _ _ _ _ _ _ _ _) hset
      exact ⟨fun ht => ih.1 (by rw [hsp.2.2.2.1] at ht; exact ht), ih.2⟩
    | settle_claimB _ _ _ _ _ _ _ _ _ _ _ _ hset _ =>
      have hsp := ok_val_of_res_spec (plan_settle_xclaim_spec _ _ _ _ _ _ _ _ _) hset
      exact ⟨ih.1, fun ht => ih.2 (by rw [hsp.2.2.2.1] at ht; exact ht)⟩
    | refund_timeoutA _ _ _ _ _ _ _ _ _ href _ =>
      have hsp := ok_val_of_res_spec (plan_refund_xmatch_spec _ _ RefundKindCore.Timeout _ _ _ _ _) href
      exact ⟨fun ht => ih.1 (by rw [(hsp.2.2.2 rfl).2.2.1] at ht; exact ht), ih.2⟩
    | refund_timeoutB _ _ _ _ _ _ _ _ _ href _ =>
      have hsp := ok_val_of_res_spec (plan_refund_xmatch_spec _ _ RefundKindCore.Timeout _ _ _ _ _) href
      exact ⟨ih.1, fun ht => ih.2 (by rw [(hsp.2.2.2 rfl).2.2.1] at ht; exact ht)⟩

/-- Helper: on any reachable state where `clockA τ ≤ D` (resp. `clockB τ ≤ D`), any un-equivocated
    `Claiming` leg has its exact uncapped `deriveCp` outcome (since all pre-`D` submissions are in-window!). -/
theorem asyncReachable_preD_uncapped {cfg : AsyncMatchConfig} {s : AsyncTwoLegState}
    (hr : AsyncReachable cfg s) :
    (cfg.cm.clockA s.τ ≤ cfg.D → s.mA.status = XMatchStatusCore.Claiming →
      s.mA.local_equivocated = false → s.mA.counter_equivocated = false →
      ∃ cp, cfg.ValidCp cp ∧ cp.step_count = s.mA.best_step_count ∧
        outcome_from_u8 s.mA.best_outcome_kind = ok (some (deriveCp cp))) ∧
    (cfg.cm.clockB s.τ ≤ cfg.D → s.mB.status = XMatchStatusCore.Claiming →
      s.mB.local_equivocated = false → s.mB.counter_equivocated = false →
      ∃ cp, cfg.ValidCp cp ∧ cp.step_count = s.mB.best_step_count ∧
        outcome_from_u8 s.mB.best_outcome_kind = ok (some (deriveCp cp))) := by
  induction hr with
  | init h =>
    rcases h with ⟨hA, hB, _⟩
    exact ⟨(fun _ hs => by rw [hA] at hs; cases hs), (fun _ hs => by rw [hB] at hs; cases hs)⟩
  | step hr_prev hstep ih =>
    have hinv := asyncReachable_inv hr_prev
    cases hstep with
    | advance_time τ' hle =>
      exact ⟨fun hA => ih.1 (le_trans (cfg.cm.monoA _ _ hle) hA),
             fun hB => ih.2 (le_trans (cfg.cm.monoB _ _ hle) hB)⟩
    | live_config_rotate _ _ => exact ih
    | open_claimA cp now mA' hv _ hop =>
      have hsp := ok_val_of_res_spec (plan_open_xclaim_spec _ _ cp now) hop
      exact ⟨fun _ _ _ _ => ⟨cp, hv, hsp.2.2.2.2.2.1.symm, hsp.2.2.2.2.2.2.2.1⟩, ih.2⟩
    | open_claimB cp now mB' hv _ hop =>
      have hsp := ok_val_of_res_spec (plan_open_xclaim_spec _ _ cp now) hop
      exact ⟨ih.1, fun _ _ _ _ => ⟨cp, hv, hsp.2.2.2.2.2.1.symm, hsp.2.2.2.2.2.2.2.1⟩⟩
    | supersede_claimA cp now mA' _ hv hclk hsup _ =>
      have hsp := ok_val_of_res_spec (plan_supersede_xclaim_spec _ cp now) hsup
      obtain ⟨_, o', _, _, ho'_ok, hin, _⟩ := plan_supersede_xclaim_branch_provenance _ mA' cp now hsup
      refine ⟨fun hclkA _ _ _ => ?_, ih.2⟩
      have hmd := hinv.invA.md_eq; have hw := hinv.invA.w_eq
      obtain ⟨ho_raw, _⟩ := hin (by rw [hmd, hw]; nlinarith)
      change o' = deriveCp cp at ho_raw
      exact ⟨cp, hv, hsp.2.2.2.2.2.2.2.1.symm, by rw [← ho_raw]; exact ho'_ok⟩
    | supersede_claimB cp now mB' _ hv hclk hsup _ =>
      have hsp := ok_val_of_res_spec (plan_supersede_xclaim_spec _ cp now) hsup
      obtain ⟨_, o', _, _, ho'_ok, hin, _⟩ := plan_supersede_xclaim_branch_provenance _ mB' cp now hsup
      refine ⟨ih.1, fun hclkB _ _ _ => ?_⟩
      have hmd := hinv.invB.md_eq; have hw := hinv.invB.w_eq
      obtain ⟨ho_raw, _⟩ := hin (by rw [hmd, hw]; nlinarith)
      change o' = deriveCp cp at ho_raw
      exact ⟨cp, hv, hsp.2.2.2.2.2.2.2.1.symm, by rw [← ho_raw]; exact ho'_ok⟩
    | counter_equivA step now mA' _ _ hce =>
      have hsp := ok_val_of_res_spec (plan_counter_equivocation_spec _ step step true now) hce
      exact ⟨(fun _ _ _ hcf => by rw [hsp.2.2.2.2.2.2.2.1] at hcf; cases hcf), ih.2⟩
    | counter_equivB step now mB' _ _ hce =>
      have hsp := ok_val_of_res_spec (plan_counter_equivocation_spec _ step step true now) hce
      exact ⟨ih.1, (fun _ _ _ hcf => by rw [hsp.2.2.2.2.2.2.2.1] at hcf; cases hcf)⟩
    | local_equivA step mA' _ hle =>
      have hsp := ok_val_of_res_spec (plan_local_equivocation_spec _ step step true) hle
      exact ⟨(fun _ _ hlf _ => by rw [hsp.2.2.2.2.2.2.1] at hlf; cases hlf), ih.2⟩
    | local_equivB step mB' _ hle =>
      have hsp := ok_val_of_res_spec (plan_local_equivocation_spec _ step step true) hle
      exact ⟨ih.1, (fun _ _ hlf _ => by rw [hsp.2.2.2.2.2.2.1] at hlf; cases hlf)⟩
    | downgrade_claimA _ _ _ _ _ hclk hpast _ =>
      exact ⟨(fun hpre _ _ _ => False.elim (by dsimp only at hpre; rw [hclk] at hpast; have := cfg.hW_gt_2S; omega)), ih.2⟩
    | downgrade_claimB _ _ _ _ _ hclk hpast _ =>
      exact ⟨ih.1, (fun hpre _ _ _ => False.elim (by dsimp only at hpre; rw [hclk] at hpast; have := cfg.hW_gt_2S; omega))⟩
    | settle_ocA _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ hset _ =>
      have hsp := ok_val_of_res_spec (plan_settle_xmatch_spec _ _ _ _ _ _ _ _ _ _ _) hset
      exact ⟨(fun _ hs => by rw [hsp.2.2.2.2.1] at hs; cases hs), ih.2⟩
    | settle_ocB _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ hset _ =>
      have hsp := ok_val_of_res_spec (plan_settle_xmatch_spec _ _ _ _ _ _ _ _ _ _ _) hset
      exact ⟨ih.1, (fun _ hs => by rw [hsp.2.2.2.2.1] at hs; cases hs)⟩
    | settle_claimA _ _ _ _ _ _ _ _ _ _ _ _ hset _ =>
      have hsp := ok_val_of_res_spec (plan_settle_xclaim_spec _ _ _ _ _ _ _ _ _) hset
      exact ⟨(fun _ hs => by rw [hsp.2.2.2.1] at hs; cases hs), ih.2⟩
    | settle_claimB _ _ _ _ _ _ _ _ _ _ _ _ hset _ =>
      have hsp := ok_val_of_res_spec (plan_settle_xclaim_spec _ _ _ _ _ _ _ _ _) hset
      exact ⟨ih.1, (fun _ hs => by rw [hsp.2.2.2.1] at hs; cases hs)⟩
    | refund_timeoutA _ _ _ _ _ _ _ _ _ href _ =>
      have hsp := ok_val_of_res_spec (plan_refund_xmatch_spec _ _ RefundKindCore.Timeout _ _ _ _ _) href
      exact ⟨(fun _ hs => by rw [(hsp.2.2.2 rfl).2.2.1] at hs; cases hs), ih.2⟩
    | refund_timeoutB _ _ _ _ _ _ _ _ _ href _ =>
      have hsp := ok_val_of_res_spec (plan_refund_xmatch_spec _ _ RefundKindCore.Timeout _ _ _ _ _) href
      exact ⟨ih.1, (fun _ hs => by rw [(hsp.2.2.2 rfl).2.2.1] at hs; cases hs)⟩

/-- Helper: constructive `plan_settle_shortfall` execution whenever `total_shortfall + pending ≤ U64.MAX`
    and `owed = 0`. -/
theorem plan_settle_shortfall_ok (psf : CoreXPoolShortfall) (msf : CoreXMatchShortfall)
    (o : XOutcomeCore) (is_p1 : Bool)
    (howed0 : msf.owed_shortfall_lamports = 0#u64)
    (hcap : psf.total_shortfall_lamports.val + msf.pending_shortfall_lamports.val ≤ 2 ^ 64 - 1) :
    ∃ psf' msf' newly_owed,
      plan_settle_shortfall psf msf o is_p1 = ok (core.result.Result.Ok (psf', msf', newly_owed)) := by
  have ⟨hcase0, _, hwin_ok⟩ := plan_settle_shortfall_exact psf msf o is_p1
  by_cases hp0 : msf.pending_shortfall_lamports.val = 0
  · obtain ⟨psf', msf', heq, _⟩ := hcase0 (Or.inl hp0); exact ⟨psf', msf', 0#u64, heq⟩
  · cases hw : isWinAllBool o is_p1 with
    | false =>
      obtain ⟨psf', msf', heq, _⟩ := hcase0 (Or.inr hw); exact ⟨psf', msf', 0#u64, heq⟩
    | true =>
      have h0v : (0#u64 : Std.U64).val = 0 := by decide
      have how_cap : msf.owed_shortfall_lamports.val + msf.pending_shortfall_lamports.val ≤ 2 ^ 64 - 1 := by
        have := u64_val_lt msf.pending_shortfall_lamports; rw [howed0, h0v]; omega
      obtain ⟨psf', msf', heq, _⟩ := hwin_ok (by omega) hw hcap how_cap
      exact ⟨psf', msf', msf.pending_shortfall_lamports, heq⟩

/-- Helper: `AsyncSteps` transitivity. -/
theorem asyncSteps_trans {cfg : AsyncMatchConfig} {s₁ s₂ s₃ : AsyncTwoLegState}
    (h1 : AsyncSteps cfg s₁ s₂) (h2 : AsyncSteps cfg s₂ s₃) : AsyncSteps cfg s₁ s₃ := by
  induction h1 with
  | refl _ => exact h2
  | step hs _ ih => exact AsyncSteps.step hs (ih h2)

/-- **🏆 CONJECTURE 1 PART 2 — CONSTRUCTIVE HONEST-WINNER LIVENESS THEOREM:**
    Suppose honest Player 1 on Leg A holds a valid winning checkpoint `cp_w` (`k ≤ 4`,
    `isWinAllBool (deriveCp cp_w) true = true`), P1 never equivocated, no higher-step valid
    checkpoint exists, and no conflicting valid `OutcomeCert` exists.
    Starting from **ANY reachable pre-`D` state `s`** (including states with adversarial
    lower-step `ISA-CHAIN-1` late-mirror poisoning, clamped mirror-locks `trancheA ≤ signedA`,
    and prior live `setConfig` rotations!), under `C + Δ_relay + 2*S + eps ≤ W`
    (half-open `eps = 0` or closed `eps = 1`):
    there exists an explicit finite `AsyncSteps` watchtower-relayed continuation `s →* s'`
    executing actual Aeneas `XchainCore` functions where:
    1. Both legs reach terminal settlement within `clockA s'.τ ≤ D + 8*W + 2*S + 1`;
    2. Honest winner P1 receives **100% of `stakeA + signedA`** (`s'.payA + s'.owedA = cfg.stakeA + cfg.signedA`,
       directly + via senior `owed_shortfall`);
    3. Opposite Leg B settles **`LoseAll`** (`s'.payB = 0 ∧ s'.owedB = 0 ∧ s'.reimbB = cfg.stakeB`,
       never winning and never refunding!). -/
theorem conjecture1_honest_winner_liveness
    {cfg : AsyncMatchConfig} {eps : ℕ} {s : AsyncTwoLegState}
    (cp_w : CoreCheckpoint)
    (hthr : cfg.C + cfg.Δ_relay + 2 * cfg.S + eps ≤ cfg.W)
    (hr : AsyncReachable cfg s)
    (hpreA : cfg.cm.clockA s.τ ≤ cfg.D)
    (hpreB : cfg.cm.clockB s.τ ≤ cfg.D)
    (hvalid_w : cfg.ValidCp cp_w)
    (hstep_w : cp_w.step_count.val ≤ 4)
    (hwin_w : isWinAllBool (deriveCp cp_w) true = true)
    (hno_eqA : ∀ st, ¬ cfg.EqProofA st)
    (hmax_step : ∀ cp, cfg.ValidCp cp → cp.step_count.val ≤ cp_w.step_count.val)
    (hno_conf_oc : ∀ o sc, cfg.ValidOC o sc → isWinAllBool o true = true)
    -- Pool & rent operational feasibility for settlement execution
    (bpsA bpsB : Std.U16) (tfinA tfinB : Bool)
    (plA prA xlA xrA plB prB xlB xrB : Std.U64)
    (hbpsA_lo : 2000 ≤ bpsA.val) (hbpsA_hi : bpsA.val ≤ 8000)
    (hbpsB_lo : 2000 ≤ bpsB.val) (hbpsB_hi : bpsB.val ≤ 8000)
    (htrA_lock : cfg.trancheA ≤ s.pA.locked_lamports.val)
    (htrB_lock : cfg.trancheB ≤ s.pB.locked_lamports.val)
    (hfreeA_cap : s.pA.free_lamports.val + cfg.trancheA + cfg.stakeA ≤ 2 ^ 64 - 1)
    (hfreeB_cap : s.pB.free_lamports.val + cfg.trancheB + cfg.stakeB ≤ 2 ^ 64 - 1)
    (hplA_rent : prA.val + cfg.trancheA ≤ plA.val) (hxlA_rent : xrA.val + cfg.stakeA ≤ xlA.val)
    (hplB_rent : prB.val + cfg.trancheB ≤ plB.val) (hxlB_rent : xrB.val + cfg.stakeB ≤ xlB.val)
    (hsfA_ow0 : s.msfA.owed_shortfall_lamports = 0#u64)
    (hsfB_ow0 : s.msfB.owed_shortfall_lamports = 0#u64)
    (hsfA_cap : s.psfA.total_shortfall_lamports.val + (cfg.signedA - cfg.trancheA) ≤ 2 ^ 64 - 1)
    (hsfB_cap : s.psfB.total_shortfall_lamports.val + (cfg.signedB - cfg.trancheB) ≤ 2 ^ 64 - 1) :
    ∃ s',
      AsyncSteps cfg s s' ∧
      AsyncReachable cfg s' ∧
      legIsTerminal s'.mA ∧ legIsTerminal s'.mB ∧
      s'.payA + s'.owedA = cfg.stakeA + cfg.signedA ∧
      s'.payB = 0 ∧ s'.owedB = 0 ∧ s'.reimbB = cfg.stakeB ∧
      cfg.cm.clockA s'.τ ≤ cfg.D + 8 * (cfg.W : ℤ) + 2 * (cfg.S : ℤ) + 1 := by
  have hinv := asyncReachable_inv hr
  have hlosB_w : isLoseAllBool (deriveCp cp_w) false = true :=
    (opposite_leg_win_lose_iff (deriveCp cp_w) true).1.mp hwin_w
  have hk_pos : 1 ≤ cp_w.step_count.val := deriveClaimPure_winAll_step_pos cp_w true hwin_w
  have hleqA_f : s.mA.local_equivocated = false := by
    cases h : s.mA.local_equivocated with
    | false => rfl
    | true =>
      obtain ⟨st, hpr⟩ := (asyncReachable_local_eq_implies_proof hr).1 h
      exact False.elim (hno_eqA st hpr)
  have hD_lo := cfg.hD_lo; have hD_hi := cfg.hD_hi
  have hW_maxA := cfg.hW_le_maxA; have hW_maxB := cfg.hW_le_maxB
  have hW_2S := cfg.hW_gt_2S
  -- Advance global time to `τ₁ := max s.τ (D - S)` so `D - 2S ≤ clockA τ₁ ≤ D + 2S < D + W`!
  set τ₁ : ℤ := max s.τ (cfg.D - (cfg.S : ℤ))
  have hsτ_le : s.τ ≤ cfg.D + (cfg.S : ℤ) := by have := cfg.cm.skewA s.τ; omega
  have hτ₁_lo : cfg.D - (cfg.S : ℤ) ≤ τ₁ := le_max_right _ _
  have hτ₁_hi : τ₁ ≤ cfg.D + (cfg.S : ℤ) := max_le hsτ_le (by omega)
  have hclkA1_lo : -(2 ^ 63 : ℤ) ≤ cfg.cm.clockA τ₁ := by have := cfg.cm.skewA τ₁; omega
  have hclkA1_hi : cfg.cm.clockA τ₁ ≤ 2 ^ 63 - 1 := by have := cfg.cm.skewA τ₁; omega
  let nowA1 : Std.I64 := mkI64 (cfg.cm.clockA τ₁) hclkA1_lo hclkA1_hi
  have hnowA1_val : nowA1.val = cfg.cm.clockA τ₁ := mkI64_val _ _ _
  have hkw_ge : (cfg.W : ℤ) ≤ (cp_w.step_count.val : ℤ) * (cfg.W : ℤ) := by
    have h1 := mul_le_mul_of_nonneg_right (show (1 : ℤ) ≤ (cp_w.step_count.val : ℤ) by omega) (by omega : (0 : ℤ) ≤ (cfg.W : ℤ))
    simpa using h1
  have hnowA1_le : nowA1.val ≤ cfg.D + ((cp_w.step_count.val : ℤ) + 1) * (cfg.W : ℤ) := by
    have := cfg.cm.skewA τ₁
    have hexp : ((cp_w.step_count.val : ℤ) + 1) * (cfg.W : ℤ) =
        (cp_w.step_count.val : ℤ) * (cfg.W : ℤ) + (cfg.W : ℤ) := by ring
    omega
  let s₀ : AsyncTwoLegState := { s with τ := τ₁ }
  have hst0 : AsyncSteps cfg s s₀ :=
    AsyncSteps.step (AsyncStep.advance_time s τ₁ (le_max_left _ _)) (AsyncSteps.refl _)
  have hr₀ : AsyncReachable cfg s₀ := asyncSteps_preserves_reachable hr hst0
  have hinv₀ := asyncReachable_inv hr₀
  -- Step 1: Ensure Leg A is `Settled(WinAll)` or `Claiming(WinAll)` at `τ₁`!
  have hstep1 : ∃ s₁, AsyncSteps cfg s₀ s₁ ∧ s₁.τ = τ₁ ∧
      s₁.pA = s.pA ∧ s₁.pB = s.pB ∧ s₁.mB = s.mB ∧
      s₁.psfA = s.psfA ∧ s₁.msfA = s.msfA ∧ s₁.psfB = s.psfB ∧ s₁.msfB = s.msfB ∧
      s₁.payB = s.payB ∧ s₁.owedB = s.owedB ∧ s₁.reimbB = s.reimbB ∧
      ((s₁.mA.status = XMatchStatusCore.Settled ∧ s₁.payA + s₁.owedA = cfg.stakeA + cfg.signedA) ∨
       (s₁.mA.status = XMatchStatusCore.Claiming ∧
        ∃ oA, outcome_from_u8 s₁.mA.best_outcome_kind = ok (some oA) ∧ isWinAllBool oA true = true)) := by
    rcases hinv.invA.status_valid with hstA | hstA | hstA | hstA | hstA
    · -- Leg A is `Locked`: open `cp_w` in-window at `τ₁`!
      obtain ⟨mA', hmA', hmA'_st, _, hmA'_bo⟩ := plan_open_xclaim_ok_fresh s₀.mA s₀.pA cp_w nowA1
        hstA hleqA_f hstep_w (by dsimp [s₀]; rw [hinv.invA.cwe_eq, hinv.invA.md_eq, hinv.invA.w_eq])
        (by dsimp [s₀]; rw [hinv.invA.md_eq]; omega)
        (by dsimp [s₀]; rw [hinv.invA.md_eq, hinv.invA.w_eq]; omega)
        (Or.inl (by dsimp [s₀]; rw [hinv.invA.md_eq, hinv.invA.w_eq]; exact hnowA1_le))
      have hcode_w : outcome_from_u8 mA'.best_outcome_kind = ok (some (deriveCp cp_w)) := by
        rw [hmA'_bo]; exact (outcome_u8_bijection _ _).mpr (outcome_to_u8_spec _)
      exact ⟨_, AsyncSteps.step (AsyncStep.open_claimA s₀ cp_w nowA1 mA' hvalid_w hnowA1_val hmA')
        (AsyncSteps.refl _), rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl,
        Or.inr ⟨hmA'_st, deriveCp cp_w, hcode_w, hwin_w⟩⟩
    · -- Leg A is `Claiming`: either `counter_equivocated = true` (already `WinAll`),
      -- or `best_step < cp_w.step` (supersede in-window!), or `best_step = cp_w.step` (already `WinAll`!)
      cases hceqA : s.mA.counter_equivocated with
      | true =>
        obtain ⟨oA, hoA, _, hcb, _⟩ := hinv.invA.claim_prov (Or.inl hstA)
        have hwA_ok : isWinAllBool oA true = true := by
          rcases (hcb hleqA_f hceqA).2.1 with hw | ⟨d, _, _, hvoc, hnw, _⟩
          · exact hw
          · have := hno_conf_oc oA d.step hvoc; rw [this] at hnw; cases hnw
        exact ⟨s₀, AsyncSteps.refl _, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl,
          Or.inr ⟨hstA, oA, hoA, hwA_ok⟩⟩
      | false =>
        obtain ⟨cpA, hcpA_v, hcpA_st, hcpA_bo⟩ :=
          (asyncReachable_preD_uncapped hr).1 hpreA hstA hleqA_f hceqA
        have hle_w : s.mA.best_step_count.val ≤ cp_w.step_count.val := by
          rw [← hcpA_st]; exact hmax_step cpA hcpA_v
        rcases Nat.eq_or_lt_of_le hle_w with heq_st | hlt_st
        · have hsame : deriveCp cpA = deriveCp cp_w := by
            by_contra hne
            have hseq : cpA.step_count = cp_w.step_count := UScalar.eq_of_val_eq (by rw [hcpA_st]; exact heq_st)
            exact hno_eqA cpA.step_count (cfg.hSameStepEq cpA cp_w hcpA_v hvalid_w hseq hne).1
          exact ⟨s₀, AsyncSteps.refl _, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl,
            Or.inr ⟨hstA, deriveCp cp_w, by dsimp [s₀]; rw [← hsame]; exact hcpA_bo, hwin_w⟩⟩
        · have hbo_le8 : s₀.mA.best_outcome_kind.val ≤ 8 := by
            by_contra hgt8
            have := (outcome_to_from_u8 s₀.mA.best_outcome_kind).2 (by omega)
            dsimp [s₀] at this; rw [hcpA_bo] at this; cases ok_inj this
          obtain ⟨mA', hmA', hmA'_st, _, hmA'_bo⟩ := plan_supersede_xclaim_ok_fresh s₀.mA cp_w nowA1
            hstA hleqA_f hbo_le8 hlt_st hstep_w
            (by dsimp [s₀]; rw [hinv.invA.cwe_eq, hinv.invA.md_eq, hinv.invA.w_eq])
            (by dsimp [s₀]; rw [hinv.invA.md_eq]; omega)
            (by dsimp [s₀]; rw [hinv.invA.md_eq, hinv.invA.w_eq]; omega)
            (Or.inl (by dsimp [s₀]; rw [hinv.invA.md_eq, hinv.invA.w_eq]; exact hnowA1_le))
          have hcode_w : outcome_from_u8 mA'.best_outcome_kind = ok (some (deriveCp cp_w)) := by
            rw [hmA'_bo]; exact (outcome_u8_bijection _ _).mpr (outcome_to_u8_spec _)
          exact ⟨_, AsyncSteps.step
            (AsyncStep.supersede_claimA s₀ cp_w nowA1 mA' (deriveCp cp_w) hvalid_w hnowA1_val hmA' hcode_w)
            (AsyncSteps.refl _), rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl,
            Or.inr ⟨hmA'_st, deriveCp cp_w, hcode_w, hwin_w⟩⟩
    · -- Leg A already `Settled`: by `hno_conf_oc`, MUST already be `WinAll`!
      obtain ⟨oA, _, _, ocA, _, _, hocA_eq, hocA_o, _, _, hw_acc, _, _⟩ := hinv.invA.settled_prov hstA
      obtain ⟨hocA_v, _, _, _⟩ := hinv.invA.oc_valid ocA hocA_eq
      have hwA : isWinAllBool oA true = true := by rw [← hocA_o]; exact hno_conf_oc _ _ hocA_v
      exact ⟨s₀, AsyncSteps.refl _, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl,
        Or.inl ⟨hstA, (hw_acc hwA).1⟩⟩
    · -- Leg A `ClaimSettled` before `D`: impossible (`local_eq = false` and `clockA s.τ ≤ D < D + 8W`)!
      obtain ⟨_, τ_t, t_t, _, _, _, hclk_t, hle_τ, htime_t, _, _, _⟩ := hinv.invA.claim_settled_prov hstA
      rcases htime_t with ⟨hl, _⟩ | hgt8W
      · rw [hleqA_f] at hl; cases hl
      · simp only [↓reduceIte] at hclk_t
        have := cfg.cm.monoA τ_t s.τ hle_τ; omega
    · -- Leg A `RefundedTimeout` before `D`: impossible!
      obtain ⟨τ_r, t_r, _, _, hclk_r, hle_τ, hgt8W, _, _, _, _⟩ := hinv.invA.refund_prov hstA
      simp only [↓reduceIte] at hclk_r
      have := cfg.cm.monoA τ_r s.τ hle_τ; omega
  obtain ⟨s₁, hst1, hs1_τ, hs1_pA, hs1_pB, hs1_mB, hs1_psfA, hs1_msfA, hs1_psfB, hs1_msfB,
    hs1_payB, hs1_owedB, hs1_reimbB, hs1_A⟩ := hstep1
  have hr₁ : AsyncReachable cfg s₁ := asyncSteps_preserves_reachable hr₀ hst1
  have hinv₁ := asyncReachable_inv hr₁
  -- Step 2: Advance to watchtower relay time `τ₂ := τ₁ + Δ_relay + C + eps` and mirror `cp_w` (`LoseAll`) onto Leg B!
  set τ₂ : ℤ := τ₁ + (cfg.Δ_relay : ℤ) + (cfg.C : ℤ) + (eps : ℤ)
  have hclkB2_lo : -(2 ^ 63 : ℤ) ≤ cfg.cm.clockB τ₂ := by have := cfg.cm.skewB τ₂; omega
  have hclkB2_hi : cfg.cm.clockB τ₂ ≤ 2 ^ 63 - 1 := by have := cfg.cm.skewB τ₂; omega
  let nowB2 : Std.I64 := mkI64 (cfg.cm.clockB τ₂) hclkB2_lo hclkB2_hi
  have hnowB2_val : nowB2.val = cfg.cm.clockB τ₂ := mkI64_val _ _ _
  have hnowB2_le : nowB2.val ≤ cfg.D + ((cp_w.step_count.val : ℤ) + 2) * (cfg.W : ℤ) := by
    have := cfg.cm.skewB τ₂
    have hexp : ((cp_w.step_count.val : ℤ) + 2) * (cfg.W : ℤ) =
        (cp_w.step_count.val : ℤ) * (cfg.W : ℤ) + 2 * (cfg.W : ℤ) := by ring
    omega
  let s₁' : AsyncTwoLegState := { s₁ with τ := τ₂ }
  have hst1' : AsyncSteps cfg s₁ s₁' :=
    AsyncSteps.step (AsyncStep.advance_time s₁ τ₂ (by rw [hs1_τ]; omega)) (AsyncSteps.refl _)
  have hceqB_of_claiming : s.mB.status = XMatchStatusCore.Claiming → s.mB.counter_equivocated = false := by
    intro hstB
    cases hc : s.mB.counter_equivocated with
    | false => rfl
    | true =>
      obtain ⟨_, _, hleq_p, hceq_p, _⟩ := hinv.invB.claim_prov (Or.inl hstB)
      cases hl : s.mB.local_equivocated with
      | true =>
        obtain ⟨eqA, heqA⟩ := (hleq_p hl).2.2 hc
        exact False.elim (hno_eqA eqA.step (hinv.invB.eq_valid eqA heqA).1)
      | false =>
        obtain ⟨_, _, eqA, heqA⟩ := hceq_p hl hc
        exact False.elim (hno_eqA eqA.step (hinv.invB.eq_valid eqA heqA).1)
  have hstep2 : ∃ s₂, AsyncSteps cfg s₁' s₂ ∧ s₂.τ = τ₂ ∧
      s₂.mA = s₁.mA ∧ s₂.pA = s.pA ∧ s₂.pB = s.pB ∧
      s₂.psfA = s.psfA ∧ s₂.msfA = s.msfA ∧ s₂.psfB = s.psfB ∧ s₂.msfB = s.msfB ∧
      s₂.payA = s₁.payA ∧ s₂.owedA = s₁.owedA ∧
      ((legIsTerminal s₂.mB ∧ s₂.payB = 0 ∧ s₂.owedB = 0 ∧ s₂.reimbB = cfg.stakeB) ∨
       (s₂.mB.status = XMatchStatusCore.Claiming ∧
        ∃ oB, outcome_from_u8 s₂.mB.best_outcome_kind = ok (some oB) ∧ isLoseAllBool oB false = true)) := by
    rcases hinv.invB.status_valid with hstB | hstB | hstB | hstB | hstB
    · -- Leg B is `Locked`: mirror `cp_w` (`LoseAll` on B) at `τ₂`!
      have hleqB_f : s₁'.mB.local_equivocated = false := by
        dsimp [s₁']; rw [hs1_mB]; exact (hinv.invB.locked_clean hstB).1
      obtain ⟨mB', hmB', hmB'_st, _, hmB'_bo⟩ := plan_open_xclaim_ok_fresh s₁'.mB s₁'.pB cp_w nowB2
        (by dsimp [s₁']; rw [hs1_mB]; exact hstB) hleqB_f hstep_w
        (by dsimp [s₁']; rw [hs1_mB, hinv.invB.cwe_eq, hinv.invB.md_eq, hinv.invB.w_eq])
        (by dsimp [s₁']; rw [hs1_mB, hinv.invB.md_eq]; omega)
        (by dsimp [s₁']; rw [hs1_mB, hinv.invB.md_eq, hinv.invB.w_eq]; omega)
        (Or.inr ⟨by dsimp [s₁']; rw [hs1_mB, hinv.invB.is_p1_eq]; exact hlosB_w,
          by dsimp [s₁']; rw [hs1_mB, hinv.invB.md_eq, hinv.invB.w_eq]; exact hnowB2_le⟩)
      have hcode_w : outcome_from_u8 mB'.best_outcome_kind = ok (some (deriveCp cp_w)) := by
        rw [hmB'_bo]; exact (outcome_u8_bijection _ _).mpr (outcome_to_u8_spec _)
      exact ⟨_, AsyncSteps.step (AsyncStep.open_claimB s₁' cp_w nowB2 mB' hvalid_w hnowB2_val hmB')
        (AsyncSteps.refl _), rfl, rfl, hs1_pA, hs1_pB, hs1_psfA, hs1_msfA, hs1_psfB, hs1_msfB,
        rfl, rfl, Or.inr ⟨hmB'_st, deriveCp cp_w, hcode_w, hlosB_w⟩⟩
    · -- Leg B is `Claiming`!
      have hceqB_f : s.mB.counter_equivocated = false := hceqB_of_claiming hstB
      cases hleqB : s.mB.local_equivocated with
      | true =>
        obtain ⟨oB, hoB, hleq_p, _, _⟩ := hinv.invB.claim_prov (Or.inl hstB)
        exact ⟨s₁', AsyncSteps.refl _, rfl, rfl, hs1_pA, hs1_pB, hs1_psfA, hs1_msfA,
          hs1_psfB, hs1_msfB, rfl, rfl,
          Or.inr ⟨by dsimp [s₁']; rw [hs1_mB]; exact hstB, oB,
            by dsimp [s₁']; rw [hs1_mB]; exact hoB, (hleq_p hleqB).2.1 hceqB_f⟩⟩
      | false =>
        obtain ⟨cpB, hcpB_v, hcpB_st, hcpB_bo⟩ :=
          (asyncReachable_preD_uncapped hr).2 hpreB hstB hleqB hceqB_f
        have hle_w : s.mB.best_step_count.val ≤ cp_w.step_count.val := by
          rw [← hcpB_st]; exact hmax_step cpB hcpB_v
        rcases Nat.eq_or_lt_of_le hle_w with heq_st | hlt_st
        · have hsame : deriveCp cpB = deriveCp cp_w := by
            by_contra hne
            have hseq : cpB.step_count = cp_w.step_count := UScalar.eq_of_val_eq (by rw [hcpB_st]; exact heq_st)
            exact hno_eqA cpB.step_count (cfg.hSameStepEq cpB cp_w hcpB_v hvalid_w hseq hne).1
          exact ⟨s₁', AsyncSteps.refl _, rfl, rfl, hs1_pA, hs1_pB, hs1_psfA, hs1_msfA,
            hs1_psfB, hs1_msfB, rfl, rfl,
            Or.inr ⟨by dsimp [s₁']; rw [hs1_mB]; exact hstB, deriveCp cp_w,
              by dsimp [s₁']; rw [hs1_mB, ← hsame]; exact hcpB_bo, hlosB_w⟩⟩
        · have hbo_le8 : s₁'.mB.best_outcome_kind.val ≤ 8 := by
            by_contra hgt8
            have := (outcome_to_from_u8 s₁'.mB.best_outcome_kind).2 (by omega)
            dsimp [s₁'] at this; rw [hs1_mB, hcpB_bo] at this; cases ok_inj this
          obtain ⟨mB', hmB', hmB'_st, _, hmB'_bo⟩ := plan_supersede_xclaim_ok_fresh s₁'.mB cp_w nowB2
            (by dsimp [s₁']; rw [hs1_mB]; exact hstB) (by dsimp [s₁']; rw [hs1_mB]; exact hleqB)
            hbo_le8 (by dsimp [s₁']; rw [hs1_mB]; exact hlt_st) hstep_w
            (by dsimp [s₁']; rw [hs1_mB, hinv.invB.cwe_eq, hinv.invB.md_eq, hinv.invB.w_eq])
            (by dsimp [s₁']; rw [hs1_mB, hinv.invB.md_eq]; omega)
            (by dsimp [s₁']; rw [hs1_mB, hinv.invB.md_eq, hinv.invB.w_eq]; omega)
            (Or.inr (Or.inl ⟨by dsimp [s₁']; rw [hs1_mB, hinv.invB.is_p1_eq]; exact hlosB_w,
              by dsimp [s₁']; rw [hs1_mB, hinv.invB.md_eq, hinv.invB.w_eq]; exact hnowB2_le⟩))
          have hcode_w : outcome_from_u8 mB'.best_outcome_kind = ok (some (deriveCp cp_w)) := by
            rw [hmB'_bo]; exact (outcome_u8_bijection _ _).mpr (outcome_to_u8_spec _)
          exact ⟨_, AsyncSteps.step
            (AsyncStep.supersede_claimB s₁' cp_w nowB2 mB' (deriveCp cp_w) hvalid_w hnowB2_val hmB' hcode_w)
            (AsyncSteps.refl _), rfl, rfl, hs1_pA, hs1_pB, hs1_psfA, hs1_msfA, hs1_psfB, hs1_msfB,
            rfl, rfl, Or.inr ⟨hmB'_st, deriveCp cp_w, hcode_w, hlosB_w⟩⟩
    · -- Leg B already `Settled`: by `hno_conf_oc`, MUST already be `LoseAll`!
      obtain ⟨oB, _, _, ocB, _, _, hocB_eq, hocB_o, _, _, _, hlos_acc, _⟩ := hinv.invB.settled_prov hstB
      obtain ⟨hocB_v, _, _, _⟩ := hinv.invB.oc_valid ocB hocB_eq
      have hlosB : isLoseAllBool oB false = true :=
        (opposite_leg_win_lose_iff oB true).1.mp (by rw [← hocB_o]; exact hno_conf_oc _ _ hocB_v)
      obtain ⟨hp, ho, hre, _⟩ := hlos_acc hlosB
      exact ⟨s₁', AsyncSteps.refl _, rfl, rfl, hs1_pA, hs1_pB, hs1_psfA, hs1_msfA,
        hs1_psfB, hs1_msfB, rfl, rfl,
        Or.inl ⟨Or.inl (by dsimp [s₁']; rw [hs1_mB]; exact hstB),
          by dsimp [s₁']; rw [hs1_payB]; exact hp,
          by dsimp [s₁']; rw [hs1_owedB]; exact ho,
          by dsimp [s₁']; rw [hs1_reimbB]; exact hre⟩⟩
    · -- Leg B already `ClaimSettled`: before `D`, MUST be immediate local-only equivocation (`LoseAll`)!
      obtain ⟨oB, τ_t, t_t, _, _, hboB, hclk_t, hle_τ, htime_t, _, hlos_acc, _⟩ :=
        hinv.invB.claim_settled_prov hstB
      rcases htime_t with ⟨hleqB, hceqB⟩ | hgt8W
      · obtain ⟨oB', hboB', hleq_p, _, _⟩ := hinv.invB.claim_prov (Or.inr hstB)
        have hoB_eq : oB = oB' := by rw [hboB] at hboB'; exact Option.some.inj (ok_inj hboB')
        obtain ⟨hp, ho, hre, _⟩ := hlos_acc (by rw [hoB_eq]; exact (hleq_p hleqB).2.1 hceqB)
        exact ⟨s₁', AsyncSteps.refl _, rfl, rfl, hs1_pA, hs1_pB, hs1_psfA, hs1_msfA,
          hs1_psfB, hs1_msfB, rfl, rfl,
          Or.inl ⟨Or.inr (Or.inl (by dsimp [s₁']; rw [hs1_mB]; exact hstB)),
            by dsimp [s₁']; rw [hs1_payB]; exact hp,
            by dsimp [s₁']; rw [hs1_owedB]; exact ho,
            by dsimp [s₁']; rw [hs1_reimbB]; exact hre⟩⟩
      · simp only [Bool.false_eq_true, ↓reduceIte] at hclk_t
        have := cfg.cm.monoB τ_t s.τ hle_τ; omega
    · -- Leg B `RefundedTimeout` before `D`: impossible!
      obtain ⟨τ_r, t_r, _, _, hclk_r, hle_τ, hgt8W, _, _, _, _⟩ := hinv.invB.refund_prov hstB
      simp only [Bool.false_eq_true, ↓reduceIte] at hclk_r
      have := cfg.cm.monoB τ_r s.τ hle_τ; omega
  obtain ⟨s₂, hst2, hs2_τ, hs2_mA, hs2_pA, hs2_pB, hs2_psfA, hs2_msfA, hs2_psfB, hs2_msfB,
    hs2_payA, hs2_owedA, hs2_B⟩ := hstep2
  -- Step 3: Advance time to `τ₃ := D + 8*W + S + 1` and execute `settle_claim` on whichever leg(s) are `Claiming`!
  set τ₃ : ℤ := cfg.D + 8 * (cfg.W : ℤ) + (cfg.S : ℤ) + 1
  have hτ2_le_τ3 : τ₂ ≤ τ₃ := by omega
  have hclkA3_lo : -(2 ^ 63 : ℤ) ≤ cfg.cm.clockA τ₃ := by have := cfg.cm.skewA τ₃; omega
  have hclkA3_hi : cfg.cm.clockA τ₃ ≤ 2 ^ 63 - 1 := by have := cfg.cm.skewA τ₃; omega
  have hclkB3_lo : -(2 ^ 63 : ℤ) ≤ cfg.cm.clockB τ₃ := by have := cfg.cm.skewB τ₃; omega
  have hclkB3_hi : cfg.cm.clockB τ₃ ≤ 2 ^ 63 - 1 := by have := cfg.cm.skewB τ₃; omega
  let nowA3 : Std.I64 := mkI64 (cfg.cm.clockA τ₃) hclkA3_lo hclkA3_hi
  let nowB3 : Std.I64 := mkI64 (cfg.cm.clockB τ₃) hclkB3_lo hclkB3_hi
  have hnowA3_val : nowA3.val = cfg.cm.clockA τ₃ := mkI64_val _ _ _
  have hnowB3_val : nowB3.val = cfg.cm.clockB τ₃ := mkI64_val _ _ _
  have hnowA3_gt : cfg.D + 8 * (cfg.W : ℤ) < nowA3.val := by have := cfg.cm.skewA τ₃; omega
  have hnowB3_gt : cfg.D + 8 * (cfg.W : ℤ) < nowB3.val := by have := cfg.cm.skewB τ₃; omega
  let s₂' : AsyncTwoLegState := { s₂ with τ := τ₃ }
  have hst2' : AsyncSteps cfg s₂ s₂' :=
    AsyncSteps.step (AsyncStep.advance_time s₂ τ₃ (by rw [hs2_τ]; exact hτ2_le_τ3)) (AsyncSteps.refl _)
  have hr₂' : AsyncReachable cfg s₂' :=
    asyncSteps_preserves_reachable hr (asyncSteps_trans hst0 (asyncSteps_trans hst1
      (asyncSteps_trans hst1' (asyncSteps_trans hst2 hst2'))))
  have hinv₂' := asyncReachable_inv hr₂'
  -- Settle Leg A if still `Claiming`:
  have hstep3A : ∃ s₃, AsyncSteps cfg s₂' s₃ ∧ s₃.τ = τ₃ ∧
      s₃.mB = s₂.mB ∧ s₃.pB = s.pB ∧ s₃.psfB = s.psfB ∧ s₃.msfB = s.msfB ∧
      s₃.payB = s₂.payB ∧ s₃.owedB = s₂.owedB ∧ s₃.reimbB = s₂.reimbB ∧
      legIsTerminal s₃.mA ∧ s₃.payA + s₃.owedA = cfg.stakeA + cfg.signedA := by
    rcases hs1_A with ⟨hstA, hpayA⟩ | ⟨hstA, oA, hboA, hwA⟩
    · exact ⟨s₂', AsyncSteps.refl _, rfl, rfl, hs2_pB, hs2_psfB, hs2_msfB, rfl, rfl, rfl,
        Or.inl (by dsimp [s₂']; rw [hs2_mA]; exact hstA), by dsimp [s₂']; rw [hs2_payA, hs2_owedA]; exact hpayA⟩
    · obtain ⟨planA, hsetA⟩ := plan_settle_xclaim_ok s₂'.mA s₂'.pA nowA3 bpsA tfinA plA prA xlA xrA
        (by dsimp [s₂']; rw [hs2_mA]; exact hstA) ⟨oA, by dsimp [s₂']; rw [hs2_mA]; exact hboA⟩
        (Or.inr (by rw [hinv₂'.invA.cwe_eq]; exact hnowA3_gt))
        (by rw [hinv₂'.invA.stake_eq]; exact cfg.hstakeA_pos) hbpsA_lo hbpsA_hi
        (by rw [hinv₂'.invA.tr_eq]; dsimp [s₂']; rw [hs2_pA]; exact htrA_lock)
        (by rw [hinv₂'.invA.tr_eq, hinv₂'.invA.stake_eq]; dsimp [s₂']; rw [hs2_pA]; exact hfreeA_cap)
        (by rw [hinv₂'.invA.tr_eq]; exact hplA_rent) (by rw [hinv₂'.invA.stake_eq]; exact hxlA_rent)
      have hccA := hinv₂'.invA.claiming_clean (by dsimp [s₂']; rw [hs2_mA]; exact hstA)
      obtain ⟨psfA', msfA', noA, hsfA⟩ := plan_settle_shortfall_ok s₂'.psfA s₂'.msfA planA.outcome true
        (by dsimp [s₂']; rw [hs2_msfA]; exact hsfA_ow0)
        (by rw [hccA.2.2.1]; dsimp [s₂']; rw [hs2_psfA]; exact hsfA_cap)
      let s₃ : AsyncTwoLegState := { s₂' with
        mA := planA.xmatch, pA := planA.pool, psfA := psfA', msfA := msfA',
        termA := some (planA.outcome, s₂'.τ, nowA3.val), refundA := none, winA_at := none,
        payA := planA.split.to_player.val, owedA := noA.val, reimbA := planA.split.to_pool_reimburse.val }
      have hstA3 : AsyncStep cfg s₂' s₃ :=
        AsyncStep.settle_claimA s₂' nowA3 bpsA tfinA plA prA xlA xrA planA psfA' msfA' noA
          hnowA3_val hsetA hsfA
      have hinv₃ := asyncStep_inv hinv₂' hstA3
      have hspA := ok_val_of_res_spec (plan_settle_xclaim_spec _ _ nowA3 bpsA tfinA plA prA xlA xrA) hsetA
      have hst3A : s₃.mA.status = XMatchStatusCore.ClaimSettled := by
        dsimp [s₃]; rw [hspA.2.2.2.1]
      obtain ⟨oA', _, _, _, _, hboA', _, _, _, hw_acc, _, _⟩ := hinv₃.invA.claim_settled_prov hst3A
      have hoA'_eq : oA' = oA := by
        have h1 : s₃.mA.best_outcome_kind = s₁.mA.best_outcome_kind := by
          dsimp [s₃]; rw [hspA.2.2.2.1]; dsimp [s₂']; rw [hs2_mA]
        rw [h1, hboA] at hboA'; exact (Option.some.inj (ok_inj hboA')).symm
      exact ⟨s₃, AsyncSteps.step hstA3 (AsyncSteps.refl _), rfl, rfl, hs2_pB, hs2_psfB, hs2_msfB,
        rfl, rfl, rfl, Or.inr (Or.inl hst3A), (hw_acc (by rw [hoA'_eq]; exact hwA)).1⟩
  obtain ⟨s₃, hst3A, hs3_τ, hs3_mB, hs3_pB, hs3_psfB, hs3_msfB, hs3_payB, hs3_owedB, hs3_reimbB,
    hs3_termA, hs3_payA⟩ := hstep3A
  have hr₃ : AsyncReachable cfg s₃ := asyncSteps_preserves_reachable hr₂' hst3A
  have hinv₃ := asyncReachable_inv hr₃
  -- Settle Leg B if still `Claiming`:
  have hstep3B : ∃ s₄, AsyncSteps cfg s₃ s₄ ∧ s₄.τ = τ₃ ∧
      legIsTerminal s₄.mA ∧ legIsTerminal s₄.mB ∧
      s₄.payA + s₄.owedA = cfg.stakeA + cfg.signedA ∧
      s₄.payB = 0 ∧ s₄.owedB = 0 ∧ s₄.reimbB = cfg.stakeB := by
    rcases hs2_B with ⟨htB, hpB, hoB, hreB⟩ | ⟨hstB, oB, hboB, hlosB⟩
    · exact ⟨s₃, AsyncSteps.refl _, hs3_τ, hs3_termA, by rw [hs3_mB]; exact htB, hs3_payA,
        by rw [hs3_payB]; exact hpB, by rw [hs3_owedB]; exact hoB, by rw [hs3_reimbB]; exact hreB⟩
    · obtain ⟨planB, hsetB⟩ := plan_settle_xclaim_ok s₃.mB s₃.pB nowB3 bpsB tfinB plB prB xlB xrB
        (by rw [hs3_mB]; exact hstB) ⟨oB, by rw [hs3_mB]; exact hboB⟩
        (Or.inr (by rw [hinv₃.invB.cwe_eq]; exact hnowB3_gt))
        (by rw [hinv₃.invB.stake_eq]; exact cfg.hstakeB_pos) hbpsB_lo hbpsB_hi
        (by rw [hinv₃.invB.tr_eq, hs3_pB]; exact htrB_lock)
        (by rw [hinv₃.invB.tr_eq, hinv₃.invB.stake_eq, hs3_pB]; exact hfreeB_cap)
        (by rw [hinv₃.invB.tr_eq]; exact hplB_rent) (by rw [hinv₃.invB.stake_eq]; exact hxlB_rent)
      have hccB := hinv₃.invB.claiming_clean (by rw [hs3_mB]; exact hstB)
      obtain ⟨psfB', msfB', noB, hsfB⟩ := plan_settle_shortfall_ok s₃.psfB s₃.msfB planB.outcome false
        (by rw [hs3_msfB]; exact hsfB_ow0)
        (by rw [hccB.2.2.1, hs3_psfB]; exact hsfB_cap)
      let s₄ : AsyncTwoLegState := { s₃ with
        mB := planB.xmatch, pB := planB.pool, psfB := psfB', msfB := msfB',
        termB := some (planB.outcome, s₃.τ, nowB3.val), refundB := none, winB_at := none,
        payB := planB.split.to_player.val, owedB := noB.val, reimbB := planB.split.to_pool_reimburse.val }
      have hstB4 : AsyncStep cfg s₃ s₄ :=
        AsyncStep.settle_claimB s₃ nowB3 bpsB tfinB plB prB xlB xrB planB psfB' msfB' noB
          (by rw [hs3_τ]; exact hnowB3_val) hsetB hsfB
      have hinv₄ := asyncStep_inv hinv₃ hstB4
      have hspB := ok_val_of_res_spec (plan_settle_xclaim_spec _ _ nowB3 bpsB tfinB plB prB xlB xrB) hsetB
      have hst4B : s₄.mB.status = XMatchStatusCore.ClaimSettled := by dsimp [s₄]; rw [hspB.2.2.2.1]
      obtain ⟨oB', _, _, _, _, hboB', _, _, _, _, hlos_acc, _⟩ := hinv₄.invB.claim_settled_prov hst4B
      have hoB'_eq : oB' = oB := by
        have h1 : s₄.mB.best_outcome_kind = s₂.mB.best_outcome_kind := by
          dsimp [s₄]; rw [hspB.2.2.2.1, hs3_mB]
        rw [h1, hboB] at hboB'; exact (Option.some.inj (ok_inj hboB')).symm
      obtain ⟨hp, ho, hre, _⟩ := hlos_acc (by rw [hoB'_eq]; exact hlosB)
      exact ⟨s₄, AsyncSteps.step hstB4 (AsyncSteps.refl _), hs3_τ, hs3_termA, Or.inr (Or.inl hst4B),
        hs3_payA, hp, ho, hre⟩
  obtain ⟨s₄, hst4, hs4_τ, htA, htB, hpayA, hpB, hoB, hreB⟩ := hstep3B
  have hall : AsyncSteps cfg s s₄ :=
    asyncSteps_trans hst0 (asyncSteps_trans hst1 (asyncSteps_trans hst1'
      (asyncSteps_trans hst2 (asyncSteps_trans hst2' (asyncSteps_trans hst3A hst4)))))
  refine ⟨s₄, hall, asyncSteps_preserves_reachable hr hall, htA, htB, hpayA, hpB, hoB, hreB, ?_⟩
  rw [hs4_τ]; have := cfg.cm.skewA τ₃; omega

/-! ## 7. Conjecture 1 Part 3 — Parametric Sharp Necessity (Constructive Adversarial Counter-Traces) -/

/-- Exact refusal of `plan_open_xclaim` on a fresh 8W `Locked` match whenever:
    (a) `now > D + (k+2)*W` (past late-mirror deadline), OR
    (b) `now > D + (k+1)*W` and `isLoseAllBool = false` (non-`LoseAll` late open). -/
theorem plan_open_xclaim_deadline_passed_fresh (m : CoreXMatch) (pool : CoreXPool)
    (cp : CoreCheckpoint) (now : Std.I64)
    (hst : m.status = XMatchStatusCore.Locked)
    (hleq : m.local_equivocated = false)
    (hstep : cp.step_count.val ≤ 4)
    (hce : m.claim_window_end.val = m.match_deadline.val + 8 * (m.claim_window_secs.val : ℤ))
    (hlo : -(2 ^ 63 : ℤ) ≤ m.match_deadline.val)
    (hhi : m.match_deadline.val + 8 * (m.claim_window_secs.val : ℤ) ≤ 2 ^ 63 - 1)
    (hbad :
      m.match_deadline.val + ((cp.step_count.val : ℤ) + 2) * (m.claim_window_secs.val : ℤ) < now.val ∨
      (m.match_deadline.val + ((cp.step_count.val : ℤ) + 1) * (m.claim_window_secs.val : ℤ) < now.val ∧
       isLoseAllBool (deriveCp cp) (bitIsP1 m.flags) = false)) :
    plan_open_xclaim m pool cp now = ok (core.result.Result.Err XChainCoreError.DeadlinePassed) := by
  have hm_eq : ({ m with local_equivocated := false, status := XMatchStatusCore.Locked }) = m := by
    cases m; simp_all
  obtain ⟨ed, hed_eq, hed_val⟩ := effective_dispute_close_deadline_ok m
    (by nlinarith) (by nlinarith) (by omega) (by omega)
  obtain ⟨sd, hsd_eq, hsd_val⟩ := step_claim_deadline_ok m.match_deadline m.claim_window_secs
    cp.step_count hstep (by nlinarith) (by nlinarith)
  obtain ⟨ld, hld_eq, hld_val⟩ := effective_late_mirror_open_deadline_ok_fresh m cp.step_count
    hstep hce hlo hhi
  have hterm : (TERMINAL_STEP_COUNT : Std.U8).val = 4 := by unfold TERMINAL_STEP_COUNT; decide
  have hnotgt_step : ¬ (cp.step_count > TERMINAL_STEP_COUNT) := by
    simp only [gt_iff_lt, UScalar.lt_equiv]; omega
  unfold plan_open_xclaim validate_open_xclaim_window validate_open_claim_step
  rw [hst, hleq]
  simp only [bind_ok, uncurry, ↓reduceIte, Bool.false_eq_true, hnotgt_step, hm_eq, hed_eq,
    core.result.Result.Insts.CoreOpsTry.branch]
  by_cases hgt_ed : now > ed
  · simp [hgt_ed, from_residual_same_err]
  · have hgt_sd : now > sd := by
      simp only [gt_iff_lt, IScalar.lt_equiv]
      rcases hbad with h1 | ⟨h2, _⟩ <;> nlinarith
    simp only [hgt_ed, ↓reduceIte, hsd_eq, hgt_sd, hld_eq, bind_ok]
    by_cases hgt_ld : now > ld
    · simp [hgt_ld, from_residual_same_err]
    · have hnlos : isLoseAllBool (deriveCp cp) (bitIsP1 m.flags) = false := by
        rcases hbad with h1 | ⟨_, h2⟩
        · exfalso; apply hgt_ld; simp only [gt_iff_lt, IScalar.lt_equiv]; omega
        · exact h2
      simp only [hgt_ld, ↓reduceIte, derive_claim_outcome_eq, flag_is_p1_spec,
        is_xleg_lose_all_spec, bind_ok]
      change (if isLoseAllBool (deriveCp cp) (bitIsP1 m.flags) = true then _ else _) = _
      simp [hnlos]

/-- **🏆 CONJECTURE 1 PART 3A — PARAMETRIC SHARP NECESSITY (Half-Open Censorship `C + Δ_relay + 2*S > W`):**
    Parametric over **ALL** valid protocol parameters `(W, S, Δ_relay, C, D, stake, tranche)`:
    whenever **`C + Δ_relay + 2*S > W`** (the exact negation of half-open safety `≤ W`),
    under `cm := extremalClockModel S` (`|t_i(τ) - τ| ≤ S`), there exists an explicit concrete
    asynchronous Byzantine withholding + single-chain censorship trace of the **ACTUAL
    Aeneas-extracted `XchainCore.lean` functions** where:
    1. Leg A opens `demoCp4HeteroP1Wins` at `τ₁` (`clockA τ₁ = D + 5*W`) → `ok (Ok mA1)`;
    2. Watchtower relays `demoCp4HeteroP1Wins` to Leg B at `τ₂ = τ₁ + Δ_relay + C`
       (`clockB τ₂ = D + 5*W + C + Δ_relay + 2*S > D + 6*W`) → **`ok (Err DeadlinePassed)`**;
    3. Leg A executes `plan_settle_xclaim` at `D + 8*W + 1` → `ok (Ok planA)` (`stake + tranche`);
    4. Leg B executes `plan_refund_xmatch(..., Timeout)` at `D + 8*W + 2*S + 1` → `ok (Ok refB)` (`stake`);
    5. **Positive net operator float extraction = `+tranche > 0` (`payA + payB = 2*stake + tranche`)!** -/
theorem conjecture1_sharp_necessity_half_open
    (W S Δ_relay C : ℕ) (D : ℤ) (stake tranche poolFree : ℕ)
    (hW_gt_2S : 2 * S < W)
    (hW_u32 : W ≤ 2 ^ 32 - 1) (hS_u32 : S ≤ 2 ^ 32 - 1)
    (hD_lo : -(2 ^ 60 : ℤ) ≤ D)
    (hD_hi : D + 8 * (W : ℤ) + 2 * (S : ℤ) + (C : ℤ) + (Δ_relay : ℤ) + 10 ≤ 2 ^ 60)
    (htr_pos : 0 < tranche) (htr_le_stake : tranche ≤ stake)
    (hpool_cap : poolFree + tranche + stake ≤ 2 ^ 63)
    (hviol : W < C + Δ_relay + 2 * S) :
    let cm := extremalClockModel S
    let w32 := mkU32 W hW_u32
    let s32 := mkU32 S hS_u32
    let d64 := mkI64 D (by omega) (by omega)
    let cwe64 := mkI64 (D + 8 * (W : ℤ)) (by omega) (by omega)
    let st64 := mkU64 stake (by omega)
    let tr64 := mkU64 tranche (by omega)
    let pf64 := mkU64 poolFree (by omega)
    let mA : CoreXMatch :=
      { flags := PLAYER_IS_P1_MASK, stake_lamports := st64, tranche_lamports := tr64,
        fund_deadline := d64, match_deadline := d64, locked_at := d64,
        claim_window_end := cwe64, claim_window_secs := w32,
        best_step_count := 0#u8, best_outcome_kind := 0#u8,
        local_equivocated := false, counter_equivocated := false,
        status := XMatchStatusCore.Locked }
    let mB : CoreXMatch := { mA with flags := 0#u8 }
    let pool : CoreXPool :=
      { free_lamports := pf64, locked_lamports := tr64, max_tranche_lamports := tr64,
        max_claim_window_secs := w32, skew_margin_secs := s32 }
    let τ₁ : ℤ := D + 5 * (W : ℤ) + (S : ℤ)
    let τ₂ : ℤ := τ₁ + (Δ_relay : ℤ) + (C : ℤ)
    let tA1 := mkI64 (cm.clockA τ₁) (by simp [cm, extremalClockModel]; omega) (by simp [cm, extremalClockModel]; omega)
    let tB2 := mkI64 (cm.clockB τ₂) (by simp [cm, extremalClockModel]; omega) (by simp [cm, extremalClockModel]; omega)
    let tSetA := mkI64 (D + 8 * (W : ℤ) + 1) (by omega) (by omega)
    let tRefB := mkI64 (D + 8 * (W : ℤ) + 2 * (S : ℤ) + 1) (by omega) (by omega)
    let pl := mkU64 (poolFree + tranche) (by omega)
    let xl := mkU64 stake (by omega)
    ∃ mA1 planA refB,
      plan_open_xclaim mA pool demoCp4HeteroP1Wins tA1 = ok (core.result.Result.Ok mA1) ∧
      plan_open_xclaim mB pool demoCp4HeteroP1Wins tB2 =
        ok (core.result.Result.Err XChainCoreError.DeadlinePassed) ∧
      plan_settle_xclaim mA1 pool tSetA 5000#u16 false pl 0#u64 xl 0#u64 =
        ok (core.result.Result.Ok planA) ∧
      plan_refund_xmatch mB pool RefundKindCore.Timeout tRefB pl 0#u64 xl 0#u64 =
        ok (core.result.Result.Ok refB) ∧
      planA.split.to_player.val + refB.to_player.val = 2 * stake + tranche ∧
      2 * stake < planA.split.to_player.val + refB.to_player.val := by
  intro cm w32 s32 d64 cwe64 st64 tr64 pf64 mA mB pool τ₁ τ₂ tA1 tB2 tSetA tRefB pl xl
  have h0u : (0#u64 : Std.U64).val = 0 := by decide
  have h4u : (4#u8 : Std.U8).val = 4 := by decide
  have hw_v : w32.val = W := mkU32_val _ _
  have hs_v : s32.val = S := mkU32_val _ _
  have hd_v : d64.val = D := mkI64_val _ _ _
  have hcwe_v : cwe64.val = D + 8 * (W : ℤ) := mkI64_val _ _ _
  have hst_v : st64.val = stake := mkU64_val _ _
  have htr_v : tr64.val = tranche := mkU64_val _ _
  have hpf_v : pf64.val = poolFree := mkU64_val _ _
  have hpl_v : pl.val = poolFree + tranche := mkU64_val _ _
  have hxl_v : xl.val = stake := mkU64_val _ _
  have hta1_v : tA1.val = D + 5 * (W : ℤ) := by
    dsimp only [tA1, cm, τ₁]; rw [mkI64_val]; simp [extremalClockModel]
  have htb2_v : tB2.val = D + 5 * (W : ℤ) + (C : ℤ) + (Δ_relay : ℤ) + 2 * (S : ℤ) := by
    dsimp only [tB2, cm, τ₂, τ₁]; rw [mkI64_val]; simp [extremalClockModel]; omega
  have htset_v : tSetA.val = D + 8 * (W : ℤ) + 1 := mkI64_val _ _ _
  have htref_v : tRefB.val = D + 8 * (W : ℤ) + 2 * (S : ℤ) + 1 := mkI64_val _ _ _
  obtain ⟨mA1, hmA1, hmA1_st, _, _⟩ := plan_open_xclaim_ok_fresh mA pool demoCp4HeteroP1Wins tA1
    rfl rfl (by decide) (by dsimp only [mA]; rw [hcwe_v, hd_v, hw_v])
    (by dsimp only [mA]; rw [hd_v]; omega) (by dsimp only [mA]; rw [hd_v, hw_v]; omega)
    (Or.inl (by dsimp only [mA, demoCp4HeteroP1Wins]; rw [hta1_v, hd_v, hw_v, h4u]; omega))
  have hfailB : plan_open_xclaim mB pool demoCp4HeteroP1Wins tB2 =
      ok (core.result.Result.Err XChainCoreError.DeadlinePassed) :=
    plan_open_xclaim_deadline_passed_fresh mB pool demoCp4HeteroP1Wins tB2 rfl rfl (by decide)
      (by dsimp only [mB, mA]; rw [hcwe_v, hd_v, hw_v])
      (by dsimp only [mB, mA]; rw [hd_v]; omega)
      (by dsimp only [mB, mA]; rw [hd_v, hw_v]; omega)
      (Or.inl (by dsimp only [mB, mA, demoCp4HeteroP1Wins]; rw [htb2_v, hd_v, hw_v, h4u]; omega))
  have hmA1_sp := ok_val_of_res_spec (plan_open_xclaim_spec mA pool demoCp4HeteroP1Wins tA1) hmA1
  have hmA1_bo_ok : outcome_from_u8 mA1.best_outcome_kind = ok (some XOutcomeCore.HeteroP1Wins) := by
    have h1 := hmA1_sp.2.2.2.2.2.2.2.1
    have hd : deriveClaimPure demoCp4HeteroP1Wins.step_count demoCp4HeteroP1Wins.p1_guess
        demoCp4HeteroP1Wins.p2_guess demoCp4HeteroP1Wins.first_committer
        demoCp4HeteroP1Wins.matchup_type = XOutcomeCore.HeteroP1Wins := by
      unfold demoCp4HeteroP1Wins deriveClaimPure deriveTerminalPure; rfl
    simpa [hd] using h1
  have hmA1_p1 : bitIsP1 mA1.flags = true := by
    rw [hmA1_sp.2.2.2.2.2.2.2.2.1]; simp [mA, bitIsP1, PLAYER_IS_P1_MASK]
  have hmA1_cwe : mA1.claim_window_end.val = D + 8 * (W : ℤ) := by
    rw [hmA1_sp.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.1]; exact hcwe_v
  have hmA1_st_v : mA1.stake_lamports.val = stake := by
    rw [hmA1_sp.2.2.2.2.2.2.2.2.2.2.2.2.2.1]; exact hst_v
  have hmA1_tr_v : mA1.tranche_lamports.val = tranche := by
    rw [hmA1_sp.2.2.2.2.2.2.2.2.2.2.2.2.2.2.1]; exact htr_v
  obtain ⟨planA, hplanA⟩ := plan_settle_xclaim_ok mA1 pool tSetA 5000#u16 false pl 0#u64 xl 0#u64
    hmA1_st ⟨XOutcomeCore.HeteroP1Wins, hmA1_bo_ok⟩ (Or.inr (by rw [hmA1_cwe, htset_v]; omega))
    (by omega) (by decide) (by decide) (by dsimp only [pool]; rw [htr_v]; omega)
    (by dsimp only [pool]; rw [hpf_v]; omega) (by rw [h0u, hpl_v]; omega) (by rw [h0u, hxl_v]; omega)
  have hpayA_eq := ok_val_of_res_spec
    (plan_settle_xclaim_split_spec mA1 pool XOutcomeCore.HeteroP1Wins tSetA 5000#u16 false pl 0#u64 xl 0#u64 hmA1_bo_ok) hplanA
  rw [hmA1_p1] at hpayA_eq
  have hpayA := (ok_val_of_res_spec (compute_xleg_payoff_spec XOutcomeCore.HeteroP1Wins true
    mA1.stake_lamports mA1.tranche_lamports 5000#u16) hpayA_eq).2.2.2.2.2.1 (by decide)
  obtain ⟨refB, hrefB⟩ := plan_refund_xmatch_timeout_ok mB pool tRefB pl 0#u64 xl 0#u64 rfl
    (by dsimp only [mB, mA]; rw [hd_v]; omega) (by dsimp only [mB, mA, pool]; rw [hd_v, hw_v, hs_v]; omega)
    (by dsimp only [mB, mA]; rw [hcwe_v]; omega) (by dsimp only [mB, mA, pool]; rw [hcwe_v, hs_v]; omega)
    (by dsimp only [mB, mA, pool]; rw [htref_v, hd_v, hcwe_v, hw_v, hs_v]; omega)
    (le_refl _) (by dsimp only [mB, mA, pool]; rw [hpf_v, htr_v]; omega)
    (by rw [h0u]; exact Nat.zero_le _) (by dsimp only [mB, mA]; rw [h0u, hst_v]; omega)
  have hrefB_tp := (ok_val_of_res_spec (plan_refund_xmatch_spec mB pool RefundKindCore.Timeout tRefB pl 0#u64 xl 0#u64) hrefB).1
  refine ⟨mA1, planA, refB, hmA1, hfailB, hplanA, hrefB, ?_, ?_⟩
  · rw [hrefB_tp]; dsimp only [mB, mA]; rw [hst_v]; omega
  · rw [hrefB_tp]; dsimp only [mB, mA]; rw [hst_v]; omega

/-- **🏆 CONJECTURE 1 PART 3B — PARAMETRIC SHARP NECESSITY (Closed-Interval Censorship `C + Δ_relay + 2*S ≥ W`):**
    Under closed-interval censorship `[τ₀, τ₀ + C]` (first free tick `τ₂ = τ₁ + Δ_relay + C + 1`),
    even AT THE EXACT EQUALITY BOUNDARY `C + Δ_relay + 2*S = W`, split-brain extraction of
    `+tranche > 0` occurs! -/
theorem conjecture1_sharp_necessity_closed
    (W S Δ_relay C : ℕ) (D : ℤ) (stake tranche poolFree : ℕ)
    (hW_gt_2S : 2 * S < W)
    (hW_u32 : W ≤ 2 ^ 32 - 1) (hS_u32 : S ≤ 2 ^ 32 - 1)
    (hD_lo : -(2 ^ 60 : ℤ) ≤ D)
    (hD_hi : D + 8 * (W : ℤ) + 2 * (S : ℤ) + (C : ℤ) + (Δ_relay : ℤ) + 11 ≤ 2 ^ 60)
    (htr_pos : 0 < tranche) (htr_le_stake : tranche ≤ stake)
    (hpool_cap : poolFree + tranche + stake ≤ 2 ^ 63)
    (hviol : W ≤ C + Δ_relay + 2 * S) :
    let cm := extremalClockModel S
    let w32 := mkU32 W hW_u32
    let s32 := mkU32 S hS_u32
    let d64 := mkI64 D (by omega) (by omega)
    let cwe64 := mkI64 (D + 8 * (W : ℤ)) (by omega) (by omega)
    let st64 := mkU64 stake (by omega)
    let tr64 := mkU64 tranche (by omega)
    let pf64 := mkU64 poolFree (by omega)
    let mA : CoreXMatch :=
      { flags := PLAYER_IS_P1_MASK, stake_lamports := st64, tranche_lamports := tr64,
        fund_deadline := d64, match_deadline := d64, locked_at := d64,
        claim_window_end := cwe64, claim_window_secs := w32,
        best_step_count := 0#u8, best_outcome_kind := 0#u8,
        local_equivocated := false, counter_equivocated := false,
        status := XMatchStatusCore.Locked }
    let mB : CoreXMatch := { mA with flags := 0#u8 }
    let pool : CoreXPool :=
      { free_lamports := pf64, locked_lamports := tr64, max_tranche_lamports := tr64,
        max_claim_window_secs := w32, skew_margin_secs := s32 }
    let τ₁ : ℤ := D + 5 * (W : ℤ) + (S : ℤ)
    let τ₂ : ℤ := τ₁ + (Δ_relay : ℤ) + (C : ℤ) + 1
    let tA1 := mkI64 (cm.clockA τ₁) (by simp [cm, extremalClockModel]; omega) (by simp [cm, extremalClockModel]; omega)
    let tB2 := mkI64 (cm.clockB τ₂) (by simp [cm, extremalClockModel]; omega) (by simp [cm, extremalClockModel]; omega)
    let tSetA := mkI64 (D + 8 * (W : ℤ) + 1) (by omega) (by omega)
    let tRefB := mkI64 (D + 8 * (W : ℤ) + 2 * (S : ℤ) + 1) (by omega) (by omega)
    let pl := mkU64 (poolFree + tranche) (by omega)
    let xl := mkU64 stake (by omega)
    ∃ mA1 planA refB,
      plan_open_xclaim mA pool demoCp4HeteroP1Wins tA1 = ok (core.result.Result.Ok mA1) ∧
      plan_open_xclaim mB pool demoCp4HeteroP1Wins tB2 =
        ok (core.result.Result.Err XChainCoreError.DeadlinePassed) ∧
      plan_settle_xclaim mA1 pool tSetA 5000#u16 false pl 0#u64 xl 0#u64 =
        ok (core.result.Result.Ok planA) ∧
      plan_refund_xmatch mB pool RefundKindCore.Timeout tRefB pl 0#u64 xl 0#u64 =
        ok (core.result.Result.Ok refB) ∧
      planA.split.to_player.val + refB.to_player.val = 2 * stake + tranche ∧
      2 * stake < planA.split.to_player.val + refB.to_player.val := by
  have h := conjecture1_sharp_necessity_half_open W S Δ_relay (C + 1) D stake tranche poolFree
    hW_gt_2S hW_u32 hS_u32 hD_lo (by omega) htr_pos htr_le_stake hpool_cap (by omega)
  have heq : D + 5 * (W : ℤ) + (S : ℤ) + (Δ_relay : ℤ) + ((C + 1 : ℕ) : ℤ) =
      D + 5 * (W : ℤ) + (S : ℤ) + (Δ_relay : ℤ) + (C : ℤ) + 1 := by omega
  simpa only [heq] using h

/-- **🏆 CONJECTURE 1 PART 3C — HONEST-WINNER CENSORSHIP TIMEOUT LOSS:**
    When single-chain censorship blocks honest Player 1 on Leg A past `D + 5*W`,
    `plan_open_xclaim(..., demoCp4HeteroP1Wins)` returns `Err DeadlinePassed` and Leg A
    can only recover `stake` via `RefundedTimeout` (forfeiting `+tranche > 0`). -/
theorem conjecture1_honest_winner_censorship_necessity
    (W S : ℕ) (D : ℤ) (stake tranche poolFree : ℕ) (now_open : Std.I64)
    (hW_u32 : W ≤ 2 ^ 32 - 1) (hS_u32 : S ≤ 2 ^ 32 - 1)
    (hD_lo : -(2 ^ 60 : ℤ) ≤ D) (hD_hi : D + 8 * (W : ℤ) + 2 * (S : ℤ) + 10 ≤ 2 ^ 60)
    (htr_pos : 0 < tranche) (htr_le_stake : tranche ≤ stake)
    (hpool_cap : poolFree + tranche + stake ≤ 2 ^ 63)
    (hcensored : D + 5 * (W : ℤ) < now_open.val) :
    let w32 := mkU32 W hW_u32
    let s32 := mkU32 S hS_u32
    let d64 := mkI64 D (by omega) (by omega)
    let cwe64 := mkI64 (D + 8 * (W : ℤ)) (by omega) (by omega)
    let st64 := mkU64 stake (by omega)
    let tr64 := mkU64 tranche (by omega)
    let pf64 := mkU64 poolFree (by omega)
    let mA : CoreXMatch :=
      { flags := PLAYER_IS_P1_MASK, stake_lamports := st64, tranche_lamports := tr64,
        fund_deadline := d64, match_deadline := d64, locked_at := d64,
        claim_window_end := cwe64, claim_window_secs := w32,
        best_step_count := 0#u8, best_outcome_kind := 0#u8,
        local_equivocated := false, counter_equivocated := false,
        status := XMatchStatusCore.Locked }
    let pool : CoreXPool :=
      { free_lamports := pf64, locked_lamports := tr64, max_tranche_lamports := tr64,
        max_claim_window_secs := w32, skew_margin_secs := s32 }
    let tRef := mkI64 (D + 8 * (W : ℤ) + 2 * (S : ℤ) + 1) (by omega) (by omega)
    let pl := mkU64 (poolFree + tranche) (by omega)
    let xl := mkU64 stake (by omega)
    plan_open_xclaim mA pool demoCp4HeteroP1Wins now_open =
      ok (core.result.Result.Err XChainCoreError.DeadlinePassed) ∧
    ∃ refA, plan_refund_xmatch mA pool RefundKindCore.Timeout tRef pl 0#u64 xl 0#u64 =
      ok (core.result.Result.Ok refA) ∧
      refA.to_player.val = stake ∧ refA.to_player.val < stake + tranche := by
  intro w32 s32 d64 cwe64 st64 tr64 pf64 mA pool tRef pl xl
  have h0u : (0#u64 : Std.U64).val = 0 := by decide
  have h4u : (4#u8 : Std.U8).val = 4 := by decide
  have hw_v : w32.val = W := mkU32_val _ _
  have hs_v : s32.val = S := mkU32_val _ _
  have hd_v : d64.val = D := mkI64_val _ _ _
  have hcwe_v : cwe64.val = D + 8 * (W : ℤ) := mkI64_val _ _ _
  have hst_v : st64.val = stake := mkU64_val _ _
  have htr_v : tr64.val = tranche := mkU64_val _ _
  have hpf_v : pf64.val = poolFree := mkU64_val _ _
  have hxl_v : xl.val = stake := mkU64_val _ _
  have htref_v : tRef.val = D + 8 * (W : ℤ) + 2 * (S : ℤ) + 1 := mkI64_val _ _ _
  have hnl_cp : isLoseAllBool (deriveCp demoCp4HeteroP1Wins) (bitIsP1 mA.flags) = false := by
    have hd : deriveCp demoCp4HeteroP1Wins = XOutcomeCore.HeteroP1Wins := by
      unfold deriveCp demoCp4HeteroP1Wins deriveClaimPure deriveTerminalPure; rfl
    have hp : bitIsP1 mA.flags = true := by simp [mA, bitIsP1, PLAYER_IS_P1_MASK]
    rw [hd, hp]; decide
  refine ⟨plan_open_xclaim_deadline_passed_fresh mA pool demoCp4HeteroP1Wins now_open
    rfl rfl (by decide) (by dsimp only [mA]; rw [hcwe_v, hd_v, hw_v])
    (by dsimp only [mA]; rw [hd_v]; omega) (by dsimp only [mA]; rw [hd_v, hw_v]; omega)
    (Or.inr ⟨by dsimp only [mA, demoCp4HeteroP1Wins]; rw [hd_v, hw_v, h4u]; omega, hnl_cp⟩), ?_⟩
  obtain ⟨refA, hrefA⟩ := plan_refund_xmatch_timeout_ok mA pool tRef pl 0#u64 xl 0#u64 rfl
    (by dsimp only [mA]; rw [hd_v]; omega) (by dsimp only [mA, pool]; rw [hd_v, hw_v, hs_v]; omega)
    (by dsimp only [mA]; rw [hcwe_v]; omega) (by dsimp only [mA, pool]; rw [hcwe_v, hs_v]; omega)
    (by dsimp only [mA, pool]; rw [htref_v, hd_v, hcwe_v, hw_v, hs_v]; omega)
    (le_refl _) (by dsimp only [mA, pool]; rw [hpf_v, htr_v]; omega)
    (by rw [h0u]; exact Nat.zero_le _) (by dsimp only [mA]; rw [h0u, hst_v]; omega)
  have htp := (ok_val_of_res_spec (plan_refund_xmatch_spec mA pool RefundKindCore.Timeout tRef pl 0#u64 xl 0#u64) hrefA).1
  exact ⟨refA, hrefA, by rw [htp]; dsimp only [mA]; exact hst_v, by rw [htp]; dsimp only [mA]; rw [hst_v]; omega⟩

/-! ## 8. Conjecture 1 Part 4 — Multi-Match Concurrent Two-Pool `(P_A, P_B)` & `dailyTrancheCap` Non-Deadlock -/

/-- Constructive `plan_pool_withdraw` execution when `amount ≤ pool.free` and rent floor holds. -/
theorem plan_pool_withdraw_ok (pool : CoreXPool) (amount pl pr : Std.U64)
    (hle_free : amount.val ≤ pool.free_lamports.val)
    (hrent : pr.val + amount.val ≤ pl.val) :
    ∃ p', plan_pool_withdraw pool amount pl pr = ok (core.result.Result.Ok p') ∧
      p'.free_lamports.val = pool.free_lamports.val - amount.val := by
  obtain ⟨nf, hnf_eq, hnf_val⟩ := u64_checked_sub_some hle_free
  have hnotgt : ¬ (amount > pool.free_lamports) := by simp only [gt_iff_lt, UScalar.lt_equiv]; omega
  have hnotlt : ¬ (core.num.U64.saturating_sub pl amount < pr) := by
    simp only [UScalar.lt_equiv, u64_saturating_sub_val]; omega
  unfold plan_pool_withdraw
  simp only [hnotgt, ↓reduceIte, lift, bind_ok, hnotlt, hnf_eq, core.option.Option.ok_or,
    core.result.Result.Insts.CoreOpsTry.branch]
  exact ⟨_, rfl, hnf_val⟩

/-- Constructive `plan_pool_deposit` execution when `amount > 0` and `free + amount ≤ U64.MAX`. -/
theorem plan_pool_deposit_ok (pool : CoreXPool) (amount : Std.U64)
    (hpos : 0 < amount.val) (hcap : pool.free_lamports.val + amount.val ≤ 2 ^ 64 - 1) :
    ∃ p', plan_pool_deposit pool amount = ok (core.result.Result.Ok p') ∧
      p'.free_lamports.val = pool.free_lamports.val + amount.val := by
  obtain ⟨nf, hnf_eq, hnf_val⟩ := u64_checked_add_some hcap
  have hne0 : amount ≠ 0#u64 := by
    intro h0
    have h0v : amount.val = 0 := by rw [h0]; decide
    omega
  unfold plan_pool_deposit
  simp only [hne0, ↓reduceIte, lift, bind_ok, hnf_eq, core.option.Option.ok_or,
    core.result.Result.Insts.CoreOpsTry.branch]
  exact ⟨_, rfl, hnf_val⟩

/-- Coupled two-pool cross-chain settlement & rebalancing chain linking two full multi-match
    `ShortfallProtocolState` instances (`XchainShortfallSoundness.lean`) with ZERO external
    top-up (ONLY permissionless creditor claims + shortfall-cleared cross-chain rebalances!). -/
inductive TwoPoolChain :
    (ShortfallProtocolState × ShortfallProtocolState) →
    (ShortfallProtocolState × ShortfallProtocolState) → Prop where
  | refl (sA sB : ShortfallProtocolState) : TwoPoolChain (sA, sB) (sA, sB)
  | claimsA {n : ℕ} {sA sA' sB : ShortfallProtocolState}
      (hc : ClaimOnlyChain n sA sA') : TwoPoolChain (sA, sB) (sA', sB)
  | claimsB {n : ℕ} {sA sB sB' : ShortfallProtocolState}
      (hc : ClaimOnlyChain n sB sB') : TwoPoolChain (sA, sB) (sA, sB')
  | rebalance_AB {sA sB : ShortfallProtocolState} (amount plA prA : Std.U64)
      (pA' pB' : CoreXPool)
      (hclear : check_pool_withdraw_shortfall_clear sA.pool_shortfall = ok (core.result.Result.Ok ()))
      (hw : plan_pool_withdraw sA.pool amount plA prA = ok (core.result.Result.Ok pA'))
      (hd : plan_pool_deposit sB.pool amount = ok (core.result.Result.Ok pB')) :
      TwoPoolChain (sA, sB)
        ({ sA with pool := pA', total_withdrawn := sA.total_withdrawn + amount.val },
         { sB with pool := pB', total_deposited := sB.total_deposited + amount.val })
  | rebalance_BA {sA sB : ShortfallProtocolState} (amount plB prB : Std.U64)
      (pB' pA' : CoreXPool)
      (hclear : check_pool_withdraw_shortfall_clear sB.pool_shortfall = ok (core.result.Result.Ok ()))
      (hw : plan_pool_withdraw sB.pool amount plB prB = ok (core.result.Result.Ok pB'))
      (hd : plan_pool_deposit sA.pool amount = ok (core.result.Result.Ok pA')) :
      TwoPoolChain (sA, sB)
        ({ sA with pool := pA', total_deposited := sA.total_deposited + amount.val },
         { sB with pool := pB', total_withdrawn := sB.total_withdrawn + amount.val })
  | trans {x y z : ShortfallProtocolState × ShortfallProtocolState}
      (h1 : TwoPoolChain x y) (h2 : TwoPoolChain y z) : TwoPoolChain x z

/-- **🏆 CONJECTURE 1 PART 4A — MULTI-MATCH CONCURRENT TWO-POOL SHORTFALL NON-DEADLOCK THEOREM:**
    Across an **ARBITRARY number `N_A, N_B` of concurrent matches** sharing `(Pool A, Pool B)`
    with mirror-lock clamping and shortfall seniority: whenever active matches have finalized
    (`total_pending_A = 0 ∧ total_pending_B = 0`) and global free liquidity covers global
    shortfall debt (`owed_A + owed_B ≤ free_A + free_B`, guaranteed by Conjecture 1 Safety!):
    **ZERO cross-chain shortfall deadlock is possible!**
    By the Pigeonhole Principle, at least one chain satisfies `owed_i ≤ free_i`, enabling full
    creditor redemption on that chain → automatic `check_pool_withdraw_shortfall_clear = Ok ()` →
    cross-chain rebalance to the opposite pool → 100% creditor redemption on **BOTH** chains
    with **ZERO external capital injection**! -/
theorem two_pool_shortfall_rebalance_non_deadlock
    (sA sB : ShortfallProtocolState)
    (hrA : ShortfallProtocolReachable sA) (hrB : ShortfallProtocolReachable sB)
    (hpendA0 : sA.pool_shortfall.total_pending_shortfall_lamports = 0#u64)
    (hpendB0 : sB.pool_shortfall.total_pending_shortfall_lamports = 0#u64)
    (hglobal_solv : sA.pool_shortfall.total_shortfall_lamports.val +
        sB.pool_shortfall.total_shortfall_lamports.val ≤
      sA.pool.free_lamports.val + sB.pool.free_lamports.val)
    (hsum_cap : sA.pool.free_lamports.val + sB.pool.free_lamports.val ≤ 2 ^ 64 - 1) :
    ∃ sA' sB',
      TwoPoolChain (sA, sB) (sA', sB') ∧
      ShortfallProtocolReachable sA' ∧ ShortfallProtocolReachable sB' ∧
      sA'.pool_shortfall.total_shortfall_lamports = 0#u64 ∧
      sB'.pool_shortfall.total_shortfall_lamports = 0#u64 ∧
      (∀ id m msf, (id, m, msf) ∈ sA'.xmatches → msf.owed_shortfall_lamports = 0#u64) ∧
      (∀ id m msf, (id, m, msf) ∈ sB'.xmatches → msf.owed_shortfall_lamports = 0#u64) ∧
      check_pool_withdraw_shortfall_clear sA'.pool_shortfall = ok (core.result.Result.Ok ()) ∧
      check_pool_withdraw_shortfall_clear sB'.pool_shortfall = ok (core.result.Result.Ok ()) := by
  have h0v : (0#u64 : Std.U64).val = 0 := by decide
  -- Pigeonhole Principle: either Pool A covers `owed_A` OR Pool B covers `owed_B`!
  rcases le_or_gt sA.pool_shortfall.total_shortfall_lamports.val sA.pool.free_lamports.val with hA_ok | hA_short
  · -- Side A is self-solvent: redeem 100% of A creditors → unblock A withdraw → rebalance A → B → redeem 100% of B!
    obtain ⟨sA1, hchA, hrA1, htsA0, hallA0, _, hfreeA1, hpendA1, hunbA⟩ :=
      shortfall_creditor_full_redemption_liveness sA 0#u64 (fun _ => (0#u64, 0#u64))
        hrA hA_ok (by have := u64_val_lt sA.pool.free_lamports; omega)
        (fun _ _ _ _ _ => by simp [h0v])
    have hclrA1 := hunbA hpendA0
    by_cases hB_ok : sB.pool_shortfall.total_shortfall_lamports.val ≤ sB.pool.free_lamports.val
    · obtain ⟨sB1, hchB, hrB1, htsB0, hallB0, _, _, _, hunbB⟩ :=
        shortfall_creditor_full_redemption_liveness sB 0#u64 (fun _ => (0#u64, 0#u64))
          hrB hB_ok (by have := u64_val_lt sB.pool.free_lamports; omega)
          (fun _ _ _ _ _ => by simp [h0v])
      exact ⟨sA1, sB1, TwoPoolChain.trans (TwoPoolChain.claimsA hchA) (TwoPoolChain.claimsB hchB),
        hrA1, hrB1, htsA0, htsB0, hallA0, hallB0, hclrA1, hunbB hpendB0⟩
    · -- Pool B has deficit `defB = owed_B - free_B ≤ free_A1`: rebalance `defB` from Pool A to Pool B!
      obtain ⟨defB, _, hdefB_val⟩ := u64_checked_sub_some
        (a := sB.pool_shortfall.total_shortfall_lamports) (b := sB.pool.free_lamports) (by omega)
      have hdefB_leA : defB.val ≤ sA1.pool.free_lamports.val := by omega
      obtain ⟨pA2, hwA, _⟩ := plan_pool_withdraw_ok sA1.pool defB sA1.pool.free_lamports 0#u64
        hdefB_leA (by rw [h0v]; omega)
      obtain ⟨pB2, hdB, hfreeB2⟩ := plan_pool_deposit_ok sB.pool defB (by omega) (by omega)
      let sA2 : ShortfallProtocolState :=
        { sA1 with pool := pA2, total_withdrawn := sA1.total_withdrawn + defB.val }
      let sB2 : ShortfallProtocolState :=
        { sB with pool := pB2, total_deposited := sB.total_deposited + defB.val }
      have hrA2 : ShortfallProtocolReachable sA2 :=
        ShortfallProtocolReachable.step hrA1
          (ShortfallProtocolStep.withdraw sA1 defB sA1.pool.free_lamports 0#u64 pA2 hclrA1 hwA)
      have hrB2 : ShortfallProtocolReachable sB2 :=
        ShortfallProtocolReachable.step hrB (ShortfallProtocolStep.deposit sB defB pB2 hdB)
      obtain ⟨sB3, hchB, hrB3, htsB0, hallB0, _, _, _, hunbB⟩ :=
        shortfall_creditor_full_redemption_liveness sB2 0#u64 (fun _ => (0#u64, 0#u64))
          hrB2 (by dsimp [sB2]; omega)
          (by dsimp [sB2]; have := u64_val_lt pB2.free_lamports; omega)
          (fun _ _ _ _ _ => by simp [h0v])
      exact ⟨sA2, sB3,
        TwoPoolChain.trans (TwoPoolChain.claimsA hchA)
          (TwoPoolChain.trans (TwoPoolChain.rebalance_AB defB sA1.pool.free_lamports 0#u64 pA2 pB2 hclrA1 hwA hdB)
            (TwoPoolChain.claimsB hchB)),
        hrA2, hrB3, htsA0, htsB0, hallA0, hallB0, hclrA1, hunbB hpendB0⟩
  · -- Symmetric: Pool B MUST be self-solvent (`owed_B ≤ free_B`)!
    have hB_ok : sB.pool_shortfall.total_shortfall_lamports.val ≤ sB.pool.free_lamports.val := by omega
    obtain ⟨sB1, hchB, hrB1, htsB0, hallB0, _, hfreeB1, hpendB1, hunbB⟩ :=
      shortfall_creditor_full_redemption_liveness sB 0#u64 (fun _ => (0#u64, 0#u64))
        hrB hB_ok (by have := u64_val_lt sB.pool.free_lamports; omega)
        (fun _ _ _ _ _ => by simp [h0v])
    have hclrB1 := hunbB hpendB0
    obtain ⟨defA, _, hdefA_val⟩ := u64_checked_sub_some
      (a := sA.pool_shortfall.total_shortfall_lamports) (b := sA.pool.free_lamports) (by omega)
    have hdefA_leB : defA.val ≤ sB1.pool.free_lamports.val := by omega
    obtain ⟨pB2, hwB, _⟩ := plan_pool_withdraw_ok sB1.pool defA sB1.pool.free_lamports 0#u64
      hdefA_leB (by rw [h0v]; omega)
    obtain ⟨pA2, hdA, hfreeA2⟩ := plan_pool_deposit_ok sA.pool defA (by omega) (by omega)
    let sA2 : ShortfallProtocolState :=
      { sA with pool := pA2, total_deposited := sA.total_deposited + defA.val }
    let sB2 : ShortfallProtocolState :=
      { sB1 with pool := pB2, total_withdrawn := sB1.total_withdrawn + defA.val }
    have hrA2 : ShortfallProtocolReachable sA2 :=
      ShortfallProtocolReachable.step hrA (ShortfallProtocolStep.deposit sA defA pA2 hdA)
    have hrB2 : ShortfallProtocolReachable sB2 :=
      ShortfallProtocolReachable.step hrB1
        (ShortfallProtocolStep.withdraw sB1 defA sB1.pool.free_lamports 0#u64 pB2 hclrB1 hwB)
    obtain ⟨sA3, hchA, hrA3, htsA0, hallA0, _, _, _, hunbA⟩ :=
      shortfall_creditor_full_redemption_liveness sA2 0#u64 (fun _ => (0#u64, 0#u64))
        hrA2 (by dsimp [sA2]; omega)
        (by dsimp [sA2]; have := u64_val_lt pA2.free_lamports; omega)
        (fun _ _ _ _ _ => by simp [h0v])
    exact ⟨sA3, sB2,
      TwoPoolChain.trans (TwoPoolChain.claimsB hchB)
        (TwoPoolChain.trans (TwoPoolChain.rebalance_BA defA sB1.pool.free_lamports 0#u64 pB2 pA2 hclrB1 hwB hdA)
          (TwoPoolChain.claimsA hchA)),
      hrA3, hrB2, htsA0, htsB0, hallA0, hallB0, hunbA hpendA0, hclrB1⟩

/-- **🏆 CONJECTURE 1 PART 4B — ROLLING 24H `dailyTrancheCap` OPERATOR MIRROR-LOCK NON-DEADLOCK:**
    Inside the exclusive mirror-lock window (`(F - W, F]` after the Bug #2B patch),
    `plan_daily_tranche_rollover_operator` ALWAYS succeeds for ANY `tranche_lamports` and ANY
    arbitrarily saturated `DailyTrancheWindow` (never returning `DailyTrancheCapExceeded`),
    combining with `bug2b_fix_operator_daily_cap_bypass_full_W_window` to guarantee zero daily-cap
    deadlock across the full `W`-wide mirror window! -/
theorem daily_tranche_cap_operator_mirror_non_deadlock
    (window : DailyTrancheWindow) (tranche_lamports : Std.U64) (now : Std.I64)
    (hws_pos : 0 < window.window_secs.val)
    (hlo : -(2 ^ 63 : ℤ) ≤ window.window_start.val + window.window_secs.val)
    (hhi : window.window_start.val + window.window_secs.val ≤ 2 ^ 63 - 1) :
    ∃ w', plan_daily_tranche_rollover_operator window tranche_lamports now =
      ok (core.result.Result.Ok w') ∧
      w'.daily_tranche_cap = window.daily_tranche_cap ∧
      w'.window_secs = window.window_secs := by
  have hnotle : ¬ (window.window_secs <= 0#i64) := by
    simp only [IScalar.le_equiv]
    have h0v : (0#i64 : Std.I64).val = 0 := by decide
    omega
  obtain ⟨wend, hwend_eq, _⟩ := i64_checked_add_some hlo hhi
  unfold plan_daily_tranche_rollover_operator
  simp only [hnotle, ↓reduceIte, lift, bind_ok, hwend_eq, core.option.Option.ok_or,
    core.result.Result.Insts.CoreOpsTry.branch]
  by_cases hge : now >= wend
  · simp only [hge, ↓reduceIte, bind_ok]; exact ⟨_, rfl, rfl, rfl⟩
  · simp only [hge, ↓reduceIte, bind_ok]; exact ⟨_, rfl, rfl, rfl⟩

end XchainAsyncSoundness
