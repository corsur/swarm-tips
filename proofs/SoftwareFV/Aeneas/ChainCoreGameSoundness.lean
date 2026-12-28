/-
Copyright (c) 2026 Swarm Tips Research. All rights reserved.

End-to-end formal verification of the Aeneas-extracted `chain-core::game`
module (`ChainCoreGame.lean`, extracted from `crates/chain-core/src/game.rs`).

## Verified Properties
- `game.assert_conservation`: exact biconditional specification — succeeds iff
  `2 * stake ≤ U64.max` and `payout.p1 + payout.p2 + payout.gain = 2 * stake`.
- `game.amounts_for_kind`: complete biconditional characterization across all
  `kind : Std.U8` and `stake : Std.U64`, universal conservation theorem
  (for ALL valid stakes and ALL 9 canonical outcome kinds `0..=8`,
  `amounts_for_kind` ALWAYS succeeds, passes `assert_conservation`, and satisfies
  exact mathematical conservation `p1 + p2 + gain = 2 * stake`, including odd
  stakes), and exact P1/P2 symmetry.
- `game.derive_kind`: complete specification, valid-range guarantee (`0..=5`),
  rejection of invalid matchups and uninitialized `first_committer` (`0`/`255`),
  and exact P1/P2 symmetry.
- `game.outcome_to_wins`: complete mapping on all 9 outcome kinds, rejection of
  `kind > 8`, P1/P2 symmetry, and exact economic-leaderboard alignment with
  `amounts_for_kind` (including the `HOMOG_BOTH_CORRECT` win-vs-profit asymmetry).
- `game.compute_score`: exact biconditional spec (`⌊wins² / games⌋`), exact
  overflow threshold (`wins ≤ 2³² - 1`), Euclidean remainder bounds, upper bound
  `score ≤ wins` when `wins ≤ games`, monotonicity in `wins`, antitonicity in
  `games`, and linear volume-scaling property.
- End-to-end pipeline theorem: `derive_kind → amounts_for_kind → assert_conservation`
  and `outcome_to_wins` ALWAYS compose cleanly for every valid game input.

Zero `sorry`, zero `admit`, zero custom axioms, zero `native_decide`.
-/
import Aeneas
import ChainCoreGame
import Mathlib.Tactic.Linarith

open Aeneas Aeneas.Std Result ControlFlow Error
open chain_core

namespace ChainCoreGameSoundness

/-! ## 1. Helper Lemmas -/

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

private theorem u64_checked_sub_some {a b : Std.U64} (h : b.val ≤ a.val) :
    ∃ z, U64.checked_sub a b = some z ∧ z.val = a.val - b.val := by
  have hs := U64.checked_sub_bv_spec a b
  cases hc : U64.checked_sub a b with
  | none => rw [hc] at hs; omega
  | some z => rw [hc] at hs; exact ⟨z, rfl, hs.2.1⟩

private theorem u64_checked_mul_some {a b : Std.U64} (h : a.val * b.val ≤ 2 ^ 64 - 1) :
    ∃ z, U64.checked_mul a b = some z ∧ z.val = a.val * b.val := by
  have hs := U64.checked_mul_bv_spec a b
  have hm := u64_max_val
  cases hc : U64.checked_mul a b with
  | none => rw [hc] at hs; omega
  | some z => rw [hc] at hs; exact ⟨z, rfl, hs.2.1⟩

private theorem u64_checked_mul_none {a b : Std.U64} (h : 2 ^ 64 - 1 < a.val * b.val) :
    U64.checked_mul a b = none := by
  have hs := U64.checked_mul_bv_spec a b
  have hm := u64_max_val
  cases hc : U64.checked_mul a b with
  | none => rfl
  | some z => rw [hc] at hs; omega

private theorem u64_checked_div_some {a b : Std.U64} (h : b.val ≠ 0) :
    ∃ z, U64.checked_div a b = some z ∧ z.val = a.val / b.val := by
  have hs := U64.checked_div_bv_spec a b
  cases hc : U64.checked_div a b with
  | none => rw [hc] at hs; exact absurd hs h
  | some z => rw [hc] at hs; exact ⟨z, rfl, hs.2.1⟩

/-- Swap P1 and P2 perspectives for a canonical outcome kind `0..=8`. -/
def swapKind (k : Std.U8) : Std.U8 :=
  match k with
  | 0#uscalar => 0#uscalar
  | 1#uscalar => 2#uscalar
  | 2#uscalar => 1#uscalar
  | 3#uscalar => 3#uscalar
  | 4#uscalar => 5#uscalar
  | 5#uscalar => 4#uscalar
  | 6#uscalar => 7#uscalar
  | 7#uscalar => 6#uscalar
  | 8#uscalar => 8#uscalar
  | _ => k

/-- Swap `first_committer` between P1 (`1`) and P2 (`2`), fixing other values. -/
def swapCommitter (fc : Std.U8) : Std.U8 :=
  if fc = 1#u8 then 2#u8 else if fc = 2#u8 then 1#u8 else fc

/-- Explicit case decomposition for any `Std.U8` with `k.val ≤ 8`. -/
private theorem u8_cases_le_8 (k : Std.U8) (hk : k.val ≤ 8) :
    k = 0#uscalar ∨ k = 1#uscalar ∨ k = 2#uscalar ∨ k = 3#uscalar ∨ k = 4#uscalar ∨
    k = 5#uscalar ∨ k = 6#uscalar ∨ k = 7#uscalar ∨ k = 8#uscalar := by
  have h0 : (0#uscalar : Std.U8).val = 0 := by decide
  have h1 : (1#uscalar : Std.U8).val = 1 := by decide
  have h2 : (2#uscalar : Std.U8).val = 2 := by decide
  have h3 : (3#uscalar : Std.U8).val = 3 := by decide
  have h4 : (4#uscalar : Std.U8).val = 4 := by decide
  have h5 : (5#uscalar : Std.U8).val = 5 := by decide
  have h6 : (6#uscalar : Std.U8).val = 6 := by decide
  have h7 : (7#uscalar : Std.U8).val = 7 := by decide
  have h8 : (8#uscalar : Std.U8).val = 8 := by decide
  match hv : k.val with
  | 0 => left; exact UScalar.eq_of_val_eq (by omega)
  | 1 => right; left; exact UScalar.eq_of_val_eq (by omega)
  | 2 => right; right; left; exact UScalar.eq_of_val_eq (by omega)
  | 3 => right; right; right; left; exact UScalar.eq_of_val_eq (by omega)
  | 4 => right; right; right; right; left; exact UScalar.eq_of_val_eq (by omega)
  | 5 => right; right; right; right; right; left; exact UScalar.eq_of_val_eq (by omega)
  | 6 => right; right; right; right; right; right; left; exact UScalar.eq_of_val_eq (by omega)
  | 7 => right; right; right; right; right; right; right; left; exact UScalar.eq_of_val_eq (by omega)
  | 8 => right; right; right; right; right; right; right; right; exact UScalar.eq_of_val_eq (by omega)
  | n + 9 => omega

/-- `swapKind` is an involution on all `Std.U8` values. -/
theorem swapKind_involutive (k : Std.U8) : swapKind (swapKind k) = k := by
  by_cases hk : k.val ≤ 8
  · rcases u8_cases_le_8 k hk with
      rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl <;> rfl
  · have hgt : 8 < k.val := by omega
    have hfix : swapKind k = k := by
      unfold swapKind
      split
      all_goals first | rfl | (exfalso; exact absurd hgt (by decide))
    rw [hfix, hfix]

/-! ## 2. `game.assert_conservation` Verification -/

/-- Complete biconditional specification of `game.assert_conservation`:
    never panics, returns `Ok ()` iff `2 * stake ≤ U64.max` and
    `payout.p1 + payout.p2 + payout.gain = 2 * stake`, and returns `Err Overflow` otherwise. -/
theorem assert_conservation_spec (payout : game.Payout) (stake : Std.U64) :
    game.assert_conservation payout stake ⦃ r =>
      match r with
      | .Ok () =>
          stake.val * 2 ≤ 2 ^ 64 - 1 ∧
          payout.p1.val + payout.p2.val + payout.gain.val = stake.val * 2
      | .Err e =>
          e = game.GameError.Overflow ∧
          (2 ^ 64 - 1 < stake.val * 2 ∨
           payout.p1.val + payout.p2.val + payout.gain.val ≠ stake.val * 2) ⦄ := by
  unfold game.assert_conservation
  have h2 : (2#u64 : Std.U64).val = 2 := by decide
  simp only [lift, bind_ok]
  by_cases hovf2 : 2 ^ 64 - 1 < stake.val * 2
  · rw [u64_checked_mul_none (by rw [h2]; exact hovf2)]
    simp only [core.option.Option.ok_or_none, bind_ok,
      core.result.Result.Insts.CoreOpsTry.branch, from_residual_same, WP.spec_ok]
    exact ⟨trivial, Or.inl hovf2⟩
  · have h2le : stake.val * 2 ≤ 2 ^ 64 - 1 := by omega
    rcases u64_checked_mul_some (a := stake) (b := 2#u64) (by rw [h2]; exact h2le) with
      ⟨two, htwo_eq, htwo_val⟩
    rw [h2] at htwo_val
    rw [htwo_eq]
    simp only [core.option.Option.ok_or_some, bind_ok,
      core.result.Result.Insts.CoreOpsTry.branch]
    by_cases hovf12 : 2 ^ 64 - 1 < payout.p1.val + payout.p2.val
    · rw [u64_checked_add_none hovf12]
      simp only [core.option.Option.ok_or_none, bind_ok, from_residual_same, WP.spec_ok]
      exact ⟨trivial, Or.inr (by omega)⟩
    · rcases u64_checked_add_some (a := payout.p1) (b := payout.p2) (by omega) with
        ⟨s12, hs12_eq, hs12_val⟩
      rw [hs12_eq]
      simp only [core.option.Option.ok_or_some, bind_ok]
      by_cases hovf123 : 2 ^ 64 - 1 < s12.val + payout.gain.val
      · rw [u64_checked_add_none hovf123]
        simp only [core.option.Option.ok_or_none, bind_ok, from_residual_same, WP.spec_ok]
        exact ⟨trivial, Or.inr (by omega)⟩
      · rcases u64_checked_add_some (a := s12) (b := payout.gain) (by omega) with
          ⟨tot, htot_eq, htot_val⟩
        rw [htot_eq]
        simp only [core.option.Option.ok_or_some, bind_ok]
        by_cases heq : tot = two
        · simp only [heq, ↓reduceIte, WP.spec_ok]
          have hv : tot.val = two.val := congrArg UScalar.val heq
          exact ⟨h2le, by omega⟩
        · simp only [heq, ↓reduceIte, WP.spec_ok]
          have hne : tot.val ≠ two.val := fun h => heq (UScalar.eq_of_val_eq h)
          exact ⟨trivial, Or.inr (by omega)⟩

/-- Direct success equivalence for `game.assert_conservation`. -/
theorem assert_conservation_ok_iff (payout : game.Payout) (stake : Std.U64) :
    game.assert_conservation payout stake = ok (core.result.Result.Ok ()) ↔
      stake.val * 2 ≤ 2 ^ 64 - 1 ∧
      payout.p1.val + payout.p2.val + payout.gain.val = stake.val * 2 := by
  rcases spec_iff_exists_ok.mp (assert_conservation_spec payout stake) with ⟨r, hr, hspec⟩
  rw [hr]
  constructor
  · intro h
    have heq := ok_inj h
    subst heq; exact hspec
  · rintro ⟨h2, hsum⟩
    cases r with
    | Ok u => cases u; rfl
    | Err e => rcases hspec with ⟨_, hbad | hbad⟩ <;> omega

/-! ## 3. `game.amounts_for_kind` Verification & Universal Conservation -/

/-- Exact canonical payoff predicate for each outcome kind `0..=8`. -/
def exactPayoffSpec (kind : Std.U8) (stake : Std.U64) (p : game.Payout) : Prop :=
  (kind.val = 0 → p.p1.val = stake.val ∧ p.p2.val = stake.val ∧ p.gain.val = 0) ∧
  (kind.val = 1 → p.p1.val = stake.val / 2 ∧ p.p2.val = 0 ∧ p.gain.val = 2 * stake.val - stake.val / 2) ∧
  (kind.val = 2 → p.p1.val = 0 ∧ p.p2.val = stake.val / 2 ∧ p.gain.val = 2 * stake.val - stake.val / 2) ∧
  ((kind.val = 3 ∨ kind.val = 8) → p.p1.val = 0 ∧ p.p2.val = 0 ∧ p.gain.val = 2 * stake.val) ∧
  ((kind.val = 4 ∨ kind.val = 6) → p.p1.val = 2 * stake.val ∧ p.p2.val = 0 ∧ p.gain.val = 0) ∧
  ((kind.val = 5 ∨ kind.val = 7) → p.p1.val = 0 ∧ p.p2.val = 2 * stake.val ∧ p.gain.val = 0)

private theorem amounts_branch_ok (p : game.Payout) (stake : Std.U64)
    (P : core.result.Result game.Payout game.GameError → Prop)
    (hc : game.assert_conservation p stake = ok (core.result.Result.Ok ()))
    (hP : P (core.result.Result.Ok p)) :
    (do
      let r3 ← game.assert_conservation p stake
      let cf3 ← core.result.Result.Insts.CoreOpsTry.branch r3
      match cf3 with
      | core.ops.control_flow.ControlFlow.Continue _ => ok (core.result.Result.Ok p)
      | core.ops.control_flow.ControlFlow.Break residual =>
        core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
          game.Payout (core.convert.FromSame game.GameError) residual) ⦃ P ⦄ := by
  rw [hc]
  simp only [bind_ok, core.result.Result.Insts.CoreOpsTry.branch, WP.spec_ok]
  exact hP

/-- Complete biconditional specification of `game.amounts_for_kind` for ALL `kind` and `stake`. -/
theorem amounts_for_kind_spec (kind : Std.U8) (stake : Std.U64) :
    game.amounts_for_kind kind stake ⦃ r =>
      match r with
      | .Ok p =>
          0 < stake.val ∧ stake.val * 2 ≤ 2 ^ 64 - 1 ∧ kind.val ≤ 8 ∧
          p.p1.val + p.p2.val + p.gain.val = 2 * stake.val ∧
          game.assert_conservation p stake = ok (core.result.Result.Ok ()) ∧
          exactPayoffSpec kind stake p
      | .Err .ZeroStake => stake.val = 0
      | .Err .Overflow => 0 < stake.val ∧ 2 ^ 64 - 1 < stake.val * 2
      | .Err .UnknownOutcome => 0 < stake.val ∧ stake.val * 2 ≤ 2 ^ 64 - 1 ∧ 8 < kind.val
      | .Err .ZeroGames => False ⦄ := by
  unfold game.amounts_for_kind
  have hz : (0#u64 : Std.U64).val = 0 := by decide
  have h2 : (2#u64 : Std.U64).val = 2 := by decide
  by_cases hs0 : stake = 0#u64
  · simp only [hs0, ↓reduceIte, WP.spec_ok]; exact hz
  · simp only [hs0, ↓reduceIte, lift, bind_ok]
    have hs_pos : 0 < stake.val := by
      have : stake.val ≠ 0 := fun h => hs0 (UScalar.eq_of_val_eq (h.trans hz.symm))
      omega
    by_cases hovf : 2 ^ 64 - 1 < stake.val * 2
    · rw [u64_checked_mul_none (by rw [h2]; exact hovf)]
      simp only [core.option.Option.ok_or_none, bind_ok,
        core.result.Result.Insts.CoreOpsTry.branch, from_residual_same, WP.spec_ok]
      exact ⟨hs_pos, hovf⟩
    · have h2le : stake.val * 2 ≤ 2 ^ 64 - 1 := by omega
      rcases u64_checked_mul_some (a := stake) (b := 2#u64) (by rw [h2]; exact h2le) with
        ⟨two, htwo_eq, htwo_val⟩
      rw [h2] at htwo_val
      rw [htwo_eq]
      simp only [core.option.Option.ok_or_some, bind_ok,
        core.result.Result.Insts.CoreOpsTry.branch]
      rcases u64_checked_div_some (a := stake) (b := 2#u64) (by rw [h2]; omega) with
        ⟨half, hhalf_eq, hhalf_val⟩
      rw [h2] at hhalf_val
      rw [hhalf_eq]
      simp only [core.option.Option.ok_or_some, bind_ok]
      have hhalf_le_two : half.val ≤ two.val := by
        have : stake.val / 2 ≤ stake.val := Nat.div_le_self _ 2
        omega
      rcases u64_checked_sub_some hhalf_le_two with ⟨tmh, htmh_eq, htmh_val⟩
      rw [htmh_eq]
      simp only [core.option.Option.ok_or_some, bind_ok]
      by_cases hk : kind.val ≤ 8
      · rcases u8_cases_le_8 kind hk with
          rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl
        · have hc : game.assert_conservation { p1 := stake, p2 := stake, gain := 0#u64 } stake =
              ok (core.result.Result.Ok ()) := (assert_conservation_ok_iff _ _).mpr ⟨h2le, by simp [hz]; omega⟩
          refine amounts_branch_ok _ stake _ hc ?_; dsimp only [exactPayoffSpec]
          have hv : (0#uscalar : Std.U8).val = 0 := by decide
          refine ⟨hs_pos, h2le, by omega, by omega, hc, ?_⟩
          refine ⟨fun _ => ⟨rfl, rfl, hz⟩, by omega, by omega, by omega, by omega, by omega⟩
        · have hc : game.assert_conservation { p1 := half, p2 := 0#u64, gain := tmh } stake =
              ok (core.result.Result.Ok ()) := (assert_conservation_ok_iff _ _).mpr ⟨h2le, by simp [hz]; omega⟩
          refine amounts_branch_ok _ stake _ hc ?_; dsimp only [exactPayoffSpec]
          have hv : (1#uscalar : Std.U8).val = 1 := by decide
          refine ⟨hs_pos, h2le, by omega, by omega, hc, ?_⟩
          refine ⟨by omega, fun _ => ⟨by omega, hz, by omega⟩, by omega, by omega, by omega, by omega⟩
        · have hc : game.assert_conservation { p1 := 0#u64, p2 := half, gain := tmh } stake =
              ok (core.result.Result.Ok ()) := (assert_conservation_ok_iff _ _).mpr ⟨h2le, by simp [hz]; omega⟩
          refine amounts_branch_ok _ stake _ hc ?_; dsimp only [exactPayoffSpec]
          have hv : (2#uscalar : Std.U8).val = 2 := by decide
          refine ⟨hs_pos, h2le, by omega, by omega, hc, ?_⟩
          refine ⟨by omega, by omega, fun _ => ⟨hz, by omega, by omega⟩, by omega, by omega, by omega⟩
        · have hc : game.assert_conservation { p1 := 0#u64, p2 := 0#u64, gain := two } stake =
              ok (core.result.Result.Ok ()) := (assert_conservation_ok_iff _ _).mpr ⟨h2le, by simp [hz]; omega⟩
          refine amounts_branch_ok _ stake _ hc ?_; dsimp only [exactPayoffSpec]
          have hv : (3#uscalar : Std.U8).val = 3 := by decide
          refine ⟨hs_pos, h2le, by omega, by omega, hc, ?_⟩
          refine ⟨by omega, by omega, by omega, fun _ => ⟨hz, hz, by omega⟩, by omega, by omega⟩
        · have hc : game.assert_conservation { p1 := two, p2 := 0#u64, gain := 0#u64 } stake =
              ok (core.result.Result.Ok ()) := (assert_conservation_ok_iff _ _).mpr ⟨h2le, by simp [hz]; omega⟩
          refine amounts_branch_ok _ stake _ hc ?_; dsimp only [exactPayoffSpec]
          have hv : (4#uscalar : Std.U8).val = 4 := by decide
          refine ⟨hs_pos, h2le, by omega, by omega, hc, ?_⟩
          refine ⟨by omega, by omega, by omega, by omega, fun _ => ⟨by omega, hz, hz⟩, by omega⟩
        · have hc : game.assert_conservation { p1 := 0#u64, p2 := two, gain := 0#u64 } stake =
              ok (core.result.Result.Ok ()) := (assert_conservation_ok_iff _ _).mpr ⟨h2le, by simp [hz]; omega⟩
          refine amounts_branch_ok _ stake _ hc ?_; dsimp only [exactPayoffSpec]
          have hv : (5#uscalar : Std.U8).val = 5 := by decide
          refine ⟨hs_pos, h2le, by omega, by omega, hc, ?_⟩
          refine ⟨by omega, by omega, by omega, by omega, by omega, fun _ => ⟨hz, by omega, hz⟩⟩
        · have hc : game.assert_conservation { p1 := two, p2 := 0#u64, gain := 0#u64 } stake =
              ok (core.result.Result.Ok ()) := (assert_conservation_ok_iff _ _).mpr ⟨h2le, by simp [hz]; omega⟩
          refine amounts_branch_ok _ stake _ hc ?_; dsimp only [exactPayoffSpec]
          have hv : (6#uscalar : Std.U8).val = 6 := by decide
          refine ⟨hs_pos, h2le, by omega, by omega, hc, ?_⟩
          refine ⟨by omega, by omega, by omega, by omega, fun _ => ⟨by omega, hz, hz⟩, by omega⟩
        · have hc : game.assert_conservation { p1 := 0#u64, p2 := two, gain := 0#u64 } stake =
              ok (core.result.Result.Ok ()) := (assert_conservation_ok_iff _ _).mpr ⟨h2le, by simp [hz]; omega⟩
          refine amounts_branch_ok _ stake _ hc ?_; dsimp only [exactPayoffSpec]
          have hv : (7#uscalar : Std.U8).val = 7 := by decide
          refine ⟨hs_pos, h2le, by omega, by omega, hc, ?_⟩
          refine ⟨by omega, by omega, by omega, by omega, by omega, fun _ => ⟨hz, by omega, hz⟩⟩
        · have hc : game.assert_conservation { p1 := 0#u64, p2 := 0#u64, gain := two } stake =
              ok (core.result.Result.Ok ()) := (assert_conservation_ok_iff _ _).mpr ⟨h2le, by simp [hz]; omega⟩
          refine amounts_branch_ok _ stake _ hc ?_; dsimp only [exactPayoffSpec]
          have hv : (8#uscalar : Std.U8).val = 8 := by decide
          refine ⟨hs_pos, h2le, by omega, by omega, hc, ?_⟩
          refine ⟨by omega, by omega, by omega, fun _ => ⟨hz, hz, by omega⟩, by omega, by omega⟩
      · have hgt : 8 < kind.val := by omega
        split
        all_goals
          first
          | (simp only [WP.spec_ok]; exact ⟨hs_pos, h2le, hgt⟩)
          | (exfalso; exact absurd hgt (by decide))

/-- **Universal Conservation Theorem** for `chain-core::game`:
    For EVERY valid outcome kind (`0..=8`) and EVERY valid stake (`0 < stake`, `2 * stake ≤ U64.max`),
    `amounts_for_kind kind stake` ALWAYS succeeds cleanly without panic or overflow,
    its returned payout ALWAYS passes `assert_conservation`, and satisfies exact
    lamport conservation `p.p1 + p.p2 + p.gain = 2 * stake` (including odd stakes). -/
theorem amounts_for_kind_universal_conservation
    (kind : Std.U8) (stake : Std.U64)
    (hk : kind.val ≤ 8) (hs_pos : 0 < stake.val) (hs_bound : stake.val * 2 ≤ 2 ^ 64 - 1) :
    ∃ p,
      game.amounts_for_kind kind stake = ok (core.result.Result.Ok p) ∧
      game.assert_conservation p stake = ok (core.result.Result.Ok ()) ∧
      p.p1.val + p.p2.val + p.gain.val = 2 * stake.val := by
  rcases spec_iff_exists_ok.mp (amounts_for_kind_spec kind stake) with ⟨r, hr, hspec⟩
  cases r with
  | Ok p => exact ⟨p, hr, hspec.2.2.2.2.1, hspec.2.2.2.1⟩
  | Err e => cases e <;> simp at hspec <;> omega

/-- Exact P1/P2 symmetry of `game.amounts_for_kind`:
    swapping outcome kind via `swapKind` swaps `p1` and `p2` while preserving `gain`. -/
theorem amounts_for_kind_symmetry
    {kind : Std.U8} {stake : Std.U64} {p p' : game.Payout}
    (h1 : game.amounts_for_kind kind stake = ok (core.result.Result.Ok p))
    (h2 : game.amounts_for_kind (swapKind kind) stake = ok (core.result.Result.Ok p')) :
    p'.p1 = p.p2 ∧ p'.p2 = p.p1 ∧ p'.gain = p.gain := by
  have hs1 := (WP.spec_ok _).mp (h1 ▸ amounts_for_kind_spec kind stake)
  have hs2 := (WP.spec_ok _).mp (h2 ▸ amounts_for_kind_spec (swapKind kind) stake)
  rcases hs1 with ⟨_, _, hk, _, _, hex1⟩
  rcases hs2 with ⟨_, _, _, _, _, hex2⟩
  rcases hex1 with ⟨h0, h1e, h2e, h38, h46, h57⟩
  rcases hex2 with ⟨h0', h1e', h2e', h38', h46', h57'⟩
  rcases u8_cases_le_8 kind hk with
    rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl <;>
    (simp only [swapKind] at h0' h1e' h2e' h38' h46' h57')
  · rcases h0 (by decide) with ⟨a, b, c⟩; rcases h0' (by decide) with ⟨a', b', c'⟩
    exact ⟨UScalar.eq_of_val_eq (by omega), UScalar.eq_of_val_eq (by omega), UScalar.eq_of_val_eq (by omega)⟩
  · rcases h1e (by decide) with ⟨a, b, c⟩; rcases h2e' (by decide) with ⟨a', b', c'⟩
    exact ⟨UScalar.eq_of_val_eq (by omega), UScalar.eq_of_val_eq (by omega), UScalar.eq_of_val_eq (by omega)⟩
  · rcases h2e (by decide) with ⟨a, b, c⟩; rcases h1e' (by decide) with ⟨a', b', c'⟩
    exact ⟨UScalar.eq_of_val_eq (by omega), UScalar.eq_of_val_eq (by omega), UScalar.eq_of_val_eq (by omega)⟩
  · rcases h38 (Or.inl (by decide)) with ⟨a, b, c⟩; rcases h38' (Or.inl (by decide)) with ⟨a', b', c'⟩
    exact ⟨UScalar.eq_of_val_eq (by omega), UScalar.eq_of_val_eq (by omega), UScalar.eq_of_val_eq (by omega)⟩
  · rcases h46 (Or.inl (by decide)) with ⟨a, b, c⟩; rcases h57' (Or.inl (by decide)) with ⟨a', b', c'⟩
    exact ⟨UScalar.eq_of_val_eq (by omega), UScalar.eq_of_val_eq (by omega), UScalar.eq_of_val_eq (by omega)⟩
  · rcases h57 (Or.inl (by decide)) with ⟨a, b, c⟩; rcases h46' (Or.inl (by decide)) with ⟨a', b', c'⟩
    exact ⟨UScalar.eq_of_val_eq (by omega), UScalar.eq_of_val_eq (by omega), UScalar.eq_of_val_eq (by omega)⟩
  · rcases h46 (Or.inr (by decide)) with ⟨a, b, c⟩; rcases h57' (Or.inr (by decide)) with ⟨a', b', c'⟩
    exact ⟨UScalar.eq_of_val_eq (by omega), UScalar.eq_of_val_eq (by omega), UScalar.eq_of_val_eq (by omega)⟩
  · rcases h57 (Or.inr (by decide)) with ⟨a, b, c⟩; rcases h46' (Or.inr (by decide)) with ⟨a', b', c'⟩
    exact ⟨UScalar.eq_of_val_eq (by omega), UScalar.eq_of_val_eq (by omega), UScalar.eq_of_val_eq (by omega)⟩
  · rcases h38 (Or.inr (by decide)) with ⟨a, b, c⟩; rcases h38' (Or.inr (by decide)) with ⟨a', b', c'⟩
    exact ⟨UScalar.eq_of_val_eq (by omega), UScalar.eq_of_val_eq (by omega), UScalar.eq_of_val_eq (by omega)⟩

/-! ## 4. `game.derive_kind` and `game.outcome_to_wins` Verification -/

/-- Complete specification of `game.derive_kind`:
    succeeds iff `matchup = 0` or (`matchup = 1` and `first_committer ∈ {1, 2}`),
    and every returned kind is in `0..=5` (strictly non-timeout). -/
theorem derive_kind_spec
    (matchup p1_guess p2_guess first_committer : Std.U8) :
    game.derive_kind matchup p1_guess p2_guess first_committer ⦃ r =>
      match r with
      | .Ok k =>
          k.val ≤ 5 ∧
          (matchup = 0#u8 ∨
            (matchup = 1#u8 ∧ (first_committer = 1#u8 ∨ first_committer = 2#u8)))
      | .Err e =>
          e = game.GameError.UnknownOutcome ∧
          matchup ≠ 0#u8 ∧
          ¬ (matchup = 1#u8 ∧ (first_committer = 1#u8 ∨ first_committer = 2#u8)) ⦄ := by
  unfold game.derive_kind
  have h0 : game.HOMOG_BOTH_CORRECT.val ≤ 5 := by unfold game.HOMOG_BOTH_CORRECT; decide
  have h1 : game.HOMOG_P1_CORRECT.val ≤ 5 := by unfold game.HOMOG_P1_CORRECT; decide
  have h2 : game.HOMOG_P2_CORRECT.val ≤ 5 := by unfold game.HOMOG_P2_CORRECT; decide
  have h3 : game.BOTH_WRONG.val ≤ 5 := by unfold game.BOTH_WRONG; decide
  have h4 : game.HETERO_P1_WINS.val ≤ 5 := by unfold game.HETERO_P1_WINS; decide
  have h5 : game.HETERO_P2_WINS.val ≤ 5 := by unfold game.HETERO_P2_WINS; decide
  split
  · split_ifs <;> simp only [WP.spec_ok] <;> exact ⟨by assumption, Or.inl (by decide)⟩
  · by_cases hfc1 : first_committer = 1#u8
    · subst hfc1
      have hne1 : ((1#u8 : Std.U8) != 1#u8) = false := by decide
      simp only [hne1, Bool.false_eq_true, ↓reduceIte]
      split_ifs <;> simp only [WP.spec_ok] <;> exact ⟨by assumption, Or.inr ⟨by decide, Or.inl trivial⟩⟩
    · have hne1 : (first_committer != 1#u8) = true := by simp [bne_iff_ne, hfc1]
      simp only [hne1, ↓reduceIte]
      by_cases hfc2 : first_committer = 2#u8
      · subst hfc2
        have hne2 : ((2#u8 : Std.U8) != 2#u8) = false := by decide
        simp only [hne2, Bool.false_eq_true, ↓reduceIte]
        split_ifs <;> simp only [WP.spec_ok] <;> exact ⟨by assumption, Or.inr ⟨by decide, Or.inr trivial⟩⟩
      · have hne2 : (first_committer != 2#u8) = true := by simp [bne_iff_ne, hfc2]
        simp only [hne2, ↓reduceIte, WP.spec_ok]
        exact ⟨trivial, by decide, fun ⟨_, hc⟩ => hc.elim hfc1 hfc2⟩
  · rename_i hne0 hne1
    simp only [WP.spec_ok]
    refine ⟨trivial, hne0, fun ⟨hm1, _⟩ => hne1 hm1⟩

/-- Exact P1/P2 symmetry of `game.derive_kind`:
    swapping player guesses and `first_committer` (1 ↔ 2) swaps the derived kind via `swapKind`. -/
theorem derive_kind_symmetry
    (matchup p1_guess p2_guess first_committer : Std.U8)
    {r : core.result.Result Std.U8 game.GameError}
    (hr : game.derive_kind matchup p1_guess p2_guess first_committer = ok r) :
    game.derive_kind matchup p2_guess p1_guess (swapCommitter first_committer) =
      ok (match r with | .Ok k => .Ok (swapKind k) | .Err e => .Err e) := by
  unfold game.derive_kind at hr ⊢
  have hk0 : swapKind game.HOMOG_BOTH_CORRECT = game.HOMOG_BOTH_CORRECT := by
    unfold game.HOMOG_BOTH_CORRECT swapKind; rfl
  have hk1 : swapKind game.HOMOG_P1_CORRECT = game.HOMOG_P2_CORRECT := by
    unfold game.HOMOG_P1_CORRECT game.HOMOG_P2_CORRECT swapKind; rfl
  have hk2 : swapKind game.HOMOG_P2_CORRECT = game.HOMOG_P1_CORRECT := by
    unfold game.HOMOG_P1_CORRECT game.HOMOG_P2_CORRECT swapKind; rfl
  have hk3 : swapKind game.BOTH_WRONG = game.BOTH_WRONG := by
    unfold game.BOTH_WRONG swapKind; rfl
  have hk4 : swapKind game.HETERO_P1_WINS = game.HETERO_P2_WINS := by
    unfold game.HETERO_P1_WINS game.HETERO_P2_WINS swapKind; rfl
  have hk5 : swapKind game.HETERO_P2_WINS = game.HETERO_P1_WINS := by
    unfold game.HETERO_P1_WINS game.HETERO_P2_WINS swapKind; rfl
  split at hr
  · by_cases hp1 : p1_guess = game.GUESS_SAME_TEAM <;>
      by_cases hp2 : p2_guess = game.GUESS_SAME_TEAM <;>
      (simp only [hp1, hp2, ↓reduceIte] at hr ⊢;
       have heq := ok_inj hr; subst heq;
       simp only [hk0, hk1, hk2, hk3])
  · unfold swapCommitter
    by_cases hfc1 : first_committer = 1#u8
    · subst hfc1
      have hne1 : ((1#u8 : Std.U8) != 1#u8) = false := by decide
      have h2ne1 : ((2#u8 : Std.U8) != 1#u8) = true := by decide
      have h2ne2 : ((2#u8 : Std.U8) != 2#u8) = false := by decide
      have h2eq1 : ¬ ((2#u8 : Std.U8) = 1#u8) := by decide
      by_cases hp1 : p1_guess = game.GUESS_DIFF_TEAM <;>
        by_cases hp2 : p2_guess = game.GUESS_DIFF_TEAM <;>
        (simp only [↓reduceIte, Bool.false_eq_true, hne1, h2ne1, h2ne2, h2eq1, hp1, hp2] at hr ⊢;
         have heq := ok_inj hr; subst heq;
         simp only [hk3, hk4, hk5])
    · by_cases hfc2 : first_committer = 2#u8
      · subst hfc2
        have hne1 : ((1#u8 : Std.U8) != 1#u8) = false := by decide
        have h2ne1 : ((2#u8 : Std.U8) != 1#u8) = true := by decide
        have h2ne2 : ((2#u8 : Std.U8) != 2#u8) = false := by decide
        have h2eq1 : ¬ ((2#u8 : Std.U8) = 1#u8) := by decide
        by_cases hp1 : p1_guess = game.GUESS_DIFF_TEAM <;>
          by_cases hp2 : p2_guess = game.GUESS_DIFF_TEAM <;>
          (simp only [↓reduceIte, Bool.false_eq_true, hne1, h2ne1, h2ne2, h2eq1, hp1, hp2] at hr ⊢;
           have heq := ok_inj hr; subst heq;
           simp only [hk3, hk4, hk5])
      · have hne1 : (first_committer != 1#u8) = true := by simp [bne_iff_ne, hfc1]
        have hne2 : (first_committer != 2#u8) = true := by simp [bne_iff_ne, hfc2]
        simp only [hfc1, hfc2, hne1, hne2, ↓reduceIte] at hr ⊢
        have heq := ok_inj hr; subst heq; rfl
  · rename_i hne0 hne1
    have heq := ok_inj hr; subst heq
    rfl

/-- Complete biconditional specification of `game.outcome_to_wins`. -/
theorem outcome_to_wins_spec (kind : Std.U8) :
    game.outcome_to_wins kind ⦃ r =>
      match r with
      | .Ok (w1, w2) =>
          kind.val ≤ 8 ∧
          (w1 = true ↔ kind.val = 0 ∨ kind.val = 1 ∨ kind.val = 4 ∨ kind.val = 6) ∧
          (w2 = true ↔ kind.val = 0 ∨ kind.val = 2 ∨ kind.val = 5 ∨ kind.val = 7)
      | .Err e =>
          e = game.GameError.UnknownOutcome ∧ 8 < kind.val ⦄ := by
  by_cases hk : kind.val ≤ 8
  · rcases u8_cases_le_8 kind hk with
      rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl <;>
      (rw [show game.outcome_to_wins _ = ok _ from rfl, WP.spec_ok]; decide)
  · unfold game.outcome_to_wins
    have hgt : 8 < kind.val := by omega
    split
    all_goals
      first
      | (simp only [WP.spec_ok]; exact ⟨trivial, hgt⟩)
      | (exfalso; exact absurd hgt (by decide))

/-- Exact P1/P2 symmetry of `game.outcome_to_wins`. -/
theorem outcome_to_wins_symmetry
    (kind : Std.U8) {r : core.result.Result (Bool × Bool) game.GameError}
    (hr : game.outcome_to_wins kind = ok r) :
    game.outcome_to_wins (swapKind kind) =
      ok (match r with | .Ok (w1, w2) => .Ok (w2, w1) | .Err e => .Err e) := by
  by_cases hk : kind.val ≤ 8
  · rcases u8_cases_le_8 kind hk with
      rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl <;>
      (have heq := ok_inj hr; subst heq; rfl)
  · have hgt : 8 < kind.val := by omega
    have hfix : swapKind kind = kind := by
      unfold swapKind
      split
      all_goals first | rfl | (exfalso; exact absurd hgt (by decide))
    rw [hfix]
    have hs := (WP.spec_ok _).mp (hr ▸ outcome_to_wins_spec kind)
    cases r with
    | Ok _ => exfalso; omega
    | Err e => exact hr

/-- **Tier 2 End-to-End Game Resolution & Economic-Leaderboard Alignment Theorem**:
    For EVERY valid matchup (`matchup = 0`, or `matchup = 1` with `first_committer ∈ {1, 2}`),
    EVERY pair of player guesses, and EVERY valid stake (`0 < stake`, `2 * stake ≤ U64.max`):
    1. `derive_kind` ALWAYS succeeds with `kind ≤ 5`,
    2. `amounts_for_kind kind stake` ALWAYS succeeds with `p` passing `assert_conservation`,
    3. `p.p1 + p.p2 + p.gain = 2 * stake`,
    4. `outcome_to_wins kind` ALWAYS succeeds with `(w1, w2)`,
    5. No player receives lamports without earning a win (`p.p1 > 0 → w1 = true`, `p.p2 > 0 → w2 = true`),
    6. For `stake ≥ 2`, receiving positive lamports is EXACTLY equivalent to earning a win
       (`p.p1 > 0 ↔ w1 = true` and `p.p2 > 0 ↔ w2 = true`). -/
theorem derive_kind_to_amounts_and_wins_sound
    (matchup p1_guess p2_guess first_committer : Std.U8) (stake : Std.U64)
    (hvalid : matchup = 0#u8 ∨
      (matchup = 1#u8 ∧ (first_committer = 1#u8 ∨ first_committer = 2#u8)))
    (hs_pos : 0 < stake.val) (hs_bound : stake.val * 2 ≤ 2 ^ 64 - 1) :
    ∃ kind p w1 w2,
      game.derive_kind matchup p1_guess p2_guess first_committer = ok (core.result.Result.Ok kind) ∧
      kind.val ≤ 5 ∧
      game.amounts_for_kind kind stake = ok (core.result.Result.Ok p) ∧
      game.assert_conservation p stake = ok (core.result.Result.Ok ()) ∧
      p.p1.val + p.p2.val + p.gain.val = 2 * stake.val ∧
      game.outcome_to_wins kind = ok (core.result.Result.Ok (w1, w2)) ∧
      (0 < p.p1.val → w1 = true) ∧
      (0 < p.p2.val → w2 = true) ∧
      (2 ≤ stake.val → (0 < p.p1.val ↔ w1 = true) ∧ (0 < p.p2.val ↔ w2 = true)) := by
  rcases spec_iff_exists_ok.mp (derive_kind_spec matchup p1_guess p2_guess first_committer) with
    ⟨rk, hrk, hkspec⟩
  cases rk with
  | Err e =>
    rcases hkspec with ⟨_, hne0, hne1⟩
    rcases hvalid with h0 | h1
    · exact absurd h0 hne0
    · exact absurd h1 hne1
  | Ok kind =>
    have hk5 : kind.val ≤ 5 := hkspec.1
    rcases amounts_for_kind_universal_conservation kind stake (by omega) hs_pos hs_bound with
      ⟨p, hp, hcons, hsum⟩
    have hpspec := (WP.spec_ok _).mp (hp ▸ amounts_for_kind_spec kind stake)
    rcases spec_iff_exists_ok.mp (outcome_to_wins_spec kind) with ⟨rw_, hrw, hwspec⟩
    cases rw_ with
    | Err e => exfalso; omega
    | Ok ww =>
      rcases ww with ⟨w1, w2⟩
      rcases hwspec with ⟨_, hw1, hw2⟩
      rcases hpspec.2.2.2.2.2 with ⟨h0, h1, h2, h38, h46, h57⟩
      refine ⟨kind, p, w1, w2, hrk, hk5, hp, hcons, hsum, hrw, ?_, ?_, ?_⟩
      · intro hp1
        rcases u8_cases_le_8 kind (by omega) with
          rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl
        · exact hw1.mpr (Or.inl (by decide))
        · exact hw1.mpr (Or.inr (Or.inl (by decide)))
        · rcases h2 (by decide) with ⟨hp1z, _, _⟩; omega
        · rcases h38 (Or.inl (by decide)) with ⟨hp1z, _, _⟩; omega
        · exact hw1.mpr (Or.inr (Or.inr (Or.inl (by decide))))
        · rcases h57 (Or.inl (by decide)) with ⟨hp1z, _, _⟩; omega
        · exact absurd hk5 (by decide)
        · exact absurd hk5 (by decide)
        · exact absurd hk5 (by decide)
      · intro hp2
        rcases u8_cases_le_8 kind (by omega) with
          rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl
        · exact hw2.mpr (Or.inl (by decide))
        · rcases h1 (by decide) with ⟨_, hp2z, _⟩; omega
        · exact hw2.mpr (Or.inr (Or.inl (by decide)))
        · rcases h38 (Or.inl (by decide)) with ⟨_, hp2z, _⟩; omega
        · rcases h46 (Or.inl (by decide)) with ⟨_, hp2z, _⟩; omega
        · exact hw2.mpr (Or.inr (Or.inr (Or.inl (by decide))))
        · exact absurd hk5 (by decide)
        · exact absurd hk5 (by decide)
        · exact absurd hk5 (by decide)
      · intro hs2
        rcases u8_cases_le_8 kind (by omega) with
          rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl
        · rcases h0 (by decide) with ⟨a, b, _⟩
          exact ⟨⟨fun _ => hw1.mpr (Or.inl (by decide)), fun _ => by omega⟩,
                 ⟨fun _ => hw2.mpr (Or.inl (by decide)), fun _ => by omega⟩⟩
        · rcases h1 (by decide) with ⟨a, b, _⟩
          have hv : (1#uscalar : Std.U8).val = 1 := by decide
          have hfalse2 : w2 ≠ true := fun ht => by have := hw2.mp ht; omega
          exact ⟨⟨fun _ => hw1.mpr (Or.inr (Or.inl hv)), fun _ => by omega⟩,
                 ⟨fun h => by omega, fun h => absurd h hfalse2⟩⟩
        · rcases h2 (by decide) with ⟨a, b, _⟩
          have hv : (2#uscalar : Std.U8).val = 2 := by decide
          have hfalse1 : w1 ≠ true := fun ht => by have := hw1.mp ht; omega
          exact ⟨⟨fun h => by omega, fun h => absurd h hfalse1⟩,
                 ⟨fun _ => hw2.mpr (Or.inr (Or.inl hv)), fun _ => by omega⟩⟩
        · rcases h38 (Or.inl (by decide)) with ⟨a, b, _⟩
          have hv : (3#uscalar : Std.U8).val = 3 := by decide
          have hfalse1 : w1 ≠ true := fun ht => by have := hw1.mp ht; omega
          have hfalse2 : w2 ≠ true := fun ht => by have := hw2.mp ht; omega
          exact ⟨⟨fun h => by omega, fun h => absurd h hfalse1⟩,
                 ⟨fun h => by omega, fun h => absurd h hfalse2⟩⟩
        · rcases h46 (Or.inl (by decide)) with ⟨a, b, _⟩
          have hv : (4#uscalar : Std.U8).val = 4 := by decide
          have hfalse2 : w2 ≠ true := fun ht => by have := hw2.mp ht; omega
          exact ⟨⟨fun _ => hw1.mpr (Or.inr (Or.inr (Or.inl hv))), fun _ => by omega⟩,
                 ⟨fun h => by omega, fun h => absurd h hfalse2⟩⟩
        · rcases h57 (Or.inl (by decide)) with ⟨a, b, _⟩
          have hv : (5#uscalar : Std.U8).val = 5 := by decide
          have hfalse1 : w1 ≠ true := fun ht => by have := hw1.mp ht; omega
          exact ⟨⟨fun h => by omega, fun h => absurd h hfalse1⟩,
                 ⟨fun _ => hw2.mpr (Or.inr (Or.inr (Or.inl hv))), fun _ => by omega⟩⟩
        · exact absurd hk5 (by decide)
        · exact absurd hk5 (by decide)
        · exact absurd hk5 (by decide)

/-- Win-vs-profit asymmetry: `HOMOG_BOTH_CORRECT` (`0`) is the UNIQUE outcome where both
    players earn a leaderboard win, while returning each player's exact stake (`gain = 0`). -/
theorem homog_both_correct_unique_double_win
    (kind : Std.U8) (stake : Std.U64)
    (hs_pos : 0 < stake.val) (hs_bound : stake.val * 2 ≤ 2 ^ 64 - 1) :
    (game.outcome_to_wins kind = ok (core.result.Result.Ok (true, true)) ↔ kind = 0#u8) ∧
    game.amounts_for_kind 0#u8 stake =
      ok (core.result.Result.Ok { p1 := stake, p2 := stake, gain := 0#u64 }) := by
  constructor
  · constructor
    · intro h
      have hs := (WP.spec_ok _).mp (h ▸ outcome_to_wins_spec kind)
      rcases hs with ⟨_, hw1, hw2⟩
      have h1 := hw1.mp rfl
      have h2 := hw2.mp rfl
      have hz : (0#u8 : Std.U8).val = 0 := by decide
      exact UScalar.eq_of_val_eq (by omega)
    · rintro rfl; rfl
  · rcases amounts_for_kind_universal_conservation 0#u8 stake (by decide) hs_pos hs_bound with
      ⟨p, hp, _, _⟩
    have hps := (WP.spec_ok _).mp (hp ▸ amounts_for_kind_spec 0#u8 stake)
    rcases hps.2.2.2.2.2.1 (by decide) with ⟨hp1, hp2, hpg⟩
    rw [hp]
    congr 2
    cases p with | mk a b c =>
    have hz : (0#u64 : Std.U64).val = 0 := by decide
    simp only at hp1 hp2 hpg
    rw [UScalar.eq_of_val_eq hp1, UScalar.eq_of_val_eq hp2, UScalar.eq_of_val_eq (by omega : c.val = (0#u64 : Std.U64).val)]

/-! ## 5. `game.compute_score` Verification -/

/-- Complete biconditional specification of `game.compute_score`:
    returns `Err ZeroGames` iff `games = 0`, `Err Overflow` iff `games > 0 ∧ wins² > U64.max`,
    and `Ok s` with `s.val = (wins.val * wins.val) / games.val` otherwise. -/
theorem compute_score_spec (wins games : Std.U64) :
    game.compute_score wins games ⦃ r =>
      match r with
      | .Ok s =>
          0 < games.val ∧
          wins.val * wins.val ≤ 2 ^ 64 - 1 ∧
          s.val = (wins.val * wins.val) / games.val
      | .Err .ZeroGames => games.val = 0
      | .Err .Overflow => 0 < games.val ∧ 2 ^ 64 - 1 < wins.val * wins.val
      | .Err .ZeroStake => False
      | .Err .UnknownOutcome => False ⦄ := by
  unfold game.compute_score
  have hz : (0#u64 : Std.U64).val = 0 := by decide
  by_cases hg0 : games = 0#u64
  · simp only [hg0, ↓reduceIte, WP.spec_ok]; exact hz
  · simp only [hg0, ↓reduceIte, lift, bind_ok]
    have hg_ne : games.val ≠ 0 := fun h => hg0 (UScalar.eq_of_val_eq (h.trans hz.symm))
    have hg_pos : 0 < games.val := Nat.pos_of_ne_zero hg_ne
    by_cases hovf : 2 ^ 64 - 1 < wins.val * wins.val
    · rw [u64_checked_mul_none hovf]
      simp only [core.option.Option.ok_or_none, bind_ok,
        core.result.Result.Insts.CoreOpsTry.branch, from_residual_same, WP.spec_ok]
      exact ⟨hg_pos, hovf⟩
    · have hsq_le : wins.val * wins.val ≤ 2 ^ 64 - 1 := by omega
      rcases u64_checked_mul_some hsq_le with ⟨wsq, hwsq_eq, hwsq_val⟩
      rw [hwsq_eq]
      simp only [core.option.Option.ok_or_some, bind_ok,
        core.result.Result.Insts.CoreOpsTry.branch]
      rcases u64_checked_div_some (a := wsq) hg_ne with ⟨q, hq_eq, hq_val⟩
      rw [hq_eq]
      simp only [core.option.Option.ok_or_some, WP.spec_ok]
      exact ⟨hg_pos, hsq_le, by rw [hq_val, hwsq_val]⟩

/-- Exact square-overflow threshold: `wins² ≤ U64.max ↔ wins ≤ 2³² - 1` (`4294967295`). -/
theorem compute_score_overflow_threshold (wins : Std.U64) :
    wins.val * wins.val ≤ 2 ^ 64 - 1 ↔ wins.val ≤ 2 ^ 32 - 1 := by
  constructor
  · intro h
    by_contra hgt
    have hge : 2 ^ 32 ≤ wins.val := by omega
    have hmul : 2 ^ 32 * 2 ^ 32 ≤ wins.val * wins.val := Nat.mul_le_mul hge hge
    have hpow : 2 ^ 32 * 2 ^ 32 = 2 ^ 64 := by norm_num
    omega
  · intro h
    have hmul : wins.val * wins.val ≤ (2 ^ 32 - 1) * (2 ^ 32 - 1) := Nat.mul_le_mul h h
    have hpow : (2 ^ 32 - 1) * (2 ^ 32 - 1) ≤ 2 ^ 64 - 1 := by norm_num
    exact le_trans hmul hpow

/-- Fundamental Euclidean bounds and upper bound `score ≤ wins` (when `wins ≤ games`, with equality at 100% win rate). -/
theorem compute_score_bounds
    {wins games s : Std.U64}
    (h : game.compute_score wins games = ok (core.result.Result.Ok s)) :
    s.val * games.val ≤ wins.val * wins.val ∧
    wins.val * wins.val < (s.val + 1) * games.val ∧
    (wins.val ≤ games.val → s.val ≤ wins.val) ∧
    (wins = games → s = wins) := by
  have hs := (WP.spec_ok _).mp (h ▸ compute_score_spec wins games)
  rcases hs with ⟨hg_pos, _, hval⟩
  refine ⟨?_, ?_, ?_, ?_⟩
  · rw [hval]; exact Nat.div_mul_le_self _ _
  · rw [hval]
    have hdm := Nat.div_add_mod (wins.val * wins.val) games.val
    have hmod := Nat.mod_lt (wins.val * wins.val) hg_pos
    nlinarith
  · intro hle
    rw [hval]
    have hmul : wins.val * wins.val ≤ wins.val * games.val := Nat.mul_le_mul_left wins.val hle
    have hdiv := Nat.div_le_div_right (c := games.val) hmul
    rwa [Nat.mul_div_cancel wins.val hg_pos] at hdiv
  · intro heq
    subst heq
    apply UScalar.eq_of_val_eq
    rw [hval, Nat.mul_div_cancel wins.val hg_pos]

/-- `game.compute_score` is monotone in `wins`. -/
theorem compute_score_mono_wins
    {w₁ w₂ games s₁ s₂ : Std.U64}
    (hle : w₁.val ≤ w₂.val)
    (h1 : game.compute_score w₁ games = ok (core.result.Result.Ok s₁))
    (h2 : game.compute_score w₂ games = ok (core.result.Result.Ok s₂)) :
    s₁.val ≤ s₂.val := by
  have hs1 := (WP.spec_ok _).mp (h1 ▸ compute_score_spec w₁ games)
  have hs2 := (WP.spec_ok _).mp (h2 ▸ compute_score_spec w₂ games)
  rw [hs1.2.2, hs2.2.2]
  exact Nat.div_le_div_right (Nat.mul_le_mul hle hle)

/-- `game.compute_score` is antitone in `games`. -/
theorem compute_score_antitone_games
    {wins g₁ g₂ s₁ s₂ : Std.U64}
    (hle : g₁.val ≤ g₂.val)
    (h1 : game.compute_score wins g₁ = ok (core.result.Result.Ok s₁))
    (h2 : game.compute_score wins g₂ = ok (core.result.Result.Ok s₂)) :
    s₂.val ≤ s₁.val := by
  have hs1 := (WP.spec_ok _).mp (h1 ▸ compute_score_spec wins g₁)
  have hs2 := (WP.spec_ok _).mp (h2 ▸ compute_score_spec wins g₂)
  rw [hs1.2.2, hs2.2.2]
  exact Nat.div_le_div_left hle hs1.1

/-- Volume-scaling property: at fixed win rate `(k * wins) / (k * games)`,
    score scales linearly (`s_scaled ≥ k * s_base`, rewarding longer consistent records). -/
theorem compute_score_volume_scaling
    {wins games kw kg s_base s_scaled : Std.U64} {k : ℕ}
    (hk : 0 < k)
    (hkw : kw.val = k * wins.val) (hkg : kg.val = k * games.val)
    (h1 : game.compute_score wins games = ok (core.result.Result.Ok s_base))
    (h2 : game.compute_score kw kg = ok (core.result.Result.Ok s_scaled)) :
    s_scaled.val = (k * (wins.val * wins.val)) / games.val ∧
    k * s_base.val ≤ s_scaled.val := by
  have hs1 := (WP.spec_ok _).mp (h1 ▸ compute_score_spec wins games)
  have hs2 := (WP.spec_ok _).mp (h2 ▸ compute_score_spec kw kg)
  have heq : s_scaled.val = (k * (wins.val * wins.val)) / games.val := by
    rw [hs2.2.2, hkw, hkg]
    have hnum : (k * wins.val) * (k * wins.val) = (k * (wins.val * wins.val)) * k := by ring
    have hden : k * games.val = games.val * k := Nat.mul_comm k games.val
    rw [hnum, hden, Nat.mul_div_mul_right _ _ hk]
  refine ⟨heq, ?_⟩
  rw [heq, hs1.2.2]
  have hmul : k * ((wins.val * wins.val) / games.val) * games.val ≤ k * (wins.val * wins.val) := by
    have hdm : (wins.val * wins.val) / games.val * games.val ≤ wins.val * wins.val :=
      Nat.div_mul_le_self _ _
    have := Nat.mul_le_mul_left k hdm
    simpa [Nat.mul_assoc] using this
  exact (Nat.le_div_iff_mul_le hs1.1).mpr hmul

end ChainCoreGameSoundness
