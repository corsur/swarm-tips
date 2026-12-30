-- SPDX-License-Identifier: Apache-2.0
-- @lean-policy: 7
-- @aeneas-crate: xchain-core
-- @aeneas-rev: 7d2dc3990a5947c7769da8ef5e16c028fc49b592
-- @charon-rev: e24d723784bbaf54f33165d3b50ef1fe056de168
-- @rust-source: crates/xchain-core/src/lib.rs
-- @rust-source-sha256: 16b182e3ee18bbe5a0180805af8e81ccdf6ea2048d6015ba68b037928385a79a

import Aeneas
import Mathlib.Probability.BrownianMotion.Basic
import Mathlib.Probability.Process.Stopping
import Mathlib.Analysis.Calculus.Deriv.Basic
import Mathlib.Analysis.SpecialFunctions.Pow.Real
import Mathlib.Analysis.SpecialFunctions.Pow.Deriv
import Mathlib.Probability.ProductMeasure
import Mathlib.Probability.Moments.Basic
import Mathlib.MeasureTheory.OuterMeasure.BorelCantelli
import Mathlib.Analysis.Normed.Group.FunctionSeries
import Mathlib.Analysis.SpecificLimits.Normed

open Aeneas Aeneas.Std Result ControlFlow Error

/-!
# Real-Code Smart-Contract FV + Stochastic PDE Frontier (Policy v7 / Aeneas): Cross-Chain FX Free-Option Dominance & Finite-Horizon American Put Free-Boundary Variational Inequality

Mechanically extracted via Charon + Aeneas (zero axioms, zero hand-simplified proxies) directly from
Swarm's production cross-chain Coordination Game Solana core (`crates/xchain-core/src/lib.rs`),
coupled to continuous-time stochastic optimal stopping and the classical finite-horizon American
put parabolic free-boundary variational inequality (McKean 1965 / Van Moerbeke 1976 / Jacka 1991 /
Peskir 2005).

Prove-only Policy v7 (`export-kernel`, `leanprover/lean4:v4.36.0` + Aeneas + Mathlib, verified by
independent `con-leche` + `con-ron` kernel checkers): earn the bounty by proving
`theorem proof : statementProp` using only standard Lean axioms
(`propext`, `Classical.choice`, `Quot.sound`).
-/

namespace xchain_core

/-- [xchain_core::FX_BAND_BPS]
    Source: 'crates/xchain-core/src/lib.rs', line 27
    Maximum allowed cross-chain FX quote deviation band in basis points (300 bps = 3%). -/
@[global_simps, irreducible] def FX_BAND_BPS : Std.U16 := 300#u16

/-- [core::option::{impl core::ops::try_trait::Try for core::option::Option<T>}::branch]:
    Source: '/rustc/library/core/src/option.rs', lines 2875:4-2875:64
    Name pattern: [core::option::{core::ops::try_trait::Try<core::option::Option<@T>>}::branch]
    Visibility: public -/
@[rust_fun
  "core::option::{core::ops::try_trait::Try<core::option::Option<@T>>}::branch"]
def core.option.Option.Insts.CoreOpsTry_traitTry.branch
  {T : Type _} (self : Option T) :
  Result (core.ops.control_flow.ControlFlow (Option Never) T)
  := do
  match self with
  | none => ok (core.ops.control_flow.ControlFlow.Break none)
  | some v => ok (core.ops.control_flow.ControlFlow.Continue v)

/-- [core::option::{impl core::ops::try_trait::FromResidual<core::option::Option<!>> for core::option::Option<T>}::from_residual]:
    Source: '/rustc/library/core/src/option.rs', lines 2889:4-2889:49
    Name pattern: [core::option::{core::ops::try_trait::FromResidual<core::option::Option<@T>, core::option::Option<!>>}::from_residual]
    Visibility: public -/
@[rust_fun
  "core::option::{core::ops::try_trait::FromResidual<core::option::Option<@T>, core::option::Option<!>>}::from_residual"]
def
  core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
  (T : Type _) (residual : Option Never) : Result (Option T) := do
  match residual with
  | none => ok none
  | some _ => fail panic

/-- [xchain_core::BPS_DENOMINATOR]
    Source: 'crates/xchain-core/src/lib.rs', lines 20:0-20:40
    Visibility: public -/
@[global_simps, irreducible] def BPS_DENOMINATOR : Std.U64 := 10000#u64

/-- [xchain_core::MIN_TREASURY_SPLIT_BPS]
    Source: 'crates/xchain-core/src/lib.rs', lines 22:0-22:46
    Visibility: public -/
@[global_simps, irreducible] def MIN_TREASURY_SPLIT_BPS : Std.U16 := 2000#u16

/-- [xchain_core::MAX_TREASURY_SPLIT_BPS]
    Source: 'crates/xchain-core/src/lib.rs', lines 24:0-24:46
    Visibility: public -/
@[global_simps, irreducible] def MAX_TREASURY_SPLIT_BPS : Std.U16 := 8000#u16

/-- [xchain_core::PLAYER_IS_P1_MASK]
    Source: 'crates/xchain-core/src/lib.rs', lines 64:0-64:39
    Visibility: public -/
@[global_simps, irreducible] def PLAYER_IS_P1_MASK : Std.U8 := 1#u8

/-- [xchain_core::XMatchStatusCore]
    Source: 'crates/xchain-core/src/lib.rs', lines 80:0-89:1
    Visibility: public -/
@[discriminant u8]
inductive XMatchStatusCore where
| None : XMatchStatusCore
| Funded : XMatchStatusCore
| Locked : XMatchStatusCore
| Claiming : XMatchStatusCore
| Settled : XMatchStatusCore
| ClaimSettled : XMatchStatusCore
| RefundedNoCert : XMatchStatusCore
| RefundedTimeout : XMatchStatusCore

/-- [xchain_core::XOutcomeCore]
    Source: 'crates/xchain-core/src/lib.rs', lines 95:0-105:1
    Visibility: public -/
@[discriminant u8]
inductive XOutcomeCore where
| HomogBothCorrect : XOutcomeCore
| HomogP1Correct : XOutcomeCore
| HomogP2Correct : XOutcomeCore
| BothWrong : XOutcomeCore
| HeteroP1Wins : XOutcomeCore
| HeteroP2Wins : XOutcomeCore
| TimeoutP1Wins : XOutcomeCore
| TimeoutP2Wins : XOutcomeCore
| TimeoutBothForfeit : XOutcomeCore

/-- [xchain_core::XChainCoreError]
    Source: 'crates/xchain-core/src/lib.rs', lines 120:0-136:1
    Visibility: public -/
@[discriminant u8]
inductive XChainCoreError where
| InvalidStatus : XChainCoreError
| CertMismatch : XChainCoreError
| StaleQuote : XChainCoreError
| DeadlineNotReached : XChainCoreError
| DeadlinePassed : XChainCoreError
| PoolInsufficient : XChainCoreError
| TrancheTooLarge : XChainCoreError
| DailyTrancheCapExceeded : XChainCoreError
| BadConfig : XChainCoreError
| BadOutcome : XChainCoreError
| ArithmeticOverflow : XChainCoreError
| InsufficientLamports : XChainCoreError
| InvalidGameState : XChainCoreError
| ShortfallOutstanding : XChainCoreError
| NothingToClaim : XChainCoreError

/-- [xchain_core::XLegSplitCore]
    Source: 'crates/xchain-core/src/lib.rs', lines 144:0-150:1
    Visibility: public -/
structure XLegSplitCore where
  to_player : Std.U64
  to_treasury : Std.U64
  to_prize : Std.U64
  to_pool_reimburse : Std.U64
  tranche_released : Std.U64

/-- [xchain_core::CoreXMatch]
    Source: 'crates/xchain-core/src/lib.rs', lines 154:0-170:1
    Visibility: public -/
structure CoreXMatch where
  flags : Std.U8
  stake_lamports : Std.U64
  tranche_lamports : Std.U64
  fund_deadline : Std.I64
  match_deadline : Std.I64
  locked_at : Std.I64
  claim_window_end : Std.I64
  claim_window_secs : Std.U32
  best_step_count : Std.U8
  best_outcome_kind : Std.U8
  local_equivocated : Bool
  counter_equivocated : Bool
  status : XMatchStatusCore

/-- [xchain_core::CoreXPool]
    Source: 'crates/xchain-core/src/lib.rs', lines 174:0-180:1
    Visibility: public -/
structure CoreXPool where
  free_lamports : Std.U64
  locked_lamports : Std.U64
  max_tranche_lamports : Std.U64
  max_claim_window_secs : Std.U32
  skew_margin_secs : Std.U32

/-- [xchain_core::SettleXMatchPlan]
    Source: 'crates/xchain-core/src/lib.rs', lines 213:0-224:1
    Visibility: public -/
structure SettleXMatchPlan where
  xmatch : CoreXMatch
  pool : CoreXPool
  outcome : XOutcomeCore
  split : XLegSplitCore
  effective_to_treasury : Std.U64
  effective_to_prize : Std.U64
  tranche_consumed : Std.U64
  from_match_to_player : Std.U64
  from_match_total : Std.U64
  local_player_won : Bool

/-- [xchain_core::flag_is_p1]:
    Source: 'crates/xchain-core/src/lib.rs', lines 250:0-252:1
    Visibility: public -/
def flag_is_p1 (flags : Std.U8) : Result Bool := do
  let i ← lift (flags &&& PLAYER_IS_P1_MASK)
  ok (i != 0#u8)

/-- [xchain_core::outcome_local_won]:
    Source: 'crates/xchain-core/src/lib.rs', lines 379:0-390:1
    Visibility: public -/
def outcome_local_won
  (outcome : XOutcomeCore) (local_is_p1 : Bool) : Result Bool := do
  match outcome with
  | XOutcomeCore.HomogBothCorrect => ok true
  | XOutcomeCore.HomogP1Correct => ok local_is_p1
  | XOutcomeCore.HomogP2Correct => ok (¬ local_is_p1)
  | XOutcomeCore.BothWrong => ok false
  | XOutcomeCore.HeteroP1Wins => ok local_is_p1
  | XOutcomeCore.HeteroP2Wins => ok (¬ local_is_p1)
  | XOutcomeCore.TimeoutP1Wins => ok local_is_p1
  | XOutcomeCore.TimeoutP2Wins => ok (¬ local_is_p1)
  | XOutcomeCore.TimeoutBothForfeit => ok false

/-- [xchain_core::mul_div_u64]:
    Source: 'crates/xchain-core/src/lib.rs', lines 518:0-528:1
    Visibility: public -/
def mul_div_u64
  (a : Std.U64) (b : Std.U64) (denom : Std.U64) : Result (Option Std.U64) := do
  if denom = 0#u64
  then ok none
  else
    let i ← lift (UScalar.cast .U128 a)
    let i1 ← lift (UScalar.cast .U128 b)
    let o ← lift (U128.checked_mul i i1)
    let cf ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o
    match cf with
    | core.ops.control_flow.ControlFlow.Continue val =>
      let i2 ← lift (UScalar.cast .U128 denom)
      let o1 ← lift (U128.checked_div val i2)
      let cf1 ← core.option.Option.Insts.CoreOpsTry_traitTry.branch o1
      match cf1 with
      | core.ops.control_flow.ControlFlow.Continue val1 =>
        let i3 ← lift (UScalar.cast .U128 core.num.U64.MAX)
        if val1 > i3
        then ok none
        else let i4 ← lift (UScalar.cast .U64 val1)
             ok (some i4)
      | core.ops.control_flow.ControlFlow.Break residual =>
        core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
          Std.U64 residual
    | core.ops.control_flow.ControlFlow.Break residual =>
      core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual
        Std.U64 residual

/-- [xchain_core::check_quote_freshness]:
    Source: 'crates/xchain-core/src/lib.rs', lines 541:0-559:1
    Visibility: public -/
def check_quote_freshness
  (quote_timestamp : Std.U64) (quote_max_age_secs : Std.U32)
  (anchor_time : Std.I64) :
  Result (core.result.Result Unit XChainCoreError)
  := do
  let i ← lift (UScalar.cast .U128 quote_timestamp)
  let i1 ← lift (UScalar.cast .U128 quote_max_age_secs)
  let o ← lift (U128.checked_add i i1)
  let r ← core.option.Option.ok_or o XChainCoreError.ArithmeticOverflow
  let cf ← core.result.Result.Insts.CoreOpsTry.branch r
  match cf with
  | core.ops.control_flow.ControlFlow.Continue val =>
    let anchor ←
      if anchor_time <= 0#i64
      then ok 0#u128
      else ok (IScalar.hcast .U128 anchor_time)
    if val >= anchor
    then ok (core.result.Result.Ok ())
    else ok (core.result.Result.Err XChainCoreError.StaleQuote)
  | core.ops.control_flow.ControlFlow.Break residual =>
    core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
      Unit (core.convert.FromSame XChainCoreError) residual

/-- [xchain_core::compute_xleg_payoff]:
    Source: 'crates/xchain-core/src/lib.rs', lines 567:0-716:1
    Visibility: public -/
def compute_xleg_payoff
  (outcome : XOutcomeCore) (local_is_p1 : Bool) (stake : Std.U64)
  (tranche : Std.U64) (treasury_split_bps : Std.U16) :
  Result (core.result.Result XLegSplitCore XChainCoreError)
  := do
  if stake = 0#u64
  then ok (core.result.Result.Err XChainCoreError.ArithmeticOverflow)
  else
    if treasury_split_bps < MIN_TREASURY_SPLIT_BPS
    then ok (core.result.Result.Err XChainCoreError.InvalidGameState)
    else
      if treasury_split_bps > MAX_TREASURY_SPLIT_BPS
      then ok (core.result.Result.Err XChainCoreError.InvalidGameState)
      else
        let bps ← lift (UScalar.cast .U64 treasury_split_bps)
        let o ← lift (U64.checked_add stake tranche)
        let r ← core.option.Option.ok_or o XChainCoreError.ArithmeticOverflow
        let cf ← core.result.Result.Insts.CoreOpsTry.branch r
        match cf with
        | core.ops.control_flow.ControlFlow.Continue val =>
          let o1 ← lift (U64.checked_div stake 2#u64)
          let r1 ←
            core.option.Option.ok_or o1 XChainCoreError.ArithmeticOverflow
          let cf1 ← core.result.Result.Insts.CoreOpsTry.branch r1
          match cf1 with
          | core.ops.control_flow.ControlFlow.Continue val1 =>
            let o2 ← lift (U64.checked_sub stake val1)
            let r2 ←
              core.option.Option.ok_or o2 XChainCoreError.ArithmeticOverflow
            let cf2 ← core.result.Result.Insts.CoreOpsTry.branch r2
            match cf2 with
            | core.ops.control_flow.ControlFlow.Continue val2 =>
              let o3 ← mul_div_u64 val2 bps BPS_DENOMINATOR
              let r3 ←
                core.option.Option.ok_or o3 XChainCoreError.ArithmeticOverflow
              let cf3 ← core.result.Result.Insts.CoreOpsTry.branch r3
              match cf3 with
              | core.ops.control_flow.ControlFlow.Continue val3 =>
                let o4 ← lift (U64.checked_sub val2 val3)
                let r4 ←
                  core.option.Option.ok_or o4
                    XChainCoreError.ArithmeticOverflow
                let cf4 ← core.result.Result.Insts.CoreOpsTry.branch r4
                match cf4 with
                | core.ops.control_flow.ControlFlow.Continue val4 =>
                  let o5 ← mul_div_u64 stake bps BPS_DENOMINATOR
                  let r5 ←
                    core.option.Option.ok_or o5
                      XChainCoreError.ArithmeticOverflow
                  let cf5 ← core.result.Result.Insts.CoreOpsTry.branch r5
                  match cf5 with
                  | core.ops.control_flow.ControlFlow.Continue val5 =>
                    let o6 ← lift (U64.checked_sub stake val5)
                    let r6 ←
                      core.option.Option.ok_or o6
                        XChainCoreError.ArithmeticOverflow
                    let cf6 ← core.result.Result.Insts.CoreOpsTry.branch r6
                    match cf6 with
                    | core.ops.control_flow.ControlFlow.Continue val6 =>
                      let (i, i1, i2, i3, i4) ←
                        match outcome with
                        | XOutcomeCore.HomogBothCorrect =>
                          ok (stake, 0#u64, 0#u64, 0#u64, tranche)
                        | XOutcomeCore.HomogP1Correct =>
                          do
                          let (i5, i6, i7) ←
                            if local_is_p1
                            then ok (val1, val3, val4)
                            else ok (0#u64, val5, val6)
                          ok (i5, i6, i7, 0#u64, tranche)
                        | XOutcomeCore.HomogP2Correct =>
                          do
                          let (i5, i6, i7) ←
                            if local_is_p1
                            then ok (0#u64, val5, val6)
                            else ok (val1, val3, val4)
                          ok (i5, i6, i7, 0#u64, tranche)
                        | XOutcomeCore.BothWrong =>
                          ok (0#u64, val5, val6, 0#u64, tranche)
                        | XOutcomeCore.HeteroP1Wins =>
                          do
                          let (i5, i6, i7) ←
                            if local_is_p1
                            then ok (val, 0#u64, 0#u64)
                            else ok (0#u64, stake, tranche)
                          ok (i5, 0#u64, 0#u64, i6, i7)
                        | XOutcomeCore.HeteroP2Wins =>
                          do
                          let (i5, i6, i7) ←
                            if local_is_p1
                            then ok (0#u64, stake, tranche)
                            else ok (val, 0#u64, 0#u64)
                          ok (i5, 0#u64, 0#u64, i6, i7)
                        | XOutcomeCore.TimeoutP1Wins =>
                          do
                          let (i5, i6, i7) ←
                            if local_is_p1
                            then ok (val, 0#u64, 0#u64)
                            else ok (0#u64, stake, tranche)
                          ok (i5, 0#u64, 0#u64, i6, i7)
                        | XOutcomeCore.TimeoutP2Wins =>
                          do
                          let (i5, i6, i7) ←
                            if local_is_p1
                            then ok (0#u64, stake, tranche)
                            else ok (val, 0#u64, 0#u64)
                          ok (i5, 0#u64, 0#u64, i6, i7)
                        | XOutcomeCore.TimeoutBothForfeit =>
                          ok (0#u64, val5, val6, 0#u64, tranche)
                      let o7 ← lift (U64.checked_add i i1)
                      let r7 ←
                        core.option.Option.ok_or o7
                          XChainCoreError.ArithmeticOverflow
                      let cf7 ← core.result.Result.Insts.CoreOpsTry.branch r7
                      match cf7 with
                      | core.ops.control_flow.ControlFlow.Continue val7 =>
                        let o8 ← lift (U64.checked_add val7 i2)
                        let r8 ←
                          core.option.Option.ok_or o8
                            XChainCoreError.ArithmeticOverflow
                        let cf8 ←
                          core.result.Result.Insts.CoreOpsTry.branch r8
                        match cf8 with
                        | core.ops.control_flow.ControlFlow.Continue val8 =>
                          let o9 ← lift (U64.checked_add val8 i3)
                          let r9 ←
                            core.option.Option.ok_or o9
                              XChainCoreError.ArithmeticOverflow
                          let cf9 ←
                            core.result.Result.Insts.CoreOpsTry.branch r9
                          match cf9 with
                          | core.ops.control_flow.ControlFlow.Continue val9 =>
                            let o10 ← lift (U64.checked_add val9 i4)
                            let r10 ←
                              core.option.Option.ok_or o10
                                XChainCoreError.ArithmeticOverflow
                            let cf10 ←
                              core.result.Result.Insts.CoreOpsTry.branch r10
                            match cf10 with
                            | core.ops.control_flow.ControlFlow.Continue val10
                              =>
                              if val10 != val
                              then
                                ok (core.result.Result.Err
                                  XChainCoreError.ArithmeticOverflow)
                              else
                                ok (core.result.Result.Ok
                                  {
                                    to_player := i,
                                    to_treasury := i1,
                                    to_prize := i2,
                                    to_pool_reimburse := i3,
                                    tranche_released := i4
                                  })
                            | core.ops.control_flow.ControlFlow.Break residual
                              =>
                              core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                                XLegSplitCore (core.convert.FromSame
                                XChainCoreError) residual
                          | core.ops.control_flow.ControlFlow.Break residual =>
                            core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                              XLegSplitCore (core.convert.FromSame
                              XChainCoreError) residual
                        | core.ops.control_flow.ControlFlow.Break residual =>
                          core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                            XLegSplitCore (core.convert.FromSame
                            XChainCoreError) residual
                      | core.ops.control_flow.ControlFlow.Break residual =>
                        core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                          XLegSplitCore (core.convert.FromSame XChainCoreError)
                          residual
                    | core.ops.control_flow.ControlFlow.Break residual =>
                      core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                        XLegSplitCore (core.convert.FromSame XChainCoreError)
                        residual
                  | core.ops.control_flow.ControlFlow.Break residual =>
                    core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                      XLegSplitCore (core.convert.FromSame XChainCoreError)
                      residual
                | core.ops.control_flow.ControlFlow.Break residual =>
                  core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                    XLegSplitCore (core.convert.FromSame XChainCoreError)
                    residual
              | core.ops.control_flow.ControlFlow.Break residual =>
                core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                  XLegSplitCore (core.convert.FromSame XChainCoreError)
                  residual
            | core.ops.control_flow.ControlFlow.Break residual =>
              core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                XLegSplitCore (core.convert.FromSame XChainCoreError) residual
          | core.ops.control_flow.ControlFlow.Break residual =>
            core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
              XLegSplitCore (core.convert.FromSame XChainCoreError) residual
        | core.ops.control_flow.ControlFlow.Break residual =>
          core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
            XLegSplitCore (core.convert.FromSame XChainCoreError) residual

/-- [xchain_core::route_xleg_prize_for_tournament]:
    Source: 'crates/xchain-core/src/lib.rs', lines 721:0-734:1
    Visibility: public -/
def route_xleg_prize_for_tournament
  (to_treasury : Std.U64) (to_prize : Std.U64) (tournament_finalized : Bool) :
  Result (core.result.Result (Std.U64 × Std.U64) XChainCoreError)
  := do
  if tournament_finalized
  then
    let o ← lift (U64.checked_add to_treasury to_prize)
    let r ← core.option.Option.ok_or o XChainCoreError.ArithmeticOverflow
    let cf ← core.result.Result.Insts.CoreOpsTry.branch r
    match cf with
    | core.ops.control_flow.ControlFlow.Continue val =>
      ok (core.result.Result.Ok (val, 0#u64))
    | core.ops.control_flow.ControlFlow.Break residual =>
      core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
        (Std.U64 × Std.U64) (core.convert.FromSame XChainCoreError) residual
  else ok (core.result.Result.Ok (to_treasury, to_prize))

/-- [xchain_core::CoreXPoolShortfall]
    Source: 'crates/xchain-core/src/lib.rs', lines 1140:0-1143:1
    Visibility: public -/
structure CoreXPoolShortfall where
  total_shortfall_lamports : Std.U64
  total_pending_shortfall_lamports : Std.U64

/-- [xchain_core::CoreXMatchShortfall]
    Source: 'crates/xchain-core/src/lib.rs', lines 1147:0-1150:1
    Visibility: public -/
structure CoreXMatchShortfall where
  pending_shortfall_lamports : Std.U64
  owed_shortfall_lamports : Std.U64

/-- [xchain_core::ClaimShortfallPlan]
    Source: 'crates/xchain-core/src/lib.rs', lines 1154:0-1159:1
    Visibility: public -/
structure ClaimShortfallPlan where
  pool : CoreXPool
  pool_shortfall : CoreXPoolShortfall
  match_shortfall : CoreXMatchShortfall
  paid_lamports : Std.U64

/-- [xchain_core::available_pool_free_for_lock]:
    Source: 'crates/xchain-core/src/lib.rs', lines 1179:0-1190:1
    Visibility: public -/
def available_pool_free_for_lock
  (pool : CoreXPool) (shortfall : CoreXPoolShortfall) (is_operator : Bool) :
  Result (core.result.Result Std.U64 XChainCoreError)
  := do
  if is_operator
  then
    let i ←
      lift (core.num.U64.saturating_sub pool.free_lamports
        shortfall.total_shortfall_lamports)
    ok (core.result.Result.Ok i)
  else
    if pool.free_lamports < shortfall.total_shortfall_lamports
    then ok (core.result.Result.Err XChainCoreError.PoolInsufficient)
    else
      let i ←
        lift (core.num.U64.saturating_sub pool.free_lamports
          shortfall.total_shortfall_lamports)
      ok (core.result.Result.Ok i)

/-- [xchain_core::plan_accrue_pending_shortfall]:
    Source: 'crates/xchain-core/src/lib.rs', lines 1194:0-1227:1
    Visibility: public -/
def plan_accrue_pending_shortfall
  (pool_shortfall : CoreXPoolShortfall) (signed_tranche : Std.U64)
  (locked_tranche : Std.U64) :
  Result (core.result.Result (CoreXPoolShortfall × CoreXMatchShortfall ×
    Std.U64) XChainCoreError)
  := do
  let o ← lift (U64.checked_sub signed_tranche locked_tranche)
  let r ← core.option.Option.ok_or o XChainCoreError.ArithmeticOverflow
  let cf ← core.result.Result.Insts.CoreOpsTry.branch r
  match cf with
  | core.ops.control_flow.ControlFlow.Continue val =>
    if val = 0#u64
    then
      ok (core.result.Result.Ok (pool_shortfall,
        { pending_shortfall_lamports := 0#u64, owed_shortfall_lamports := 0#u64
        }, 0#u64))
    else
      let o1 ←
        lift (U64.checked_add pool_shortfall.total_pending_shortfall_lamports
          val)
      let r1 ← core.option.Option.ok_or o1 XChainCoreError.ArithmeticOverflow
      let cf1 ← core.result.Result.Insts.CoreOpsTry.branch r1
      match cf1 with
      | core.ops.control_flow.ControlFlow.Continue val1 =>
        ok (core.result.Result.Ok
          ({ pool_shortfall with total_pending_shortfall_lamports := val1 },
          { pending_shortfall_lamports := val, owed_shortfall_lamports := 0#u64
          }, val))
      | core.ops.control_flow.ControlFlow.Break residual =>
        core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
          (CoreXPoolShortfall × CoreXMatchShortfall × Std.U64)
          (core.convert.FromSame XChainCoreError) residual
  | core.ops.control_flow.ControlFlow.Break residual =>
    core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
      (CoreXPoolShortfall × CoreXMatchShortfall × Std.U64)
      (core.convert.FromSame XChainCoreError) residual

/-- [xchain_core::plan_claim_xshortfall]:
    Source: 'crates/xchain-core/src/lib.rs', lines 1292:0-1344:1
    Visibility: public -/
def plan_claim_xshortfall
  (pool : CoreXPool) (pool_shortfall : CoreXPoolShortfall)
  (match_shortfall : CoreXMatchShortfall) (pool_lamports : Std.U64)
  (pool_rent_floor : Std.U64) (player_lamports : Std.U64)
  (min_player_post_balance : Std.U64) :
  Result (core.result.Result ClaimShortfallPlan XChainCoreError)
  := do
  if match_shortfall.owed_shortfall_lamports = 0#u64
  then ok (core.result.Result.Err XChainCoreError.NothingToClaim)
  else
    let spendable_lamports ←
      lift (core.num.U64.saturating_sub pool_lamports pool_rent_floor)
    let avail ←
      if pool.free_lamports < spendable_lamports
      then ok pool.free_lamports
      else ok spendable_lamports
    if avail = 0#u64
    then ok (core.result.Result.Err XChainCoreError.PoolInsufficient)
    else
      let pay ←
        if avail < match_shortfall.owed_shortfall_lamports
        then ok avail
        else ok match_shortfall.owed_shortfall_lamports
      let i ← lift (core.num.U64.saturating_add player_lamports pay)
      if i < min_player_post_balance
      then ok (core.result.Result.Err XChainCoreError.PoolInsufficient)
      else
        let o ← lift (U64.checked_sub pool.free_lamports pay)
        let r ← core.option.Option.ok_or o XChainCoreError.ArithmeticOverflow
        let cf ← core.result.Result.Insts.CoreOpsTry.branch r
        match cf with
        | core.ops.control_flow.ControlFlow.Continue val =>
          let o1 ←
            lift (U64.checked_sub match_shortfall.owed_shortfall_lamports pay)
          let r1 ←
            core.option.Option.ok_or o1 XChainCoreError.ArithmeticOverflow
          let cf1 ← core.result.Result.Insts.CoreOpsTry.branch r1
          match cf1 with
          | core.ops.control_flow.ControlFlow.Continue val1 =>
            let next_total_owed ←
              lift (core.num.U64.saturating_sub
                pool_shortfall.total_shortfall_lamports pay)
            ok (core.result.Result.Ok
              {
                pool := { pool with free_lamports := val },
                pool_shortfall :=
                  {
                    pool_shortfall
                      with
                      total_shortfall_lamports := next_total_owed
                  },
                match_shortfall :=
                  { match_shortfall with owed_shortfall_lamports := val1 },
                paid_lamports := pay
              })
          | core.ops.control_flow.ControlFlow.Break residual =>
            core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
              ClaimShortfallPlan (core.convert.FromSame XChainCoreError)
              residual
        | core.ops.control_flow.ControlFlow.Break residual =>
          core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
            ClaimShortfallPlan (core.convert.FromSame XChainCoreError) residual

/-- [xchain_core::plan_execute_settlement]:
    Source: 'crates/xchain-core/src/lib.rs', lines 1817:0-1897:1 -/
def plan_execute_settlement
  (next_match : CoreXMatch) (pool : CoreXPool) (outcome : XOutcomeCore)
  (treasury_split_bps : Std.U16) (tournament_finalized : Bool)
  (pool_lamports : Std.U64) (pool_rent_floor : Std.U64)
  (xmatch_lamports : Std.U64) (xmatch_rent_floor : Std.U64) :
  Result (core.result.Result SettleXMatchPlan XChainCoreError)
  := do
  let local_is_p1 ← flag_is_p1 next_match.flags
  let r ←
    compute_xleg_payoff outcome local_is_p1 next_match.stake_lamports
      next_match.tranche_lamports treasury_split_bps
  let cf ← core.result.Result.Insts.CoreOpsTry.branch r
  match cf with
  | core.ops.control_flow.ControlFlow.Continue val =>
    let o ←
      lift (U64.checked_sub pool.locked_lamports next_match.tranche_lamports)
    let r1 ← core.option.Option.ok_or o XChainCoreError.ArithmeticOverflow
    let cf1 ← core.result.Result.Insts.CoreOpsTry.branch r1
    match cf1 with
    | core.ops.control_flow.ControlFlow.Continue val1 =>
      let o1 ←
        lift (U64.checked_add val.tranche_released val.to_pool_reimburse)
      let r2 ← core.option.Option.ok_or o1 XChainCoreError.ArithmeticOverflow
      let cf2 ← core.result.Result.Insts.CoreOpsTry.branch r2
      match cf2 with
      | core.ops.control_flow.ControlFlow.Continue val2 =>
        let o2 ← lift (U64.checked_add pool.free_lamports val2)
        let r3 ←
          core.option.Option.ok_or o2 XChainCoreError.ArithmeticOverflow
        let cf3 ← core.result.Result.Insts.CoreOpsTry.branch r3
        match cf3 with
        | core.ops.control_flow.ControlFlow.Continue val3 =>
          let r4 ←
            route_xleg_prize_for_tournament val.to_treasury val.to_prize
              tournament_finalized
          let cf4 ← core.result.Result.Insts.CoreOpsTry.branch r4
          match cf4 with
          | core.ops.control_flow.ControlFlow.Continue val4 =>
            let (effective_to_treasury, effective_to_prize) := val4
            let o3 ←
              lift (U64.checked_sub next_match.tranche_lamports
                val.tranche_released)
            let r5 ←
              core.option.Option.ok_or o3 XChainCoreError.ArithmeticOverflow
            let cf5 ← core.result.Result.Insts.CoreOpsTry.branch r5
            match cf5 with
            | core.ops.control_flow.ControlFlow.Continue val5 =>
              let o4 ← lift (U64.checked_sub val.to_player val5)
              let r6 ←
                core.option.Option.ok_or o4 XChainCoreError.ArithmeticOverflow
              let cf6 ← core.result.Result.Insts.CoreOpsTry.branch r6
              match cf6 with
              | core.ops.control_flow.ControlFlow.Continue val6 =>
                let o5 ←
                  lift (U64.checked_add effective_to_treasury
                    val.to_pool_reimburse)
                let r7 ←
                  core.option.Option.ok_or o5
                    XChainCoreError.ArithmeticOverflow
                let cf7 ← core.result.Result.Insts.CoreOpsTry.branch r7
                match cf7 with
                | core.ops.control_flow.ControlFlow.Continue val7 =>
                  let o6 ← lift (U64.checked_add val7 effective_to_prize)
                  let r8 ←
                    core.option.Option.ok_or o6
                      XChainCoreError.ArithmeticOverflow
                  let cf8 ← core.result.Result.Insts.CoreOpsTry.branch r8
                  match cf8 with
                  | core.ops.control_flow.ControlFlow.Continue val8 =>
                    let o7 ← lift (U64.checked_add val8 val6)
                    let r9 ←
                      core.option.Option.ok_or o7
                        XChainCoreError.ArithmeticOverflow
                    let cf9 ← core.result.Result.Insts.CoreOpsTry.branch r9
                    match cf9 with
                    | core.ops.control_flow.ControlFlow.Continue val9 =>
                      if val9 != next_match.stake_lamports
                      then
                        ok (core.result.Result.Err
                          XChainCoreError.ArithmeticOverflow)
                      else
                        let i ←
                          lift (core.num.U64.saturating_sub pool_lamports val5)
                        if i < pool_rent_floor
                        then
                          ok (core.result.Result.Err
                            XChainCoreError.PoolInsufficient)
                        else
                          let i1 ←
                            lift (core.num.U64.saturating_sub xmatch_lamports
                              val9)
                          if i1 < xmatch_rent_floor
                          then
                            ok (core.result.Result.Err
                              XChainCoreError.InsufficientLamports)
                          else
                            let b ← outcome_local_won outcome local_is_p1
                            ok (core.result.Result.Ok
                              {
                                xmatch := next_match,
                                pool :=
                                  {
                                    pool
                                      with
                                      free_lamports := val3,
                                      locked_lamports := val1
                                  },
                                outcome,
                                split := val,
                                effective_to_treasury,
                                effective_to_prize,
                                tranche_consumed := val5,
                                from_match_to_player := val6,
                                from_match_total := val9,
                                local_player_won := b
                              })
                    | core.ops.control_flow.ControlFlow.Break residual =>
                      core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                        SettleXMatchPlan (core.convert.FromSame
                        XChainCoreError) residual
                  | core.ops.control_flow.ControlFlow.Break residual =>
                    core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                      SettleXMatchPlan (core.convert.FromSame XChainCoreError)
                      residual
                | core.ops.control_flow.ControlFlow.Break residual =>
                  core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                    SettleXMatchPlan (core.convert.FromSame XChainCoreError)
                    residual
              | core.ops.control_flow.ControlFlow.Break residual =>
                core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                  SettleXMatchPlan (core.convert.FromSame XChainCoreError)
                  residual
            | core.ops.control_flow.ControlFlow.Break residual =>
              core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                SettleXMatchPlan (core.convert.FromSame XChainCoreError)
                residual
          | core.ops.control_flow.ControlFlow.Break residual =>
            core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
              SettleXMatchPlan (core.convert.FromSame XChainCoreError) residual
        | core.ops.control_flow.ControlFlow.Break residual =>
          core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
            SettleXMatchPlan (core.convert.FromSame XChainCoreError) residual
      | core.ops.control_flow.ControlFlow.Break residual =>
        core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
          SettleXMatchPlan (core.convert.FromSame XChainCoreError) residual
    | core.ops.control_flow.ControlFlow.Break residual =>
      core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
        SettleXMatchPlan (core.convert.FromSame XChainCoreError) residual
  | core.ops.control_flow.ControlFlow.Break residual =>
    core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
      SettleXMatchPlan (core.convert.FromSame XChainCoreError) residual

end xchain_core

/-! ## Continuous-Time Stochastic FX Free-Option Model Coupled to `xchain_core` -/

/-- Standard normal cumulative distribution function `Φ(x) = P(Z ≤ x)` for `Z ~ N(0, 1)`,
    defined directly from Mathlib's `ProbabilityTheory.gaussianReal 0 1`. -/
noncomputable def stdNormalCDF (x : ℝ) : ℝ :=
  (ProbabilityTheory.gaussianReal 0 1).real (Set.Iic x)

/-- Bounded cross-chain FX exchange put payoff `g_K(x) = max(0, K - x) ∈ [0, K]`.
    When a cross-chain match pins Leg-B deliverable value `K` (bounded by `xchain_core`'s
    effective tranche and `FX_BAND_BPS` deviation band) against spot FX rate `x = X_t`,
    exercising the abandonment/selective-completion option yields `max(0, K - x)`. -/
noncomputable def fxPutPayoff (K x : ℝ) : ℝ :=
  max 0 (K - x)

/-- Black-Scholes-Merton `d₁` parameter for European FX put pricing. -/
noncomputable def bsD1 (x K r σ T : ℝ) : ℝ :=
  (Real.log (x / K) + (r + σ ^ 2 / 2) * T) / (σ * Real.sqrt T)

/-- Black-Scholes-Merton `d₂` parameter for European FX put pricing. -/
noncomputable def bsD2 (x K r σ T : ℝ) : ℝ :=
  bsD1 x K r σ T - σ * Real.sqrt T

/-- Exact Black-Scholes-Merton European FX put price:
    `V_Eur(x, K, r, σ, T) = K e^{-r T} Φ(-d₂) - x Φ(-d₁)`. -/
noncomputable def europeanPutPrice (x K r σ T : ℝ) : ℝ :=
  K * Real.exp (-r * T) * stdNormalCDF (-bsD2 x K r σ T) -
    x * stdNormalCDF (-bsD1 x K r σ T)

/-- McKean (1965) perpetual American put exponent `γ = 2 r / σ²`. -/
noncomputable def mckeanGamma (r σ : ℝ) : ℝ :=
  2 * r / σ ^ 2

/-- McKean (1965) perpetual American put free boundary `b_∞ = (γ / (1 + γ)) K`. -/
noncomputable def mckeanBoundary (K r σ : ℝ) : ℝ :=
  (mckeanGamma r σ / (1 + mckeanGamma r σ)) * K

/-- Exact McKean (1965) perpetual American FX put value function. -/
noncomputable def perpetualPutPrice (x K r σ : ℝ) : ℝ :=
  let bInf := mckeanBoundary K r σ
  if x ≤ bInf then K - x
  else (K - bInf) * (x / bInf) ^ (-mckeanGamma r σ)

/-- A standard continuous `ℱ`-Brownian motion `(Ω, mΩ, P, ℱ, B)` (Karatzas-Shreve Def. 2.5.1),
    grounded directly in Mathlib's `ProbabilityTheory.IsBrownianReal` and
    `MeasureTheory.Filtration`. Every sample path is continuous with `B 0 ω = 0`
    (satisfied on canonical Wiener space `C₀(NNReal, ℝ)`), `B` is adapted to `ℱ`,
    and future increments `(B (s + u) - B s)_{u ≥ 0}` are independent of `ℱ s`. -/
structure IsFiltrationBrownian {Ω : Type} {mΩ : MeasurableSpace Ω}
    (B : NNReal → Ω → ℝ) (ℱ : MeasureTheory.Filtration NNReal mΩ)
    (P : MeasureTheory.Measure Ω) : Prop where
  isProb : MeasureTheory.IsProbabilityMeasure P
  isBrownian : ProbabilityTheory.IsBrownianReal B P
  continuous_paths : ∀ ω, Continuous (fun t : NNReal => B t ω)
  zero_init : ∀ ω, B 0 ω = 0
  adapted : ∀ t : NNReal, @Measurable Ω ℝ (ℱ t) inferInstance (B t)
  indep_future : ∀ s : NNReal,
    ProbabilityTheory.Indep
      (MeasurableSpace.comap (fun ω (u : NNReal) => B (s + u) ω - B s ω) inferInstance)
      (ℱ s) P

/-- Risk-neutral geometric Brownian motion FX spot process with carry rate `r` and volatility `σ`:
    `X_t(ω) = x * exp((r - σ²/2) t + σ B_t(ω))`. -/
noncomputable def gbmFX {Ω : Type} (x r σ : ℝ) (B : NNReal → Ω → ℝ) (t : NNReal) (ω : Ω) : ℝ :=
  x * Real.exp ((r - σ ^ 2 / 2) * (t : ℝ) + σ * B t ω)

/-- Discounted stopped FX free-option payoff at a stopping time `τ : Ω → WithTop NNReal`:
    `e^{-r τ(ω)} max(0, K - X_{τ(ω)}(ω))`. -/
noncomputable def discountedStoppedPayoff {Ω : Type} (K r : ℝ) (X : NNReal → Ω → ℝ)
    (τ : Ω → WithTop NNReal) (ω : Ω) : ℝ :=
  Real.exp (-r * ((τ ω).untopA : ℝ)) * fxPutPayoff K (X (τ ω).untopA ω)

/-- Continuous-time first hitting time of the moving free boundary `x ≤ b(t)` up to horizon `T`:
    `τ*(ω) = inf ({t ∈ [0, T] | X_t(ω) ≤ b(t)} ∪ {T})`. -/
noncomputable def hittingBoundaryTime {Ω : Type} (X : NNReal → Ω → ℝ)
    (b : ℝ → ℝ) (T : NNReal) : Ω → WithTop NNReal :=
  fun ω => ↑(sInf ({t : NNReal | t ≤ T ∧ X t ω ≤ b (t : ℝ)} ∪ {T}))

/-- Classical finite-horizon American FX put parabolic free-boundary variational inequality
    (McKean 1965 / Van Moerbeke 1976 / Bensoussan-Lions 1982 / Jacka 1991 / Peskir 2005):
    - `b : ℝ → ℝ` is continuous and strictly increasing on `[0, T]`, lies strictly in
      `(b_∞, K)` on `[0, T)`, and satisfies `b(T) = K`;
    - `V : ℝ → ℝ → ℝ` is jointly continuous on `(0, ∞) × [0, T]`, bounded above by `K`
      (eliminating Tychonoff non-uniqueness), equals `fxPutPayoff K x` at `t = T`,
      dominates `fxPutPayoff K x` everywhere, equals `K - x` in the stopping region
      `0 < x ≤ b(t)` and is strictly greater than `fxPutPayoff K x` in the continuation
      region `x > b(t), t < T`;
    - `V(·, t)` is `C¹` across the free boundary with exact smooth pasting
      `∂_x V(b(t), t) = -1` for every `t ∈ [0, T)`;
    - `V` solves the backward Black-Scholes parabolic PDE
      `∂_t V + r x ∂_x V + (1/2) σ² x² ∂_{xx} V - r V = 0`
      at every interior point `(x, t)` of the continuation region `x > b(t), 0 < t < T`. -/
def IsAmericanPutFreeBoundarySolution (K r σ T : ℝ)
    (V : ℝ → ℝ → ℝ) (b : ℝ → ℝ) : Prop :=
  ContinuousOn b (Set.Icc 0 T) ∧
  StrictMonoOn b (Set.Icc 0 T) ∧
  (∀ t ∈ Set.Ico 0 T, mckeanBoundary K r σ < b t ∧ b t < K) ∧
  b T = K ∧
  ContinuousOn (Function.uncurry V) (Set.Ioi 0 ×ˢ Set.Icc 0 T) ∧
  (∀ x > 0, V x T = fxPutPayoff K x) ∧
  (∀ x > 0, ∀ t ∈ Set.Icc 0 T, fxPutPayoff K x ≤ V x t ∧ V x t ≤ K) ∧
  (∀ t ∈ Set.Icc 0 T, ∀ x, 0 < x → x ≤ b t → V x t = K - x) ∧
  (∀ t ∈ Set.Ico 0 T, ∀ x, b t < x → fxPutPayoff K x < V x t) ∧
  (∀ t ∈ Set.Ico 0 T,
    DifferentiableOn ℝ (fun x => V x t) (Set.Ioi 0) ∧
    ContinuousOn (deriv (fun x => V x t)) (Set.Ioi 0) ∧
    deriv (fun x => V x t) (b t) = -1) ∧
  (∀ t ∈ Set.Ioo 0 T, ∀ x, b t < x →
    DifferentiableAt ℝ (fun s => V x s) t ∧
    DifferentiableAt ℝ (fun y => V y t) x ∧
    DifferentiableAt ℝ (deriv (fun y => V y t)) x ∧
    deriv (fun s => V x s) t +
      r * x * deriv (fun y => V y t) x +
      (1 / 2) * σ ^ 2 * x ^ 2 * deriv (deriv (fun y => V y t)) x -
      r * V x t = 0)

/-- Exact FX-band-adjusted strike derived from `xchain_core`'s locked tranche and
    `FX_BAND_BPS = 300` (`BPS_DENOMINATOR = 10_000`): `K = tranche * (1 - 300 / 10000)`. -/
noncomputable def xchainAdjustedStrike (tranche : Std.U64) : ℝ :=
  (tranche.val : ℝ) * (1 - (xchain_core.FX_BAND_BPS.val : ℝ) / (xchain_core.BPS_DENOMINATOR.val : ℝ))

/-- **Conjecture 2 (Genuine Frontier Test): Continuous-Time Stochastic FX Free-Option
    Dominance & Finite-Horizon American Exchange-Option Free-Boundary Theorem Coupled to
    Aeneas-Extracted `xchain_core`.**

    1. **Exact Aeneas `xchain_core` Settlement, Quote-Freshness & Shortfall Bridge:**
       - `check_quote_freshness` succeeds on non-negative anchors iff
         `anchor_time ≤ quote_timestamp + quote_max_age_secs`;
       - `plan_execute_settlement` preserves exact lamport conservation, maps `HeteroP1Wins`
         (for P1) to exact net gain `to_player - stake = tranche`, maps `HomogBothCorrect`
         to net gain `0`, and on `BothWrong` forfeit yields exact treasury hurdle
         `to_treasury = ⌊stake * β / 10000⌋` strictly inside `(0, xchainAdjustedStrike tranche)`
         whenever `10000 ≤ stake ≤ tranche`;
       - `plan_claim_xshortfall` bounds shortfall payout by
         `min(pool.free_lamports, pool_lamports - pool_rent_floor, owed_shortfall_lamports)`.
    2. **Exact Black-Scholes-Merton European FX Put Identity & McKean Perpetual Solution:**
       - Terminal discounted payoff is integrable and its expectation equals `europeanPutPrice`
         on every `IsFiltrationBrownian` space;
       - `perpetualPutPrice` is `C¹` on `(0, ∞)` with smooth pasting `-1` at `mckeanBoundary`,
         dominates `fxPutPayoff`, and solves the stationary Black-Scholes ODE on `(b_∞, ∞)`.
    3. **Continuous-Time Finite-Horizon American Free-Boundary Existence, Uniqueness,
       Optimal-Stopping Equivalence & Strict Early-Exercise Sandwich:**
       - For every `K > 0, r > 0, σ > 0, T > 0`, there exists a unique `(V, b)` solving
         `IsAmericanPutFreeBoundarySolution K r σ T V b`;
       - Strictly dominates European value everywhere (`europeanPutPrice < V x 0`) and is
         bounded by McKean perpetual value (`V x 0 ≤ perpetualPutPrice`, strictly `<` for
         `x > mckeanBoundary`);
       - On every `IsFiltrationBrownian` space and every `x > 0`, every bounded `ℱ`-stopping
         time `τ ≤ T` has integrable discounted stopped payoff with expectation `≤ V x 0`, and
         the continuous-time free-boundary hitting time `τ* = hittingBoundaryTime (gbmFX x r σ B) b T`
         is an `ℱ`-stopping time achieving exact integrable equality `∫ discountedStoppedPayoff = V x 0`.
    4. **Sharp `xchain_core` Critical Volatility Dominance Threshold & European-Blindness Gap:**
       - For every valid `xchain_core` settlement configuration (`10000 ≤ stake ≤ tranche`,
         `compute_xleg_payoff BothWrong true stake tranche β = ok (Ok split)`), initial spot
         `X₀ ≥ xchainAdjustedStrike tranche`, carry `r > 0`, and exposure horizon `T > 0`,
         there exists a unique critical volatility `σ* > 0` separating strict sub-threshold
         free-option dominance (`V X₀ 0 < F` for `0 < σ < σ*`, defeating every stopping time)
         from super-threshold strategic extraction (`F < V X₀ 0` for `σ > σ*`, attained by `τ*`),
         together with a non-empty volatility band `(σ*, σ_hi)` where naïve European pricing
         falsely certifies safety (`europeanPutPrice < F`) while adaptive American stopping
         strictly extracts profit (`F < V X₀ 0`). -/
def statementProp : Prop :=
  -- Part 1: Exact Aeneas `xchain_core` Quote-Freshness, Settlement Payoff & Shortfall Bridge
  (∀ (quote_ts : Std.U64) (max_age : Std.U32) (anchor : Std.I64),
    0 ≤ anchor.val →
    xchain_core.check_quote_freshness quote_ts max_age anchor =
      ok (core.result.Result.Ok ()) →
    anchor.val ≤ (quote_ts.val : Int) + (max_age.val : Int)) ∧
  (∀ (m : xchain_core.CoreXMatch) (pool : xchain_core.CoreXPool)
     (outcome : xchain_core.XOutcomeCore) (β : Std.U16) (fin : Bool)
     (pool_l pool_rf xm_l xm_rf : Std.U64) (plan : xchain_core.SettleXMatchPlan),
    xchain_core.plan_execute_settlement m pool outcome β fin pool_l pool_rf xm_l xm_rf =
      ok (core.result.Result.Ok plan) →
    plan.split.to_player.val + plan.split.to_treasury.val + plan.split.to_prize.val +
      plan.split.to_pool_reimburse.val + plan.split.tranche_released.val =
      m.stake_lamports.val + m.tranche_lamports.val ∧
    (outcome = xchain_core.XOutcomeCore.HeteroP1Wins → m.flags = xchain_core.PLAYER_IS_P1_MASK →
      plan.split.to_player.val = m.stake_lamports.val + m.tranche_lamports.val) ∧
    (outcome = xchain_core.XOutcomeCore.HomogBothCorrect →
      plan.split.to_player.val = m.stake_lamports.val) ∧
    (outcome = xchain_core.XOutcomeCore.BothWrong →
      10000 ≤ m.stake_lamports.val → m.stake_lamports.val ≤ m.tranche_lamports.val →
      0 < (plan.split.to_treasury.val : ℝ) ∧
        (plan.split.to_treasury.val : ℝ) < xchainAdjustedStrike m.tranche_lamports)) ∧
  (∀ (pool : xchain_core.CoreXPool) (psf : xchain_core.CoreXPoolShortfall)
     (msf : xchain_core.CoreXMatchShortfall) (pool_l pool_rf pl_l min_pb : Std.U64)
     (plan : xchain_core.ClaimShortfallPlan),
    xchain_core.plan_claim_xshortfall pool psf msf pool_l pool_rf pl_l min_pb =
      ok (core.result.Result.Ok plan) →
    0 < plan.paid_lamports.val ∧
    plan.paid_lamports.val ≤ pool.free_lamports.val ∧
    plan.paid_lamports.val ≤ pool_l.val - pool_rf.val ∧
    plan.paid_lamports.val ≤ msf.owed_shortfall_lamports.val ∧
    plan.match_shortfall.owed_shortfall_lamports.val + plan.paid_lamports.val =
      msf.owed_shortfall_lamports.val) ∧
  -- Part 2: Exact Black-Scholes-Merton European Put Identity & McKean Perpetual Smooth Pasting
  (∀ (Ω : Type) [mΩ : MeasurableSpace Ω] (P : MeasureTheory.Measure Ω)
     (ℱ : MeasureTheory.Filtration NNReal mΩ) (B : NNReal → Ω → ℝ),
    IsFiltrationBrownian B ℱ P →
    ∀ (x K r σ : ℝ) (T : NNReal),
      0 < x → 0 < K → 0 < r → 0 < σ → 0 < (T : ℝ) →
      MeasureTheory.Integrable
        (discountedStoppedPayoff K r (gbmFX x r σ B) (fun _ => (T : WithTop NNReal))) P ∧
      MeasureTheory.integral P
        (discountedStoppedPayoff K r (gbmFX x r σ B) (fun _ => (T : WithTop NNReal))) =
        europeanPutPrice x K r σ (T : ℝ)) ∧
  (∀ (K r σ : ℝ), 0 < K → 0 < r → 0 < σ →
    0 < mckeanBoundary K r σ ∧ mckeanBoundary K r σ < K ∧
    DifferentiableOn ℝ (fun x => perpetualPutPrice x K r σ) (Set.Ioi 0) ∧
    ContinuousOn (deriv (fun x => perpetualPutPrice x K r σ)) (Set.Ioi 0) ∧
    deriv (fun x => perpetualPutPrice x K r σ) (mckeanBoundary K r σ) = -1 ∧
    (∀ x > 0, fxPutPayoff K x ≤ perpetualPutPrice x K r σ ∧ perpetualPutPrice x K r σ ≤ K) ∧
    (∀ x, mckeanBoundary K r σ < x →
      r * x * deriv (fun y => perpetualPutPrice y K r σ) x +
        (1 / 2) * σ ^ 2 * x ^ 2 * deriv (deriv (fun y => perpetualPutPrice y K r σ)) x -
        r * perpetualPutPrice x K r σ = 0)) ∧
  -- Part 3: Continuous-Time Finite-Horizon American Free-Boundary Existence, Uniqueness & Optimal Stopping
  (∀ (K r σ : ℝ) (T : NNReal), 0 < K → 0 < r → 0 < σ → 0 < (T : ℝ) →
    ∃ (V : ℝ → ℝ → ℝ) (b : ℝ → ℝ),
      IsAmericanPutFreeBoundarySolution K r σ (T : ℝ) V b ∧
      (∀ (V' : ℝ → ℝ → ℝ) (b' : ℝ → ℝ),
        IsAmericanPutFreeBoundarySolution K r σ (T : ℝ) V' b' →
        (∀ x > 0, ∀ t ∈ Set.Icc 0 (T : ℝ), V' x t = V x t) ∧
        (∀ t ∈ Set.Icc 0 (T : ℝ), b' t = b t)) ∧
      (∀ x > 0, europeanPutPrice x K r σ (T : ℝ) < V x 0 ∧
        V x 0 ≤ perpetualPutPrice x K r σ) ∧
      (∀ x, mckeanBoundary K r σ < x → V x 0 < perpetualPutPrice x K r σ) ∧
      (∀ (Ω : Type) [mΩ : MeasurableSpace Ω] (P : MeasureTheory.Measure Ω)
         (ℱ : MeasureTheory.Filtration NNReal mΩ) (B : NNReal → Ω → ℝ),
        IsFiltrationBrownian B ℱ P →
        ∀ x > 0,
          (∀ τ : Ω → WithTop NNReal,
            MeasureTheory.IsStoppingTime ℱ τ →
            (∀ ω, τ ω ≤ (T : WithTop NNReal)) →
            MeasureTheory.Integrable (discountedStoppedPayoff K r (gbmFX x r σ B) τ) P ∧
            MeasureTheory.integral P (discountedStoppedPayoff K r (gbmFX x r σ B) τ) ≤ V x 0) ∧
          MeasureTheory.IsStoppingTime ℱ (hittingBoundaryTime (gbmFX x r σ B) b T) ∧
          (∀ ω, hittingBoundaryTime (gbmFX x r σ B) b T ω ≤ (T : WithTop NNReal)) ∧
          MeasureTheory.Integrable
            (discountedStoppedPayoff K r (gbmFX x r σ B) (hittingBoundaryTime (gbmFX x r σ B) b T)) P ∧
          MeasureTheory.integral P
            (discountedStoppedPayoff K r (gbmFX x r σ B) (hittingBoundaryTime (gbmFX x r σ B) b T)) =
            V x 0)) ∧
  -- Part 4: Sharp `xchain_core` Critical Volatility Threshold & European-Blindness Arbitrage Band
  (∀ (stake tranche : Std.U64) (β : Std.U16) (split : xchain_core.XLegSplitCore),
    10000 ≤ stake.val → stake.val ≤ tranche.val →
    xchain_core.compute_xleg_payoff xchain_core.XOutcomeCore.BothWrong true stake tranche β =
      ok (core.result.Result.Ok split) →
    ∀ (X₀ r : ℝ) (T : NNReal),
      xchainAdjustedStrike tranche ≤ X₀ → 0 < r → 0 < (T : ℝ) →
      ∃! σ_crit : ℝ, 0 < σ_crit ∧
        (∀ σ, 0 < σ → σ < σ_crit →
          ∀ V b, IsAmericanPutFreeBoundarySolution (xchainAdjustedStrike tranche) r σ (T : ℝ) V b →
            V X₀ 0 < (split.to_treasury.val : ℝ)) ∧
        (∀ σ, σ_crit < σ →
          ∀ V b, IsAmericanPutFreeBoundarySolution (xchainAdjustedStrike tranche) r σ (T : ℝ) V b →
            (split.to_treasury.val : ℝ) < V X₀ 0) ∧
        (∃ σ_hi : ℝ, σ_crit < σ_hi ∧
          ∀ σ, σ_crit < σ → σ < σ_hi →
            ∀ V b, IsAmericanPutFreeBoundarySolution (xchainAdjustedStrike tranche) r σ (T : ℝ) V b →
              europeanPutPrice X₀ (xchainAdjustedStrike tranche) r σ (T : ℝ) <
                (split.to_treasury.val : ℝ) ∧
              (split.to_treasury.val : ℝ) < V X₀ 0))

/-!
## Machine-Checked Non-Vacuity Witness for `aeneas-xchain-fx-free-option-american-pde.lean`

Verifies every domain and coupling component of `statementProp` in Policy v7
(`leanprover/lean4:v4.36.0` + Aeneas + Mathlib, zero `sorry`, zero custom axioms,
zero `native_decide`, zero `set_option`):
1. `xchain_core.check_quote_freshness`: concrete fresh acceptance, exact boundary acceptance,
   and stale-quote rejection (`XChainCoreError.StaleQuote`);
2. `xchain_core.plan_execute_settlement`: concrete `HeteroP1Wins`, `HomogBothCorrect`, and
   `BothWrong` settlements over verbatim Aeneas MIR with exact lamport conservation and strict
   treasury hurdle `0 < to_treasury < xchainAdjustedStrike tranche`;
3. `xchain_core.plan_claim_xshortfall`: concrete shortfall payout clamping and exact debt decrement;
4. `mckeanBoundary` & `perpetualPutPrice`: full smooth-pasting theorem (Part 2b) plus concrete
   evaluation at `K = xchainAdjustedStrike 1000000#u64 = 970000`;
5. `IsFiltrationBrownian`: constructive Lévy-Ciesielski existence witness
   `∃ Ω mΩ P ℱ B, IsFiltrationBrownian B ℱ P` directly in Mathlib `v4.36.0`
   (Haar/Schauder dyadic covariance telescoping + Borel-Cantelli + Weierstrass uniform
   convergence + `Measure.ext_of_charFunDual` + `IsPreBrownianReal.indepFun_shift`);
6. `stdNormalCDF`, `bsD1`, `bsD2`, `europeanPutPrice`: concrete non-vacuity (`stdNormalCDF 0 = 1 / 2`,
   `bsD1 1 1 (1/2) 1 1 = 1`, `bsD2 1 1 (1/2) 1 1 = 0`);
7. SpecGuard Check #4 triviality probe verifying `simp` cannot close `statementProp` or `¬ statementProp`.
-/

namespace NonVacuousWitnessConj2

open Aeneas Aeneas.Std Result ControlFlow Error
open MeasureTheory ProbabilityTheory Filter
open scoped NNReal ENNReal Topology

/-! ### 1. Aeneas Scalar Evaluation Helpers & `xchain_core` Concrete Witnesses -/

private theorem uscalar_checked_sub_eval {ty} (x y : UScalar ty) :
    core.num.checked_sub_UScalar x y = if y.val ≤ x.val then some ⟨x.bv - y.bv⟩ else none := by
  have hs := core.num.checked_sub_UScalar_bv_spec x y
  cases hcs : core.num.checked_sub_UScalar x y with
  | none => rw [hcs] at hs; split_ifs <;> [omega; rfl]
  | some w => rw [hcs] at hs; split_ifs <;> [(cases w; simp_all); omega]

private theorem uscalar_checked_add_eval {ty} (x y : UScalar ty) :
    core.num.checked_add_UScalar x y =
      if x.val + y.val < 2 ^ ty.numBits then some ⟨x.bv + y.bv⟩ else none := by
  have hs := core.num.checked_add_UScalar_bv_spec x y
  have hmax : UScalar.max ty = 2 ^ ty.numBits - 1 := by simp [UScalar.max]
  have hpos : 0 < 2 ^ ty.numBits := Nat.two_pow_pos _
  cases hca : core.num.checked_add_UScalar x y with
  | none => rw [hca, hmax] at hs; split_ifs <;> [omega; rfl]
  | some w => rw [hca, hmax] at hs; split_ifs <;> [(cases w; simp_all); omega]

private theorem uscalar_checked_mul_eval {ty} (x y : UScalar ty) :
    core.num.checked_mul_UScalar x y =
      if x.val * y.val < 2 ^ ty.numBits then some ⟨x.bv * y.bv⟩ else none := by
  have hs := core.num.checked_mul_UScalar_bv_spec x y
  have hmax : UScalar.max ty = 2 ^ ty.numBits - 1 := by simp [UScalar.max]
  have hpos : 0 < 2 ^ ty.numBits := Nat.two_pow_pos _
  cases hcm : core.num.checked_mul_UScalar x y with
  | none => rw [hcm, hmax] at hs; split_ifs <;> [omega; rfl]
  | some w => rw [hcm, hmax] at hs; split_ifs <;> [(cases w; simp_all); omega]

private theorem uscalar_checked_div_eval {ty} (x y : UScalar ty) :
    core.num.checked_div_UScalar x y = if y.val ≠ 0 then some ⟨x.bv / y.bv⟩ else none := by
  have hs := core.num.checked_div_UScalar_bv_spec x y
  cases hcd : core.num.checked_div_UScalar x y with
  | none => rw [hcd] at hs; split_ifs <;> [omega; rfl]
  | some w => rw [hcd] at hs; split_ifs <;> [(cases w; simp_all); omega]

private theorem md_500k :
    xchain_core.mul_div_u64 (500000#64#uscalar) (5000#64#uscalar) 10000#u64 =
      ok (some 250000#u64) := by
  simp only [xchain_core.mul_div_u64, U128.checked_mul, U128.checked_div,
    uscalar_checked_mul_eval, uscalar_checked_div_eval,
    xchain_core.core.option.Option.Insts.CoreOpsTry_traitTry.branch,
    xchain_core.core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual,
    UScalar.cast, lift]
  simp +decide

private theorem md_1m :
    xchain_core.mul_div_u64 1000000#u64 (5000#64#uscalar) 10000#u64 =
      ok (some 500000#u64) := by
  simp only [xchain_core.mul_div_u64, U128.checked_mul, U128.checked_div,
    uscalar_checked_mul_eval, uscalar_checked_div_eval,
    xchain_core.core.option.Option.Insts.CoreOpsTry_traitTry.branch,
    xchain_core.core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual,
    UScalar.cast, lift]
  simp +decide

/-- Concrete `xchain_core.check_quote_freshness` witness: fresh acceptance, boundary equality,
    and stale rejection. -/
theorem witness_check_quote_freshness :
    xchain_core.check_quote_freshness 1000#u64 300#u32 1200#i64 = ok (core.result.Result.Ok ()) ∧
    xchain_core.check_quote_freshness 1000#u64 300#u32 1300#i64 = ok (core.result.Result.Ok ()) ∧
    xchain_core.check_quote_freshness 1000#u64 300#u32 1301#i64 =
      ok (core.result.Result.Err xchain_core.XChainCoreError.StaleQuote) := by
  refine ⟨?_, ?_, ?_⟩ <;>
    (simp only [xchain_core.check_quote_freshness, U128.checked_add, uscalar_checked_add_eval,
      core.option.Option.ok_or, core.result.Result.Insts.CoreOpsTry.branch,
      core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual,
      UScalar.cast, IScalar.hcast, lift];
     simp +decide)

private abbrev sampleMatch : xchain_core.CoreXMatch :=
  { flags := 1#u8
    stake_lamports := 1000000#u64
    tranche_lamports := 1000000#u64
    fund_deadline := 200#i64
    match_deadline := 500#i64
    locked_at := 150#i64
    claim_window_end := 600#i64
    claim_window_secs := 100#u32
    best_step_count := 0#u8
    best_outcome_kind := 0#u8
    local_equivocated := false
    counter_equivocated := false
    status := .Locked }

private abbrev samplePool : xchain_core.CoreXPool :=
  { free_lamports := 5000000#u64
    locked_lamports := 1000000#u64
    max_tranche_lamports := 10000000#u64
    max_claim_window_secs := 300#u32
    skew_margin_secs := 30#u32 }

private abbrev planHeteroP1 : xchain_core.SettleXMatchPlan :=
  { xmatch := sampleMatch
    pool := { samplePool with free_lamports := 5000000#u64, locked_lamports := 0#u64 }
    outcome := .HeteroP1Wins
    split :=
      { to_player := 2000000#u64
        to_treasury := 0#u64
        to_prize := 0#u64
        to_pool_reimburse := 0#u64
        tranche_released := 0#u64 }
    effective_to_treasury := 0#u64
    effective_to_prize := 0#u64
    tranche_consumed := 1000000#u64
    from_match_to_player := 1000000#u64
    from_match_total := 1000000#u64
    local_player_won := true }

private abbrev planHomogBoth : xchain_core.SettleXMatchPlan :=
  { xmatch := sampleMatch
    pool := { samplePool with free_lamports := 6000000#u64, locked_lamports := 0#u64 }
    outcome := .HomogBothCorrect
    split :=
      { to_player := 1000000#u64
        to_treasury := 0#u64
        to_prize := 0#u64
        to_pool_reimburse := 0#u64
        tranche_released := 1000000#u64 }
    effective_to_treasury := 0#u64
    effective_to_prize := 0#u64
    tranche_consumed := 0#u64
    from_match_to_player := 1000000#u64
    from_match_total := 1000000#u64
    local_player_won := true }

private abbrev planBothWrong : xchain_core.SettleXMatchPlan :=
  { xmatch := sampleMatch
    pool := { samplePool with free_lamports := 6000000#u64, locked_lamports := 0#u64 }
    outcome := .BothWrong
    split :=
      { to_player := 0#u64
        to_treasury := 500000#u64
        to_prize := 500000#u64
        to_pool_reimburse := 0#u64
        tranche_released := 1000000#u64 }
    effective_to_treasury := 500000#u64
    effective_to_prize := 500000#u64
    tranche_consumed := 0#u64
    from_match_to_player := 0#u64
    from_match_total := 1000000#u64
    local_player_won := false }

private theorem xchainAdjustedStrike_1m :
    xchainAdjustedStrike 1000000#u64 = (970000 : ℝ) := by
  unfold xchainAdjustedStrike xchain_core.FX_BAND_BPS xchain_core.BPS_DENOMINATOR
  norm_num

private theorem cxp_hetero :
    xchain_core.compute_xleg_payoff .HeteroP1Wins true 1000000#u64 1000000#u64 5000#u16 =
      ok (core.result.Result.Ok planHeteroP1.split) := by
  simp only [xchain_core.compute_xleg_payoff, xchain_core.BPS_DENOMINATOR,
    xchain_core.MIN_TREASURY_SPLIT_BPS, xchain_core.MAX_TREASURY_SPLIT_BPS,
    core.option.Option.ok_or, core.result.Result.Insts.CoreOpsTry.branch,
    core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual,
    U64.checked_add, U64.checked_sub, U64.checked_div,
    uscalar_checked_add_eval, uscalar_checked_sub_eval, uscalar_checked_div_eval,
    UScalar.cast, lift]
  simp +decide [md_500k, md_1m]

private theorem cxp_homog :
    xchain_core.compute_xleg_payoff .HomogBothCorrect true 1000000#u64 1000000#u64 5000#u16 =
      ok (core.result.Result.Ok planHomogBoth.split) := by
  simp only [xchain_core.compute_xleg_payoff, xchain_core.BPS_DENOMINATOR,
    xchain_core.MIN_TREASURY_SPLIT_BPS, xchain_core.MAX_TREASURY_SPLIT_BPS,
    core.option.Option.ok_or, core.result.Result.Insts.CoreOpsTry.branch,
    core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual,
    U64.checked_add, U64.checked_sub, U64.checked_div,
    uscalar_checked_add_eval, uscalar_checked_sub_eval, uscalar_checked_div_eval,
    UScalar.cast, lift]
  simp +decide [md_500k, md_1m]

private theorem cxp_both_wrong :
    xchain_core.compute_xleg_payoff .BothWrong true 1000000#u64 1000000#u64 5000#u16 =
      ok (core.result.Result.Ok planBothWrong.split) := by
  simp only [xchain_core.compute_xleg_payoff, xchain_core.BPS_DENOMINATOR,
    xchain_core.MIN_TREASURY_SPLIT_BPS, xchain_core.MAX_TREASURY_SPLIT_BPS,
    core.option.Option.ok_or, core.result.Result.Insts.CoreOpsTry.branch,
    core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual,
    U64.checked_add, U64.checked_sub, U64.checked_div,
    uscalar_checked_add_eval, uscalar_checked_sub_eval, uscalar_checked_div_eval,
    UScalar.cast, lift]
  simp +decide [md_500k, md_1m]

private theorem flag_p1_1 : xchain_core.flag_is_p1 1#u8 = ok true := by
  simp only [xchain_core.flag_is_p1, xchain_core.PLAYER_IS_P1_MASK, lift]
  simp +decide

/-- Concrete `xchain_core.plan_execute_settlement` witness on `HeteroP1Wins`,
    `HomogBothCorrect`, and `BothWrong` with strict treasury hurdle
    `0 < to_treasury < xchainAdjustedStrike tranche`. -/
theorem witness_plan_execute_settlement :
    xchain_core.plan_execute_settlement sampleMatch samplePool .HeteroP1Wins 5000#u16 false
      50000000#u64 1000000#u64 50000000#u64 1000000#u64 =
      ok (core.result.Result.Ok planHeteroP1) ∧
    xchain_core.plan_execute_settlement sampleMatch samplePool .HomogBothCorrect 5000#u16 false
      50000000#u64 1000000#u64 50000000#u64 1000000#u64 =
      ok (core.result.Result.Ok planHomogBoth) ∧
    xchain_core.plan_execute_settlement sampleMatch samplePool .BothWrong 5000#u16 false
      50000000#u64 1000000#u64 50000000#u64 1000000#u64 =
      ok (core.result.Result.Ok planBothWrong) ∧
    (0 < (planBothWrong.split.to_treasury.val : ℝ) ∧
      (planBothWrong.split.to_treasury.val : ℝ) <
        xchainAdjustedStrike sampleMatch.tranche_lamports) := by
  refine ⟨?_, ?_, ?_, ?_⟩
  · simp only [xchain_core.plan_execute_settlement, flag_p1_1, bind_ok, cxp_hetero,
      xchain_core.route_xleg_prize_for_tournament, xchain_core.outcome_local_won,
      core.option.Option.ok_or, core.result.Result.Insts.CoreOpsTry.branch,
      core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual,
      core.num.U64.saturating_sub, U64.checked_add, U64.checked_sub,
      uscalar_checked_add_eval, uscalar_checked_sub_eval,
      UScalar.saturating_sub, lift]
    simp +decide
  · simp only [xchain_core.plan_execute_settlement, flag_p1_1, bind_ok, cxp_homog,
      xchain_core.route_xleg_prize_for_tournament, xchain_core.outcome_local_won,
      core.option.Option.ok_or, core.result.Result.Insts.CoreOpsTry.branch,
      core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual,
      core.num.U64.saturating_sub, U64.checked_add, U64.checked_sub,
      uscalar_checked_add_eval, uscalar_checked_sub_eval,
      UScalar.saturating_sub, lift]
    simp +decide
  · simp only [xchain_core.plan_execute_settlement, flag_p1_1, bind_ok, cxp_both_wrong,
      xchain_core.route_xleg_prize_for_tournament, xchain_core.outcome_local_won,
      core.option.Option.ok_or, core.result.Result.Insts.CoreOpsTry.branch,
      core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual,
      core.num.U64.saturating_sub, U64.checked_add, U64.checked_sub,
      uscalar_checked_add_eval, uscalar_checked_sub_eval,
      UScalar.saturating_sub, lift]
    simp +decide
  · rw [xchainAdjustedStrike_1m]
    norm_num

private abbrev shortfallPool : xchain_core.CoreXPool :=
  { samplePool with free_lamports := 500000#u64, locked_lamports := 0#u64 }

private abbrev shortfallPoolState : xchain_core.CoreXPoolShortfall :=
  { total_shortfall_lamports := 800000#u64, total_pending_shortfall_lamports := 0#u64 }

private abbrev shortfallMatchState : xchain_core.CoreXMatchShortfall :=
  { pending_shortfall_lamports := 0#u64, owed_shortfall_lamports := 800000#u64 }

private abbrev expectedShortfallPlan : xchain_core.ClaimShortfallPlan :=
  { pool := { shortfallPool with free_lamports := 0#u64 }
    pool_shortfall := { shortfallPoolState with total_shortfall_lamports := 300000#u64 }
    match_shortfall := { shortfallMatchState with owed_shortfall_lamports := 300000#u64 }
    paid_lamports := 500000#u64 }

/-- Concrete `xchain_core.plan_claim_xshortfall` witness: payout clamping and exact debt decrement. -/
theorem witness_plan_claim_xshortfall :
    xchain_core.plan_claim_xshortfall shortfallPool shortfallPoolState shortfallMatchState
      10000000#u64 1000000#u64 2000000#u64 1000000#u64 =
      ok (core.result.Result.Ok expectedShortfallPlan) ∧
    0 < expectedShortfallPlan.paid_lamports.val ∧
    expectedShortfallPlan.match_shortfall.owed_shortfall_lamports.val +
      expectedShortfallPlan.paid_lamports.val =
      shortfallMatchState.owed_shortfall_lamports.val := by
  have hsat_add : core.num.U64.saturating_add 2000000#u64 500000#u64 = 2500000#u64 := by
    simp only [core.num.U64.saturating_add, UScalar.saturating_add, UScalar.max]
    decide
  refine ⟨?_, by decide, by decide⟩
  simp only [xchain_core.plan_claim_xshortfall, core.option.Option.ok_or,
    core.result.Result.Insts.CoreOpsTry.branch,
    core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual,
    core.num.U64.saturating_sub,
    U64.checked_sub, uscalar_checked_sub_eval,
    UScalar.saturating_sub, lift]
  simp +decide [hsat_add]

/-! ### 2. McKean (1965) Perpetual American Put Smooth Pasting (Part 2b) -/

/-- Exact `C¹` smooth pasting (`deriv = -1`), obstacle/cap bounds, and stationary
    Black-Scholes ODE on `(b_∞, ∞)` for `perpetualPutPrice`. -/
theorem witness_mckean_perpetual_smooth_pasting
    (K r σ : ℝ) (hK : 0 < K) (hr : 0 < r) (hσ : 0 < σ) :
    0 < mckeanBoundary K r σ ∧ mckeanBoundary K r σ < K ∧
    DifferentiableOn ℝ (fun x => perpetualPutPrice x K r σ) (Set.Ioi 0) ∧
    ContinuousOn (deriv (fun x => perpetualPutPrice x K r σ)) (Set.Ioi 0) ∧
    deriv (fun x => perpetualPutPrice x K r σ) (mckeanBoundary K r σ) = -1 ∧
    (∀ x > 0, fxPutPayoff K x ≤ perpetualPutPrice x K r σ ∧ perpetualPutPrice x K r σ ≤ K) ∧
    (∀ x, mckeanBoundary K r σ < x →
      r * x * deriv (fun y => perpetualPutPrice y K r σ) x +
        (1 / 2) * σ ^ 2 * x ^ 2 * deriv (deriv (fun y => perpetualPutPrice y K r σ)) x -
        r * perpetualPutPrice x K r σ = 0) := by
  let γ : ℝ := mckeanGamma r σ
  let b : ℝ := mckeanBoundary K r σ
  have hγ_pos : 0 < γ := by dsimp [γ, mckeanGamma]; positivity
  have h1γ_pos : 0 < 1 + γ := by linarith
  have hb_eq : b = (γ / (1 + γ)) * K := rfl
  have hb_pos : 0 < b := by rw [hb_eq]; positivity
  have hb_lt_K : b < K := by
    rw [hb_eq]
    have hfrac : γ / (1 + γ) < 1 := (div_lt_one h1γ_pos).2 (by linarith)
    nlinarith
  have hKb_pos : 0 < K - b := by linarith
  have hγKb : γ * (K - b) = b := by
    rw [hb_eq]
    field_simp [h1γ_pos.ne']
    ring
  let f_out : ℝ → ℝ := fun x => (K - b) * (x / b) ^ (-γ)
  let f_out' : ℝ → ℝ := fun x => -(x / b) ^ (-γ - 1)
  have hf_out_deriv : ∀ x > 0, HasDerivAt f_out (f_out' x) x := by
    intro x hx
    have hxb_pos : 0 < x / b := div_pos hx hb_pos
    have h1 : HasDerivAt (fun y => y / b) (1 / b) x := by
      simpa using (hasDerivAt_id x).div_const b
    have h2 := h1.rpow_const (p := -γ) (Or.inl hxb_pos.ne')
    have h3 := h2.const_mul (K - b)
    have hcoeff : (K - b) * (1 / b * (-γ) * (x / b) ^ (-γ - 1)) = f_out' x := by
      dsimp [f_out']
      have hne : b ≠ 0 := hb_pos.ne'
      calc (K - b) * (1 / b * (-γ) * (x / b) ^ (-γ - 1))
          = -(γ * (K - b) / b) * (x / b) ^ (-γ - 1) := by ring
        _ = -(b / b) * (x / b) ^ (-γ - 1) := by rw [hγKb]
        _ = -(x / b) ^ (-γ - 1) := by rw [div_self hne]; ring
    exact hcoeff ▸ h3
  have hf_out_at_b : f_out b = K - b := by
    dsimp [f_out]; rw [div_self hb_pos.ne', Real.one_rpow, mul_one]
  have hf_out'_at_b : f_out' b = -1 := by
    dsimp [f_out']; rw [div_self hb_pos.ne', Real.one_rpow]
  let g' : ℝ → ℝ := fun x => if x ≤ b then -1 else f_out' x
  have hperp_eq : ∀ x, perpetualPutPrice x K r σ = if x ≤ b then K - x else f_out x :=
    fun _ => rfl
  have hderiv_all : ∀ x > 0, HasDerivAt (fun y => perpetualPutPrice y K r σ) (g' x) x := by
    intro x hx
    rcases lt_trichotomy x b with hlt | rfl | hgt
    · have hlin : HasDerivAt (fun y => K - y) (-1) x := by
        simpa using (hasDerivAt_id x).const_sub K
      have hev : (fun y => perpetualPutPrice y K r σ) =ᶠ[nhds x] (fun y => K - y) := by
        filter_upwards [eventually_lt_nhds hlt] with y hy
        rw [hperp_eq]; simp [hy.le]
      have hres := hlin.congr_of_eventuallyEq hev
      have hgx : g' x = -1 := by dsimp [g']; simp [hlt.le]
      rwa [hgx]
    · have hleft : HasDerivWithinAt (fun y => perpetualPutPrice y K r σ) (-1) (Set.Iic b) b := by
        have hlin : HasDerivWithinAt (fun y => K - y) (-1) (Set.Iic b) b := by
          simpa using ((hasDerivAt_id b).const_sub K).hasDerivWithinAt
        refine hlin.congr (fun y hy => ?_) (by rw [hperp_eq]; simp)
        rw [hperp_eq]; simp [Set.mem_Iic.mp hy]
      have hright : HasDerivWithinAt (fun y => perpetualPutPrice y K r σ) (-1) (Set.Ici b) b := by
        have hout : HasDerivWithinAt f_out (-1) (Set.Ici b) b := by
          have := (hf_out_deriv b hb_pos).hasDerivWithinAt (s := Set.Ici b)
          rwa [hf_out'_at_b] at this
        refine hout.congr (fun y hy => ?_) (by rw [hperp_eq]; simp [hf_out_at_b])
        by_cases hyb : y = b
        · subst hyb; rw [hperp_eq]; simp [hf_out_at_b]
        · have hygt : b < y := lt_of_le_of_ne (Set.mem_Ici.mp hy) (Ne.symm hyb)
          rw [hperp_eq]; simp [not_le.mpr hygt]
      have htot := hleft.union hright
      have hunion : Set.Iic b ∪ Set.Ici b = Set.univ := by ext y; simp
      rw [hunion, hasDerivWithinAt_univ] at htot
      have hgb : g' b = -1 := by dsimp [g']; simp
      rwa [hgb]
    · have hout := hf_out_deriv x hx
      have hev : (fun y => perpetualPutPrice y K r σ) =ᶠ[nhds x] f_out := by
        filter_upwards [eventually_gt_nhds hgt] with y hy
        rw [hperp_eq]; simp [not_le.mpr hy]
      have hres := hout.congr_of_eventuallyEq hev
      have hgx : g' x = f_out' x := by dsimp [g']; simp [not_le.mpr hgt]
      rwa [hgx]
  have hderiv_eq : ∀ x > 0, deriv (fun y => perpetualPutPrice y K r σ) x = g' x :=
    fun x hx => (hderiv_all x hx).deriv
  have hdiffOn : DifferentiableOn ℝ (fun x => perpetualPutPrice x K r σ) (Set.Ioi 0) :=
    fun x hx => (hderiv_all x hx).differentiableAt.differentiableWithinAt
  have hderiv_at_b : deriv (fun x => perpetualPutPrice x K r σ) b = -1 := by
    rw [hderiv_eq b hb_pos]; dsimp [g']; simp
  have hcont_deriv : ContinuousOn (deriv (fun x => perpetualPutPrice x K r σ)) (Set.Ioi 0) := by
    have hcont_g' : ContinuousOn g' (Set.Ioi 0) := by
      intro x hx
      rcases lt_trichotomy x b with hlt | rfl | hgt
      · have hev : g' =ᶠ[nhds x] (fun _ => (-1 : ℝ)) := by
          filter_upwards [eventually_lt_nhds hlt] with y hy; dsimp [g']; simp [hy.le]
        exact (continuousAt_const.congr hev.symm).continuousWithinAt
      · have hc_left : ContinuousWithinAt g' (Set.Iic b) b := by
          refine (continuousWithinAt_const (b := (-1 : ℝ))).congr (fun y hy => ?_)
            (by dsimp [g']; simp)
          dsimp [g']; simp [Set.mem_Iic.mp hy]
        have hc_right : ContinuousWithinAt g' (Set.Ici b) b := by
          have hc_out : ContinuousAt f_out' b := by
            have hxb : b / b ≠ 0 := by rw [div_self hb_pos.ne']; exact one_ne_zero
            exact ((continuousAt_id.div_const b).rpow_const (Or.inl hxb)).neg
          refine hc_out.continuousWithinAt.congr (fun y hy => ?_)
            (by dsimp [g']; simp [hf_out'_at_b])
          by_cases hyb : y = b
          · subst hyb; dsimp [g']; simp [hf_out'_at_b]
          · have hygt : b < y := lt_of_le_of_ne (Set.mem_Ici.mp hy) (Ne.symm hyb)
            dsimp [g']; simp [not_le.mpr hygt]
        have htot := hc_left.union hc_right
        have hunion : Set.Iic b ∪ Set.Ici b = Set.univ := by ext y; simp
        rw [hunion, continuousWithinAt_univ] at htot
        exact htot.continuousWithinAt
      · have hev : g' =ᶠ[nhds x] f_out' := by
          filter_upwards [eventually_gt_nhds hgt] with y hy; dsimp [g']; simp [not_le.mpr hy]
        have hc_out : ContinuousAt f_out' x := by
          have hxb : x / b ≠ 0 := (div_pos hx hb_pos).ne'
          exact ((continuousAt_id.div_const b).rpow_const (Or.inl hxb)).neg
        exact (hc_out.congr hev.symm).continuousWithinAt
    exact hcont_g'.congr (fun x hx => hderiv_eq x hx)
  have hbounds : ∀ x > 0, fxPutPayoff K x ≤ perpetualPutPrice x K r σ ∧ perpetualPutPrice x K r σ ≤ K := by
    intro x hx
    rw [hperp_eq]
    by_cases hle : x ≤ b
    · simp only [hle, ↓reduceIte]; unfold fxPutPayoff
      exact ⟨max_le (by linarith) le_rfl, by linarith⟩
    · simp only [hle, ↓reduceIte]; unfold fxPutPayoff
      have hgt : b < x := not_le.mp hle
      have hxb_gt1 : 1 < x / b := (one_lt_div hb_pos).2 hgt
      have hxb_pos : 0 < x / b := by linarith
      have hrpow_pos : 0 < (x / b) ^ (-γ) := Real.rpow_pos_of_pos hxb_pos _
      have hrpow_le1 : (x / b) ^ (-γ) ≤ 1 := by
        rw [Real.rpow_neg hxb_pos.le]
        exact inv_le_one_of_one_le₀ (Real.one_le_rpow hxb_gt1.le hγ_pos.le)
      have hge_Kx : K - x ≤ f_out x := by
        have hdiff : ∀ y ∈ Set.Icc b x,
            HasDerivAt (fun z => f_out z - (K - z)) (1 - (y / b) ^ (-γ - 1)) y := by
          intro y hy
          have hy_pos : 0 < y := lt_of_lt_of_le hb_pos hy.1
          have h1 := hf_out_deriv y hy_pos
          have h2 : HasDerivAt (fun z => K - z) (-1) y := by
            simpa using (hasDerivAt_id y).const_sub K
          have h3 := h1.sub h2
          have hval : f_out' y - (-1) = 1 - (y / b) ^ (-γ - 1) := by dsimp [f_out']; ring
          rwa [hval] at h3
        have hmono : MonotoneOn (fun z => f_out z - (K - z)) (Set.Icc b x) := by
          refine monotoneOn_of_deriv_nonneg (convex_Icc b x) ?_ ?_ ?_
          · exact fun y hy => (hdiff y hy).continuousAt.continuousWithinAt
          · exact fun y hy => (hdiff y (interior_subset hy)).differentiableAt.differentiableWithinAt
          · intro y hy
            have hy_mem := interior_subset hy
            rw [(hdiff y hy_mem).deriv]
            have hyb_ge1 : 1 ≤ y / b := (one_le_div hb_pos).2 hy_mem.1
            have hyb_pos : 0 < y / b := by linarith
            have hle1 : (y / b) ^ (-γ - 1) ≤ 1 := by
              have hneg : -γ - 1 = -(γ + 1) := by ring
              rw [hneg, Real.rpow_neg hyb_pos.le]
              exact inv_le_one_of_one_le₀ (Real.one_le_rpow hyb_ge1 (by linarith))
            linarith
        have hbx := hmono ⟨le_rfl, hgt.le⟩ ⟨hgt.le, le_rfl⟩ hgt.le
        simp only [hf_out_at_b, sub_self] at hbx
        linarith
      constructor
      · exact max_le (mul_nonneg hKb_pos.le hrpow_pos.le) hge_Kx
      · dsimp [f_out]
        calc (K - b) * (x / b) ^ (-γ) ≤ (K - b) * 1 := by nlinarith
          _ ≤ K := by linarith
  have hode : ∀ x, b < x →
      r * x * deriv (fun y => perpetualPutPrice y K r σ) x +
        (1 / 2) * σ ^ 2 * x ^ 2 * deriv (deriv (fun y => perpetualPutPrice y K r σ)) x -
        r * perpetualPutPrice x K r σ = 0 := by
    intro x hx
    have hx_pos : 0 < x := lt_trans hb_pos hx
    have hxb_pos : 0 < x / b := div_pos hx_pos hb_pos
    have h1 : deriv (fun y => perpetualPutPrice y K r σ) x = -(x / b) ^ (-γ - 1) := by
      rw [hderiv_eq x hx_pos]; dsimp [g', f_out']; simp [not_le.mpr hx]
    have h2 : HasDerivAt (deriv (fun y => perpetualPutPrice y K r σ))
        ((γ + 1) / b * (x / b) ^ (-γ - 2)) x := by
      have hd_f' : HasDerivAt f_out' ((γ + 1) / b * (x / b) ^ (-γ - 2)) x := by
        have ha : HasDerivAt (fun y => y / b) (1 / b) x := by
          simpa using (hasDerivAt_id x).div_const b
        have hb' := ha.rpow_const (p := -γ - 1) (Or.inl hxb_pos.ne')
        have hc := hb'.neg
        have hval : -(1 / b * (-γ - 1) * (x / b) ^ (-γ - 1 - 1)) =
            (γ + 1) / b * (x / b) ^ (-γ - 2) := by
          have hexp : (-γ - 1 : ℝ) - 1 = -γ - 2 := by ring
          rw [hexp]; ring
        exact hval ▸ hc
      have hev : deriv (fun y => perpetualPutPrice y K r σ) =ᶠ[nhds x] f_out' := by
        filter_upwards [eventually_gt_nhds hx] with y hy
        rw [hderiv_eq y (lt_trans hb_pos hy)]
        dsimp [g']; simp [not_le.mpr hy]
      exact hd_f'.congr_of_eventuallyEq hev
    rw [h1, h2.deriv, hperp_eq]
    simp only [not_le.mpr hx, ↓reduceIte]
    dsimp [f_out]
    have hp1 : (x / b) ^ (-γ - 1) = (x / b) ^ (-γ) * (b / x) := by
      rw [sub_eq_add_neg, Real.rpow_add hxb_pos, Real.rpow_neg_one, inv_div]
    have hp2 : (x / b) ^ (-γ - 2) = (x / b) ^ (-γ) * (b / x) ^ 2 := by
      have h2eq : (-γ - 2 : ℝ) = -γ + -((2 : ℕ) : ℝ) := by norm_num; ring
      rw [h2eq, Real.rpow_add hxb_pos]
      congr 1
      rw [Real.rpow_neg hxb_pos.le, Real.rpow_natCast, ← inv_pow, inv_div]
    rw [hp1, hp2]
    have hσ2 : σ ^ 2 ≠ 0 := pow_ne_zero 2 hσ.ne'
    have hKb_val : K - b = b / γ := by
      field_simp [hγ_pos.ne']; linarith [hγKb]
    have hσ2_eq : σ ^ 2 = 2 * r / γ := by
      dsimp [γ, mckeanGamma]; field_simp [hσ2, hr.ne']
    rw [hKb_val, hσ2_eq]
    field_simp [hx_pos.ne', hb_pos.ne', hγ_pos.ne']
    ring
  exact ⟨hb_pos, hb_lt_K, hdiffOn, hcont_deriv, hderiv_at_b, hbounds, hode⟩

/-- Concrete numeric McKean evaluation at `xchain_core` adjusted strike `K = 970000`. -/
theorem witness_mckean_concrete :
    mckeanBoundary (xchainAdjustedStrike 1000000#u64) (1 / 2) 1 = 485000 ∧
    perpetualPutPrice 485000 (xchainAdjustedStrike 1000000#u64) (1 / 2) 1 = 485000 ∧
    deriv (fun x => perpetualPutPrice x (xchainAdjustedStrike 1000000#u64) (1 / 2) 1) 485000 = -1 := by
  have hK : xchainAdjustedStrike 1000000#u64 = (970000 : ℝ) := xchainAdjustedStrike_1m
  have hb : mckeanBoundary (xchainAdjustedStrike 1000000#u64) (1 / 2) 1 = 485000 := by
    rw [hK]; unfold mckeanBoundary mckeanGamma; norm_num
  refine ⟨hb, ?_, ?_⟩
  · unfold perpetualPutPrice
    rw [hb, hK]; norm_num
  · have hsp := witness_mckean_perpetual_smooth_pasting (xchainAdjustedStrike 1000000#u64) (1 / 2) 1
      (by rw [hK]; norm_num) (by norm_num) (by norm_num)
    rw [← hb]
    exact hsp.2.2.2.2.1

/-! ### 3. Constructive Lévy-Ciesielski Witness of `IsFiltrationBrownian` in Mathlib `v4.36.0` -/

private abbrev BMIdx : Type := ℕ × ℕ × ℕ
private abbrev BMΩ : Type := BMIdx → ℝ

private noncomputable def bmP : Measure BMΩ :=
  Measure.infinitePi (fun _ : BMIdx => gaussianReal 0 1)

private instance : IsProbabilityMeasure bmP := by
  dsimp [bmP]; infer_instance

private def tent (u : ℝ) : ℝ := max 0 (min u (1 - u))

private lemma tent_nonneg (u : ℝ) : 0 ≤ tent u := le_max_left _ _

private lemma tent_le_half (u : ℝ) : tent u ≤ 1 / 2 := by
  unfold tent
  apply max_le (by norm_num)
  by_cases h : u ≤ 1 / 2
  · exact (min_le_left _ _).trans h
  · exact (min_le_right _ _).trans (by linarith)

private lemma tent_eq_zero_of_le_zero {u : ℝ} (hu : u ≤ 0) : tent u = 0 := by
  unfold tent
  exact max_eq_left ((min_le_left _ _).trans hu)

private lemma tent_eq_zero_of_ge_one {u : ℝ} (hu : 1 ≤ u) : tent u = 0 := by
  unfold tent
  exact max_eq_left ((min_le_right _ _).trans (by linarith))

private lemma continuous_tent : Continuous tent := by
  unfold tent; fun_prop

private noncomputable def schauder (n k : ℕ) (t : ℝ) : ℝ :=
  ((2 : ℝ) ^ n).sqrt⁻¹ * tent ((2 : ℝ) ^ n * t - (k : ℝ))

private lemma continuous_schauder (n k : ℕ) : Continuous (schauder n k) := by
  unfold schauder
  exact continuous_const.mul (continuous_tent.comp ((continuous_const.mul continuous_id).sub continuous_const))

private lemma schauder_nonneg (n k : ℕ) (t : ℝ) : 0 ≤ schauder n k t :=
  mul_nonneg (inv_nonneg.mpr (Real.sqrt_nonneg _)) (tent_nonneg _)

private lemma schauder_zero (n k : ℕ) : schauder n k 0 = 0 := by
  unfold schauder
  have : (2 : ℝ) ^ n * 0 - (k : ℝ) ≤ 0 := by linarith [Nat.cast_nonneg (α := ℝ) k]
  rw [tent_eq_zero_of_le_zero this, mul_zero]

private lemma schauder_le (n k : ℕ) (t : ℝ) :
    schauder n k t ≤ ((2 : ℝ) ^ n).sqrt⁻¹ * (1 / 2) :=
  mul_le_mul_of_nonneg_left (tent_le_half _) (inv_nonneg.mpr (Real.sqrt_nonneg _))

private lemma schauder_disjoint (n k₁ k₂ : ℕ) (t : ℝ) (hne : k₁ ≠ k₂)
    (h1 : schauder n k₁ t ≠ 0) : schauder n k₂ t = 0 := by
  unfold schauder at h1 ⊢
  have ht1 : tent ((2 : ℝ) ^ n * t - (k₁ : ℝ)) ≠ 0 := fun hz => h1 (by rw [hz, mul_zero])
  have hlo : 0 < (2 : ℝ) ^ n * t - (k₁ : ℝ) := by
    by_contra hle; exact ht1 (tent_eq_zero_of_le_zero (not_lt.mp hle))
  have hhi : (2 : ℝ) ^ n * t - (k₁ : ℝ) < 1 := by
    by_contra hge; exact ht1 (tent_eq_zero_of_ge_one (not_lt.mp hge))
  have hcast : (k₁ : ℝ) + 1 ≤ (k₂ : ℝ) ∨ (k₂ : ℝ) + 1 ≤ (k₁ : ℝ) := by
    rcases Nat.lt_or_gt_of_ne hne with hlt | hgt
    · left; exact_mod_cast Nat.succ_le_of_lt hlt
    · right; exact_mod_cast Nat.succ_le_of_lt hgt
  rcases hcast with hle | hge
  · rw [tent_eq_zero_of_le_zero (by linarith), mul_zero]
  · rw [tent_eq_zero_of_ge_one (by linarith), mul_zero]

private def dyadicAvg (n k : ℕ) (s : ℝ) : ℝ :=
  max 0 (min 1 ((2 : ℝ) ^ n * s - (k : ℝ)))

private lemma dyadicAvg_children (n k : ℕ) (s : ℝ) :
    (dyadicAvg (n + 1) (2 * k) s + dyadicAvg (n + 1) (2 * k + 1) s) / 2 = dyadicAvg n k s ∧
    (dyadicAvg (n + 1) (2 * k) s - dyadicAvg (n + 1) (2 * k + 1) s) / 2 =
      tent ((2 : ℝ) ^ n * s - (k : ℝ)) := by
  set u : ℝ := (2 : ℝ) ^ n * s - (k : ℝ)
  have hL : (2 : ℝ) ^ (n + 1) * s - ((2 * k : ℕ) : ℝ) = 2 * u := by
    push_cast; simp only [u, pow_succ]; ring
  have hR : (2 : ℝ) ^ (n + 1) * s - ((2 * k + 1 : ℕ) : ℝ) = 2 * u - 1 := by
    push_cast; simp only [u, pow_succ]; ring
  unfold dyadicAvg tent
  rw [hL, hR]
  by_cases h0 : u ≤ 0
  · have h1 : min 1 (2 * u) = 2 * u := min_eq_right (by linarith)
    have h2 : min 1 (2 * u - 1) = 2 * u - 1 := min_eq_right (by linarith)
    have h3 : min 1 u = u := min_eq_right (by linarith)
    have h4 : min u (1 - u) = u := min_eq_left (by linarith)
    rw [h1, h2, h3, h4, max_eq_left (by linarith), max_eq_left (by linarith),
      max_eq_left h0]; norm_num
  · push Not at h0
    by_cases hhalf : u ≤ 1 / 2
    · have h1 : min 1 (2 * u) = 2 * u := min_eq_right (by linarith)
      have h2 : min 1 (2 * u - 1) = 2 * u - 1 := min_eq_right (by linarith)
      have h3 : min 1 u = u := min_eq_right (by linarith)
      have h4 : min u (1 - u) = u := min_eq_left (by linarith)
      rw [h1, h2, h3, h4, max_eq_right (by linarith), max_eq_left (by linarith),
        max_eq_right h0.le]; constructor <;> ring
    · push Not at hhalf
      by_cases h1u : u ≤ 1
      · have h1 : min 1 (2 * u) = 1 := min_eq_left (by linarith)
        have h2 : min 1 (2 * u - 1) = 2 * u - 1 := min_eq_right (by linarith)
        have h3 : min 1 u = u := min_eq_right h1u
        have h4 : min u (1 - u) = 1 - u := min_eq_right (by linarith)
        rw [h1, h2, h3, h4, max_eq_right (by norm_num : (0 : ℝ) ≤ 1),
          max_eq_right (by linarith), max_eq_right h0.le, max_eq_right (by linarith)]
        constructor <;> ring
      · push Not at h1u
        have h1 : min 1 (2 * u) = 1 := min_eq_left (by linarith)
        have h2 : min 1 (2 * u - 1) = 1 := min_eq_left (by linarith)
        have h3 : min 1 u = 1 := min_eq_left h1u.le
        have h4 : min u (1 - u) = 1 - u := min_eq_right (by linarith)
        rw [h1, h2, h3, h4, max_eq_right (by norm_num : (0 : ℝ) ≤ 1),
          max_eq_left (by linarith)]; norm_num

private noncomputable def dyadicCov (N : ℕ) (s t : ℝ) : ℝ :=
  ((2 : ℝ) ^ N)⁻¹ * ∑ k ∈ Finset.range (2 ^ N), dyadicAvg N k s * dyadicAvg N k t

private lemma dyadicCov_zero {s t : ℝ} (hs0 : 0 ≤ s) (hs1 : s ≤ 1) (ht0 : 0 ≤ t) (ht1 : t ≤ 1) :
    dyadicCov 0 s t = s * t := by
  unfold dyadicCov dyadicAvg
  simp [min_eq_right hs1, min_eq_right ht1, max_eq_right hs0, max_eq_right ht0]

private lemma sum_range_two_mul (n : ℕ) (f : ℕ → ℝ) :
    ∑ j ∈ Finset.range (2 * n), f j = ∑ k ∈ Finset.range n, (f (2 * k) + f (2 * k + 1)) := by
  induction n with
  | zero => simp
  | succ m ih =>
    rw [Nat.mul_succ, Finset.sum_range_succ, Finset.sum_range_succ, ih, Finset.sum_range_succ]
    ring

private lemma dyadicCov_succ (n : ℕ) (s t : ℝ) :
    dyadicCov (n + 1) s t - dyadicCov n s t =
      ∑ k ∈ Finset.range (2 ^ n), schauder n k s * schauder n k t := by
  unfold dyadicCov
  have hpow : 2 ^ (n + 1) = 2 * 2 ^ n := by ring
  rw [hpow, sum_range_two_mul, Finset.mul_sum, Finset.mul_sum, ← Finset.sum_sub_distrib]
  refine Finset.sum_congr rfl fun k _ => ?_
  have hs := dyadicAvg_children n k s
  have ht := dyadicAvg_children n k t
  set aL := dyadicAvg (n + 1) (2 * k) s
  set aR := dyadicAvg (n + 1) (2 * k + 1) s
  set bL := dyadicAvg (n + 1) (2 * k) t
  set bR := dyadicAvg (n + 1) (2 * k + 1) t
  have hsq : ((2 : ℝ) ^ n).sqrt⁻¹ * ((2 : ℝ) ^ n).sqrt⁻¹ = ((2 : ℝ) ^ n)⁻¹ := by
    rw [← mul_inv, Real.mul_self_sqrt (by positivity)]
  unfold schauder
  rw [← hs.1, ← ht.1, ← hs.2, ← ht.2]
  have h2n : ((2 : ℝ) ^ (n + 1))⁻¹ = ((2 : ℝ) ^ n)⁻¹ / 2 := by
    rw [pow_succ, mul_inv]; ring
  rw [h2n]
  calc ((2 : ℝ) ^ n)⁻¹ / 2 * (aL * bL + aR * bR) -
        ((2 : ℝ) ^ n)⁻¹ * ((aL + aR) / 2 * ((bL + bR) / 2))
      = ((2 : ℝ) ^ n)⁻¹ * (((aL - aR) / 2) * ((bL - bR) / 2)) := by ring
    _ = ((2 : ℝ) ^ n).sqrt⁻¹ * ((aL - aR) / 2) * (((2 : ℝ) ^ n).sqrt⁻¹ * ((bL - bR) / 2)) := by
        rw [← hsq]; ring

private lemma dyadicCov_eq_sum (N : ℕ) {s t : ℝ} (hs0 : 0 ≤ s) (hs1 : s ≤ 1)
    (ht0 : 0 ≤ t) (ht1 : t ≤ 1) :
    s * t + ∑ n ∈ Finset.range N, ∑ k ∈ Finset.range (2 ^ n), schauder n k s * schauder n k t =
      dyadicCov N s t := by
  induction N with
  | zero => simp [dyadicCov_zero hs0 hs1 ht0 ht1]
  | succ m ih =>
    rw [Finset.sum_range_succ, ← add_assoc, ih, ← dyadicCov_succ m s t]; ring

private lemma dyadicCov_approx {s t : ℝ} (hs0 : 0 ≤ s) (hs1 : s ≤ 1)
    (ht0 : 0 ≤ t) (ht1 : t ≤ 1) (N : ℕ) :
    |dyadicCov N s t - min s t| ≤ ((2 : ℝ) ^ N)⁻¹ := by
  suffices h : ∀ a b : ℝ, 0 ≤ a → a ≤ b → b ≤ 1 → |dyadicCov N a b - a| ≤ ((2 : ℝ) ^ N)⁻¹ by
    rcases le_total s t with hst | hts
    · rw [min_eq_left hst]; exact h s t hs0 hst ht1
    · rw [min_eq_right hts]
      have hsym : dyadicCov N s t = dyadicCov N t s := by
        unfold dyadicCov; congr 1; exact Finset.sum_congr rfl fun k _ => mul_comm _ _
      rw [hsym]; exact h t s ht0 hts hs1
  intro a b ha hab hb
  have h2N : (0 : ℝ) < (2 : ℝ) ^ N := by positivity
  set m : ℕ := Nat.floor ((2 : ℝ) ^ N * a)
  have hm_le : (m : ℝ) ≤ (2 : ℝ) ^ N * a := Nat.floor_le (by positivity)
  have hm_lt : (2 : ℝ) ^ N * a < (m : ℝ) + 1 := Nat.lt_floor_add_one _
  have hm_bound : m ≤ 2 ^ N := by
    have : (m : ℝ) ≤ (2 : ℝ) ^ N := hm_le.trans (mul_le_of_le_one_right h2N.le (hab.trans hb))
    exact_mod_cast this
  have hterm_ge : ∀ k ∈ Finset.range (2 ^ N),
      (if k < m then (1 : ℝ) else 0) ≤ dyadicAvg N k a * dyadicAvg N k b := by
    intro k _
    split_ifs with hk
    · have hk1 : (k : ℝ) + 1 ≤ (m : ℝ) := by exact_mod_cast Nat.succ_le_of_lt hk
      have ha1 : 1 ≤ (2 : ℝ) ^ N * a - (k : ℝ) := by linarith
      have hab2 : (2 : ℝ) ^ N * a ≤ (2 : ℝ) ^ N * b := mul_le_mul_of_nonneg_left hab h2N.le
      have hb1 : 1 ≤ (2 : ℝ) ^ N * b - (k : ℝ) := by linarith
      unfold dyadicAvg
      rw [min_eq_left ha1, min_eq_left hb1, max_eq_right (by norm_num : (0 : ℝ) ≤ 1)]; norm_num
    · exact mul_nonneg (le_max_left _ _) (le_max_left _ _)
  have hterm_le : ∀ k ∈ Finset.range (2 ^ N),
      dyadicAvg N k a * dyadicAvg N k b ≤ (if k ≤ m then (1 : ℝ) else 0) := by
    intro k _
    have hda_le1 : dyadicAvg N k a ≤ 1 := max_le (by norm_num) (min_le_left _ _)
    have hdb_le1 : dyadicAvg N k b ≤ 1 := max_le (by norm_num) (min_le_left _ _)
    have hda_nn : 0 ≤ dyadicAvg N k a := le_max_left _ _
    have hdb_nn : 0 ≤ dyadicAvg N k b := le_max_left _ _
    split_ifs with hk
    · nlinarith
    · push Not at hk
      have hk1 : (m : ℝ) + 1 ≤ (k : ℝ) := by exact_mod_cast Nat.succ_le_of_lt hk
      have ha0 : (2 : ℝ) ^ N * a - (k : ℝ) ≤ 0 := by linarith
      have hda0 : dyadicAvg N k a = 0 := by
        unfold dyadicAvg; exact max_eq_left ((min_le_right _ _).trans ha0)
      rw [hda0, zero_mul]
  have hsum_lo : (m : ℝ) ≤ ∑ k ∈ Finset.range (2 ^ N), dyadicAvg N k a * dyadicAvg N k b := by
    calc (m : ℝ)
        = ∑ k ∈ Finset.range (2 ^ N), (if k < m then (1 : ℝ) else 0) := by
            rw [Finset.sum_boole]
            have : (Finset.range (2 ^ N)).filter (· < m) = Finset.range m := by
              ext k; simp only [Finset.mem_filter, Finset.mem_range]; omega
            rw [this, Finset.card_range]
      _ ≤ ∑ k ∈ Finset.range (2 ^ N), dyadicAvg N k a * dyadicAvg N k b :=
            Finset.sum_le_sum hterm_ge
  have hsum_hi : ∑ k ∈ Finset.range (2 ^ N), dyadicAvg N k a * dyadicAvg N k b ≤ (m : ℝ) + 1 := by
    calc ∑ k ∈ Finset.range (2 ^ N), dyadicAvg N k a * dyadicAvg N k b
        ≤ ∑ k ∈ Finset.range (2 ^ N), (if k ≤ m then (1 : ℝ) else 0) :=
            Finset.sum_le_sum hterm_le
      _ ≤ (m : ℝ) + 1 := by
            rw [Finset.sum_boole]
            have hsub : (Finset.range (2 ^ N)).filter (· ≤ m) ⊆ Finset.range (m + 1) := by
              intro k hk; simp only [Finset.mem_filter, Finset.mem_range] at hk ⊢; omega
            have hcard := Finset.card_le_card hsub
            rw [Finset.card_range] at hcard
            exact_mod_cast hcard
  rw [abs_le]
  unfold dyadicCov
  constructor
  · have hstep : a - ((2 : ℝ) ^ N)⁻¹ ≤ ((2 : ℝ) ^ N)⁻¹ * (m : ℝ) := by
      have hdiv : a < ((m : ℝ) + 1) / (2 : ℝ) ^ N := (lt_div_iff₀ h2N).mpr (by linarith)
      have hrew : ((m : ℝ) + 1) / (2 : ℝ) ^ N = ((2 : ℝ) ^ N)⁻¹ * (m : ℝ) + ((2 : ℝ) ^ N)⁻¹ := by
        field_simp
      linarith
    have hmul : ((2 : ℝ) ^ N)⁻¹ * (m : ℝ) ≤
        ((2 : ℝ) ^ N)⁻¹ * ∑ k ∈ Finset.range (2 ^ N), dyadicAvg N k a * dyadicAvg N k b :=
      mul_le_mul_of_nonneg_left hsum_lo (by positivity)
    linarith
  · have hstep : ((2 : ℝ) ^ N)⁻¹ * ((m : ℝ) + 1) ≤ a + ((2 : ℝ) ^ N)⁻¹ := by
      rw [inv_mul_eq_div, div_le_iff₀ h2N]
      have : (a + ((2 : ℝ) ^ N)⁻¹) * (2 : ℝ) ^ N = (2 : ℝ) ^ N * a + 1 := by field_simp
      linarith
    have hmul : ((2 : ℝ) ^ N)⁻¹ * ∑ k ∈ Finset.range (2 ^ N), dyadicAvg N k a * dyadicAvg N k b ≤
        ((2 : ℝ) ^ N)⁻¹ * ((m : ℝ) + 1) :=
      mul_le_mul_of_nonneg_left hsum_hi (by positivity)
    linarith

private lemma tendsto_dyadicCov {s t : ℝ} (hs0 : 0 ≤ s) (hs1 : s ≤ 1)
    (ht0 : 0 ≤ t) (ht1 : t ≤ 1) :
    Tendsto (fun N => dyadicCov N s t) atTop (𝓝 (min s t)) := by
  rw [Metric.tendsto_atTop]
  intro ε hε
  have hgeo : Tendsto (fun N : ℕ => ((1 / 2 : ℝ) ^ N)) atTop (𝓝 0) :=
    tendsto_pow_atTop_nhds_zero_of_lt_one (by norm_num) (by norm_num)
  obtain ⟨N₀, hN₀⟩ := (Metric.tendsto_atTop.mp hgeo) ε hε
  refine ⟨N₀, fun N hN => ?_⟩
  rw [Real.dist_eq]
  have h1 := dyadicCov_approx hs0 hs1 ht0 ht1 N
  have h2 := hN₀ N hN
  rw [Real.dist_eq, sub_zero, abs_of_nonneg (by positivity)] at h2
  have h3 : ((2 : ℝ) ^ N)⁻¹ = (1 / 2 : ℝ) ^ N := by rw [one_div, inv_pow]
  linarith

private lemma gaussian_abs_tail_le (c : ℝ) (hc : 0 ≤ c) :
    (gaussianReal 0 1) {x : ℝ | c ≤ |x|} ≤ ENNReal.ofReal (2 * Real.exp (-c ^ 2 / 2)) := by
  have hsub : {x : ℝ | c ≤ |x|} ⊆ {x : ℝ | c ≤ x} ∪ {x : ℝ | c ≤ -x} := by
    intro x hx
    simp only [Set.mem_ofPred_eq, Set.mem_union] at hx ⊢
    rcases le_abs.mp hx with h | h <;> [exact Or.inl h; exact Or.inr h]
  have hpos_int : Integrable (fun x : ℝ => Real.exp (c * x)) (gaussianReal 0 1) :=
    integrable_exp_mul_gaussianReal c
  have hneg_int : Integrable (fun x : ℝ => Real.exp (c * (-x))) (gaussianReal 0 1) := by
    simpa [mul_neg] using integrable_exp_mul_gaussianReal (μ := 0) (v := 1) (-c)
  have h1 : ((gaussianReal 0 1) {x : ℝ | c ≤ x}).toReal ≤ Real.exp (-c ^ 2 / 2) := by
    have hm := measure_ge_le_exp_mul_mgf (μ := gaussianReal 0 1) (X := id) (t := c) c hc hpos_int
    rw [mgf_id_gaussianReal] at hm
    simp only [zero_mul, NNReal.coe_one, one_mul, zero_add] at hm
    calc ((gaussianReal 0 1) {x : ℝ | c ≤ x}).toReal
        ≤ Real.exp (-c * c) * Real.exp (c ^ 2 / 2) := hm
      _ = Real.exp (-c ^ 2 / 2) := by rw [← Real.exp_add]; congr 1; ring
  have h2 : ((gaussianReal 0 1) {x : ℝ | c ≤ -x}).toReal ≤ Real.exp (-c ^ 2 / 2) := by
    have hm := measure_ge_le_exp_mul_mgf (μ := gaussianReal 0 1) (X := fun x => -x) (t := c) c hc hneg_int
    have hmgf : mgf (fun x : ℝ => -x) (gaussianReal 0 1) c = Real.exp (c ^ 2 / 2) := by
      unfold mgf
      have : (fun x : ℝ => Real.exp (c * -x)) = (fun x : ℝ => Real.exp ((-c) * x)) := by
        ext x; ring_nf
      rw [this]
      have := congrFun (mgf_id_gaussianReal (μ := 0) (v := 1)) (-c)
      simpa [mgf] using this
    rw [hmgf] at hm
    calc ((gaussianReal 0 1) {x : ℝ | c ≤ -x}).toReal
        ≤ Real.exp (-c * c) * Real.exp (c ^ 2 / 2) := hm
      _ = Real.exp (-c ^ 2 / 2) := by rw [← Real.exp_add]; congr 1; ring
  calc (gaussianReal 0 1) {x : ℝ | c ≤ |x|}
      ≤ (gaussianReal 0 1) ({x : ℝ | c ≤ x} ∪ {x : ℝ | c ≤ -x}) := measure_mono hsub
    _ ≤ (gaussianReal 0 1) {x : ℝ | c ≤ x} + (gaussianReal 0 1) {x : ℝ | c ≤ -x} :=
          measure_union_le _ _
    _ = ENNReal.ofReal ((gaussianReal 0 1) {x : ℝ | c ≤ x}).toReal +
        ENNReal.ofReal ((gaussianReal 0 1) {x : ℝ | c ≤ -x}).toReal := by
          rw [ENNReal.ofReal_toReal (measure_ne_top _ _), ENNReal.ofReal_toReal (measure_ne_top _ _)]
    _ ≤ ENNReal.ofReal (Real.exp (-c ^ 2 / 2)) + ENNReal.ofReal (Real.exp (-c ^ 2 / 2)) :=
          add_le_add (ENNReal.ofReal_le_ofReal h1) (ENNReal.ofReal_le_ofReal h2)
    _ = ENNReal.ofReal (2 * Real.exp (-c ^ 2 / 2)) := by
          rw [← ENNReal.ofReal_add (Real.exp_nonneg _) (Real.exp_nonneg _), two_mul]

private def bmBadLevel (m n : ℕ) : Set BMΩ :=
  ⋃ k ∈ Finset.range (2 ^ n), {ω : BMΩ | 2 * ((n : ℝ) + 1) < |ω (m, n + 1, k)|}

private lemma measurableSet_bmBadLevel (m n : ℕ) : MeasurableSet (bmBadLevel m n) := by
  refine Finset.measurableSet_biUnion _ fun k _ => ?_
  have hmeas : Measurable (fun ω : BMΩ => |ω (m, n + 1, k)|) :=
    continuous_abs.measurable.comp (measurable_pi_apply _)
  exact measurableSet_lt measurable_const hmeas

private lemma bmP_bmBadLevel_le (m n : ℕ) :
    bmP (bmBadLevel m n) ≤ ENNReal.ofReal (2 * (1 / 2 : ℝ) ^ n) := by
  have he1 : (2 : ℝ) ≤ Real.exp 1 := by linarith [Real.add_one_le_exp (1 : ℝ)]
  have he2 : (4 : ℝ) ≤ Real.exp 2 := by
    have : Real.exp 2 = Real.exp 1 * Real.exp 1 := by rw [← Real.exp_add]; norm_num
    nlinarith
  have hexp_le : Real.exp (-(2 * ((n : ℝ) + 1)) ^ 2 / 2) ≤ ((4 : ℝ) ^ n)⁻¹ := by
    have hle1 : -(2 * ((n : ℝ) + 1)) ^ 2 / 2 ≤ -2 * (n : ℝ) := by nlinarith
    calc Real.exp (-(2 * ((n : ℝ) + 1)) ^ 2 / 2)
        ≤ Real.exp (-2 * (n : ℝ)) := Real.exp_le_exp.mpr hle1
      _ = (Real.exp 2)⁻¹ ^ n := by
          rw [inv_pow, ← Real.exp_nat_mul, ← Real.exp_neg]; congr 1; ring
      _ ≤ (4⁻¹ : ℝ) ^ n := by gcongr
      _ = ((4 : ℝ) ^ n)⁻¹ := by rw [inv_pow]
  calc bmP (bmBadLevel m n)
      ≤ ∑ k ∈ Finset.range (2 ^ n),
          bmP {ω : BMΩ | 2 * ((n : ℝ) + 1) < |ω (m, n + 1, k)|} := measure_biUnion_finset_le _ _
    _ ≤ ∑ k ∈ Finset.range (2 ^ n),
          ENNReal.ofReal (2 * Real.exp (-(2 * ((n : ℝ) + 1)) ^ 2 / 2)) := by
          refine Finset.sum_le_sum fun k _ => ?_
          have hsub : {ω : BMΩ | 2 * ((n : ℝ) + 1) < |ω (m, n + 1, k)|} ⊆
              Set.preimage (fun ω : BMΩ => ω (m, n + 1, k)) {x : ℝ | 2 * ((n : ℝ) + 1) ≤ |x|} :=
            fun ω h => show 2 * ((n : ℝ) + 1) ≤ |ω (m, n + 1, k)| from le_of_lt h
          refine (measure_mono hsub).trans ?_
          have hmp := measurePreserving_eval_infinitePi
            (fun _ : BMIdx => gaussianReal 0 1) (m, n + 1, k)
          have hms : MeasurableSet {x : ℝ | 2 * ((n : ℝ) + 1) ≤ |x|} :=
            measurableSet_le measurable_const continuous_abs.measurable
          unfold bmP
          rw [hmp.measure_preimage hms.nullMeasurableSet]
          exact gaussian_abs_tail_le _ (by positivity)
    _ = ((2 ^ n : ℕ) : ℝ≥0∞) * ENNReal.ofReal (2 * Real.exp (-(2 * ((n : ℝ) + 1)) ^ 2 / 2)) := by
          simp
    _ = ENNReal.ofReal ((2 : ℝ) ^ n * (2 * Real.exp (-(2 * ((n : ℝ) + 1)) ^ 2 / 2))) := by
          rw [← ENNReal.ofReal_natCast, ← ENNReal.ofReal_mul (Nat.cast_nonneg _)]; simp
    _ ≤ ENNReal.ofReal (2 * (1 / 2 : ℝ) ^ n) := by
          refine ENNReal.ofReal_le_ofReal ?_
          calc (2 : ℝ) ^ n * (2 * Real.exp (-(2 * ((n : ℝ) + 1)) ^ 2 / 2))
              ≤ (2 : ℝ) ^ n * (2 * ((4 : ℝ) ^ n)⁻¹) := by gcongr
            _ = 2 * ((2 : ℝ) ^ n * ((4 : ℝ) ^ n)⁻¹) := by ring
            _ = 2 * (1 / 2 : ℝ) ^ n := by
                congr 1
                have : (4 : ℝ) ^ n = (2 : ℝ) ^ n * (2 : ℝ) ^ n := by
                  rw [← mul_pow]; norm_num
                rw [this, mul_inv, ← mul_assoc, mul_inv_cancel₀ (by positivity), one_mul,
                  one_div, inv_pow]

private def bmGood : Set BMΩ :=
  (⋃ m : ℕ, Filter.limsup (bmBadLevel m) Filter.atTop)ᶜ

private lemma measurableSet_bmGood : MeasurableSet bmGood := by
  refine MeasurableSet.compl (MeasurableSet.iUnion fun m => ?_)
  rw [Filter.limsup_eq_iInf_iSup_of_nat]
  exact MeasurableSet.iInter fun N => MeasurableSet.iUnion fun n =>
    MeasurableSet.iUnion fun _ => measurableSet_bmBadLevel m n

private lemma bmP_bmGood_compl : bmP bmGoodᶜ = 0 := by
  rw [bmGood, compl_compl]
  refine measure_iUnion_null fun m => ?_
  refine measure_limsup_atTop_eq_zero ?_
  have hsum : Summable (fun n : ℕ => (2 : ℝ) * (1 / 2 : ℝ) ^ n) :=
    (summable_geometric_two).mul_left 2
  have hle : ∑' n, bmP (bmBadLevel m n) ≤ ∑' n, ENNReal.ofReal (2 * (1 / 2 : ℝ) ^ n) :=
    tsum_le_tsum (bmP_bmBadLevel_le m)
  rw [← ENNReal.ofReal_tsum_of_nonneg (fun _ => by positivity) hsum] at hle
  exact ne_top_of_le_ne_top ENNReal.ofReal_ne_top hle

private lemma bmGood_eventually_bound {ω : BMΩ} (hω : ω ∈ bmGood) (m : ℕ) :
    ∀ᶠ n in atTop, ∀ k < 2 ^ n, |ω (m, n + 1, k)| ≤ 2 * ((n : ℝ) + 1) := by
  have hnot : ω ∉ Filter.limsup (bmBadLevel m) Filter.atTop := by
    intro hm; exact hω (Set.mem_iUnion.mpr ⟨m, hm⟩)
  rw [Filter.limsup_eq_iInf_iSup_of_nat] at hnot
  have hnot' : ¬ ∀ N : ℕ, ∃ n ≥ N, ω ∈ bmBadLevel m n := by
    intro hall; apply hnot
    exact Set.mem_iInter.mpr fun N =>
      let ⟨n, hn, hmem⟩ := hall N
      Set.mem_iUnion.mpr ⟨n, Set.mem_iUnion.mpr ⟨hn, hmem⟩⟩
  push Not at hnot'
  obtain ⟨N, hN⟩ := hnot'
  refine Filter.eventually_atTop.mpr ⟨N, fun n hn k hk => ?_⟩
  by_contra hgt
  push Not at hgt
  exact hN n hn (Set.mem_iUnion₂.mpr ⟨k, Finset.mem_range.mpr hk, hgt⟩)

private noncomputable def bmTerm (m n : ℕ) (t : ℝ) (ω : BMΩ) : ℝ :=
  ∑ k ∈ Finset.range (2 ^ n), ω (m, n + 1, k) * schauder n k t

private lemma bmTerm_abs_le {m n : ℕ} {t : ℝ} {ω : BMΩ} {C : ℝ} (hC : 0 ≤ C)
    (hb : ∀ k < 2 ^ n, |ω (m, n + 1, k)| ≤ C) :
    |bmTerm m n t ω| ≤ C * (((2 : ℝ) ^ n).sqrt⁻¹ * (1 / 2)) := by
  unfold bmTerm
  by_cases hex : ∃ k ∈ Finset.range (2 ^ n), schauder n k t ≠ 0
  · obtain ⟨k, hk, hne⟩ := hex
    rw [Finset.sum_eq_single k]
    · rw [abs_mul, abs_of_nonneg (schauder_nonneg n k t)]
      exact mul_le_mul (hb k (Finset.mem_range.mp hk)) (schauder_le n k t)
        (schauder_nonneg n k t) hC
    · intro k' _ hk'
      rw [schauder_disjoint n k k' t (Ne.symm hk') hne, mul_zero]
    · intro hna; exact absurd hk hna
  · push Not at hex
    have hzero : ∑ k ∈ Finset.range (2 ^ n), ω (m, n + 1, k) * schauder n k t = 0 :=
      Finset.sum_eq_zero fun k hk => by rw [hex k hk, mul_zero]
    rw [hzero, abs_zero]
    positivity

private lemma sqrt_two_pow (n : ℕ) : Real.sqrt ((2 : ℝ) ^ n) = (Real.sqrt 2) ^ n := by
  induction n with
  | zero => simp
  | succ m ih => rw [pow_succ, pow_succ, Real.sqrt_mul (by positivity), ih]

private lemma summable_bmMajorant :
    Summable (fun n : ℕ => ((n : ℝ) + 1) * ((2 : ℝ) ^ n).sqrt⁻¹) := by
  have hr : ‖(Real.sqrt 2)⁻¹‖ < 1 := by
    rw [Real.norm_eq_abs, abs_of_nonneg (by positivity)]
    exact inv_lt_one_of_one_lt₀ (by
      have : (1 : ℝ) < Real.sqrt 2 := by
        rw [← Real.sqrt_one]; exact Real.sqrt_lt_sqrt (by norm_num) (by norm_num)
      exact this)
  have h1 : Summable (fun n : ℕ => (n : ℝ) * (Real.sqrt 2)⁻¹ ^ n) := by
    simpa using summable_pow_mul_geometric_of_norm_lt_one 1 hr
  have h2 : Summable (fun n : ℕ => (Real.sqrt 2)⁻¹ ^ n) :=
    summable_geometric_of_lt_one (by positivity) (by
      rw [Real.norm_eq_abs, abs_of_nonneg (by positivity)] at hr; exact hr)
  refine (h1.add h2).congr fun n => ?_
  have hsq : ((2 : ℝ) ^ n).sqrt⁻¹ = (Real.sqrt 2)⁻¹ ^ n := by
    rw [sqrt_two_pow, inv_pow]
  rw [hsq]; ring

private noncomputable def bmBlockPartial (m N : ℕ) (t : ℝ) (ω : BMΩ) : ℝ :=
  bmGood.indicator (fun ω' => ω' (m, 0, 0) * t + ∑ n ∈ Finset.range N, bmTerm m n t ω') ω

private noncomputable def bmBlock (m : ℕ) (t : ℝ) (ω : BMΩ) : ℝ :=
  bmGood.indicator (fun ω' => ω' (m, 0, 0) * t + ∑' n, bmTerm m n t ω') ω

private lemma tendsto_bmBlockPartial (m : ℕ) (t : ℝ) (ω : BMΩ) :
    Tendsto (fun N => bmBlockPartial m N t ω) atTop (𝓝 (bmBlock m t ω)) := by
  unfold bmBlockPartial bmBlock
  by_cases hω : ω ∈ bmGood
  · simp only [Set.indicator_of_mem hω]
    apply Tendsto.const_add
    have hbd := bmGood_eventually_bound hω m
    have hsum : Summable (fun n => bmTerm m n t ω) := by
      refine Summable.of_norm_bounded_eventually (g := fun n => ((n : ℝ) + 1) * ((2 : ℝ) ^ n).sqrt⁻¹)
        summable_bmMajorant ?_
      filter_upwards [Nat.cofinite_eq_atTop.symm ▸ hbd] with n hn
      rw [Real.norm_eq_abs]
      calc |bmTerm m n t ω|
          ≤ 2 * ((n : ℝ) + 1) * (((2 : ℝ) ^ n).sqrt⁻¹ * (1 / 2)) :=
              bmTerm_abs_le (by positivity) hn
        _ = ((n : ℝ) + 1) * ((2 : ℝ) ^ n).sqrt⁻¹ := by ring
    exact hsum.hasSum.tendsto_sum_nat
  · simp only [Set.indicator_of_notMem hω]
    exact tendsto_const_nhds

private lemma continuous_bmBlock (m : ℕ) (ω : BMΩ) : Continuous (fun t : ℝ => bmBlock m t ω) := by
  unfold bmBlock
  by_cases hω : ω ∈ bmGood
  · simp only [Set.indicator_of_mem hω]
    refine (continuous_const.mul continuous_id).add ?_
    have hbd := bmGood_eventually_bound hω m
    have hunif : TendstoUniformlyOn (fun N t => ∑ n ∈ Finset.range N, bmTerm m n t ω)
        (fun t => ∑' n, bmTerm m n t ω) atTop Set.univ := by
      refine tendstoUniformlyOn_tsum_nat_eventually summable_bmMajorant ?_
      filter_upwards [hbd] with n hn t _
      rw [Real.norm_eq_abs]
      calc |bmTerm m n t ω|
          ≤ 2 * ((n : ℝ) + 1) * (((2 : ℝ) ^ n).sqrt⁻¹ * (1 / 2)) :=
              bmTerm_abs_le (by positivity) hn
        _ = ((n : ℝ) + 1) * ((2 : ℝ) ^ n).sqrt⁻¹ := by ring
    rw [← continuousOn_univ]
    refine hunif.continuousOn (Frequently.of_forall fun N => ?_)
    refine continuousOn_finsetSum _ fun n _ => ?_
    refine continuousOn_finsetSum _ fun k _ => ?_
    exact (continuous_const.mul (continuous_schauder n k)).continuousOn
  · simp only [Set.indicator_of_notMem hω]
    exact continuous_const

private lemma bmBlock_zero (m : ℕ) (ω : BMΩ) : bmBlock m 0 ω = 0 := by
  unfold bmBlock
  by_cases hω : ω ∈ bmGood
  · simp only [Set.indicator_of_mem hω]
    have h0 : ∀ n, bmTerm m n 0 ω = 0 := fun n =>
      Finset.sum_eq_zero fun k _ => by rw [schauder_zero, mul_zero]
    simp [h0]
  · simp [Set.indicator_of_notMem hω]

private lemma measurable_bmTerm (m n : ℕ) (t : ℝ) : Measurable (bmTerm m n t) :=
  Finset.measurable_sum (M := ℝ) _ fun _k _ => (measurable_pi_apply _).mul measurable_const

private lemma measurable_bmBlockPartial (m N : ℕ) (t : ℝ) :
    Measurable (bmBlockPartial m N t) := by
  unfold bmBlockPartial
  refine Measurable.indicator ?_ measurableSet_bmGood
  have h1 : Measurable (fun ω' : BMΩ => ω' (m, 0, 0) * t) :=
    (measurable_pi_apply _).mul measurable_const
  have h2 : Measurable (fun ω' : BMΩ => ∑ n ∈ Finset.range N, bmTerm m n t ω') :=
    Finset.measurable_sum (M := ℝ) _ fun n _ => measurable_bmTerm m n t
  exact h1.add h2

private lemma measurable_bmBlock (m : ℕ) (t : ℝ) : Measurable (bmBlock m t) :=
  measurable_of_tendsto_metrizable (fun N => measurable_bmBlockPartial m N t)
    (tendsto_pi_nhds.mpr fun ω => tendsto_bmBlockPartial m t ω)

private def clamp01 (j : ℕ) (t : ℝ) : ℝ := max 0 (min 1 (t - (j : ℝ)))

private lemma continuous_clamp01 (j : ℕ) : Continuous (clamp01 j) := by
  unfold clamp01; fun_prop

private lemma clamp01_bounds (j : ℕ) (t : ℝ) : 0 ≤ clamp01 j t ∧ clamp01 j t ≤ 1 :=
  ⟨le_max_left _ _, max_le (by norm_num) (min_le_left _ _)⟩

private lemma clamp01_eq_zero {j : ℕ} {t : ℝ} (h : t ≤ j) : clamp01 j t = 0 := by
  unfold clamp01
  exact max_eq_left ((min_le_right _ _).trans (by linarith))

private lemma sum_min_clamp01 (M : ℕ) {s t : ℝ} (hs0 : 0 ≤ s) (hsM : s ≤ M)
    (ht0 : 0 ≤ t) (_htM : t ≤ M) :
    ∑ j ∈ Finset.range M, min (clamp01 j s) (clamp01 j t) = min s t := by
  have hclamp_min : ∀ j, min (clamp01 j s) (clamp01 j t) = clamp01 j (min s t) := by
    intro j
    rcases le_total s t with hst | hts
    · rw [min_eq_left hst, min_eq_left]
      unfold clamp01; gcongr
    · rw [min_eq_right hts, min_eq_right]
      unfold clamp01; gcongr
  simp_rw [hclamp_min]
  have hx0 : 0 ≤ min s t := le_min hs0 ht0
  have hxM : min s t ≤ M := (min_le_left _ _).trans hsM
  generalize min s t = x at hx0 hxM ⊢
  clear hclamp_min hs0 hsM ht0 _htM s t
  induction M generalizing x with
  | zero => simp only [Finset.range_zero, Finset.sum_empty, Nat.cast_zero] at hxM ⊢; linarith
  | succ m ih =>
    rw [Finset.sum_range_succ]
    by_cases hxm : x ≤ m
    · rw [clamp01_eq_zero hxm, add_zero]; exact ih x hx0 hxm
    · push Not at hxm
      have hsum_m : ∑ j ∈ Finset.range m, clamp01 j x = m := by
        have h1 : ∀ j ∈ Finset.range m, clamp01 j x = 1 := fun j hj => by
          have hj1 : (j : ℝ) + 1 ≤ (m : ℝ) := by exact_mod_cast Nat.succ_le_of_lt (Finset.mem_range.mp hj)
          unfold clamp01
          rw [min_eq_left (by linarith), max_eq_right (by norm_num : (0 : ℝ) ≤ 1)]
        rw [Finset.sum_congr rfl h1]; simp
      have hlast : clamp01 m x = x - m := by
        unfold clamp01
        have hx1 : x - m ≤ 1 := by push_cast at hxM; linarith
        rw [min_eq_right hx1, max_eq_right (by linarith)]
      rw [hsum_m, hlast]; ring

private noncomputable def bmB (t : NNReal) (ω : BMΩ) : ℝ :=
  ∑ j ∈ Finset.range (Nat.floor (t : ℝ) + 1), bmBlock j (clamp01 j (t : ℝ)) ω

private lemma bmB_eq_sum {M : ℕ} {t : NNReal} (ht : (t : ℝ) ≤ M) (ω : BMΩ) :
    bmB t ω = ∑ j ∈ Finset.range M, bmBlock j (clamp01 j (t : ℝ)) ω := by
  unfold bmB
  have h1 : ∀ j, Nat.floor (t : ℝ) + 1 ≤ j → bmBlock j (clamp01 j (t : ℝ)) ω = 0 := by
    intro j hj
    have hle : (t : ℝ) ≤ (j : ℝ) := by
      have : (t : ℝ) < (Nat.floor (t : ℝ) : ℝ) + 1 := Nat.lt_floor_add_one _
      have hj' : (Nat.floor (t : ℝ) : ℝ) + 1 ≤ (j : ℝ) := by exact_mod_cast hj
      linarith
    rw [clamp01_eq_zero hle, bmBlock_zero]
  by_cases hM : Nat.floor (t : ℝ) + 1 ≤ M
  · exact (Finset.sum_subset (Finset.range_mono hM) fun j _ hnot =>
      h1 j (by simp only [Finset.mem_range, not_lt] at hnot; exact hnot))
  · push Not at hM
    have hM' : M ≤ Nat.floor (t : ℝ) + 1 := le_of_lt hM
    exact (Finset.sum_subset (Finset.range_mono hM') fun j _ hnot => by
      have hj : M ≤ j := by simp only [Finset.mem_range, not_lt] at hnot; exact hnot
      have hle : (t : ℝ) ≤ (j : ℝ) := ht.trans (by exact_mod_cast hj)
      rw [clamp01_eq_zero hle, bmBlock_zero]).symm

private lemma bmB_zero (ω : BMΩ) : bmB 0 ω = 0 := by
  rw [bmB_eq_sum (M := 0) (by simp)]; simp

private lemma continuous_bmB (ω : BMΩ) : Continuous (fun t : NNReal => bmB t ω) := by
  rw [continuous_iff_continuousAt]
  intro t₀
  set M : ℕ := Nat.floor (t₀ : ℝ) + 2
  have hlt : (t₀ : ℝ) < (M : ℝ) := by
    have := Nat.lt_floor_add_one (t₀ : ℝ)
    push_cast [M]; linarith
  have hev : (fun t : NNReal => bmB t ω) =ᶠ[𝓝 t₀]
      (fun t : NNReal => ∑ j ∈ Finset.range M, bmBlock j (clamp01 j (t : ℝ)) ω) := by
    have hopen : IsOpen {t : NNReal | (t : ℝ) < (M : ℝ)} :=
      isOpen_lt NNReal.continuous_coe continuous_const
    filter_upwards [hopen.mem_nhds hlt] with t ht
    exact bmB_eq_sum (le_of_lt ht) ω
  refine ContinuousAt.congr ?_ hev.symm
  refine Continuous.continuousAt ?_
  rw [← continuousOn_univ]
  refine continuousOn_finsetSum _ fun j _ => ?_
  exact ((continuous_bmBlock j ω).comp ((continuous_clamp01 j).comp NNReal.continuous_coe)).continuousOn

private lemma measurable_bmB (t : NNReal) : Measurable (bmB t) := by
  unfold bmB
  exact Finset.measurable_sum (M := ℝ) _ fun j _ => measurable_bmBlock j _

private lemma bmP_integral_linear_exp (F : Finset BMIdx) (c : BMIdx → ℝ) :
    ∫ ω, Complex.exp (((∑ idx ∈ F, c idx * ω idx : ℝ) : ℂ) * Complex.I) ∂bmP =
      Complex.exp (-((∑ idx ∈ F, (c idx) ^ 2 : ℝ) : ℂ) / 2) := by
  let g : (F → ℝ) → ℂ := fun x => ∏ idx : F, Complex.exp (((c idx.1 * x idx : ℝ) : ℂ) * Complex.I)
  have hfg : ∀ ω : BMΩ, Complex.exp (((∑ idx ∈ F, c idx * ω idx : ℝ) : ℂ) * Complex.I) =
      g (F.restrict ω) := by
    intro ω
    dsimp [g]
    rw [← Complex.exp_sum, ← Finset.sum_mul, ← Complex.ofReal_sum]
    congr 3
    exact (Finset.sum_attach F (fun idx => c idx * ω idx)).symm
  simp_rw [hfg]
  have hmeas_g : Measurable g := by
    dsimp [g]
    refine Finset.measurable_prod _ fun idx _ => ?_
    have : Measurable (fun x : F → ℝ => c idx.1 * x idx) :=
      measurable_const.mul (measurable_pi_apply idx)
    exact Complex.continuous_exp.measurable.comp
      ((Complex.continuous_ofReal.measurable.comp this).mul measurable_const)
  unfold bmP
  rw [integral_restrict_infinitePi (fun _ : BMIdx => gaussianReal 0 1) hmeas_g.aestronglyMeasurable]
  dsimp [g]
  rw [← Finset.univ_eq_attach,
    integral_fintype_prod_eq_prod (f := fun (idx : F) (y : ℝ) =>
      Complex.exp (((c idx.1 * y : ℝ) : ℂ) * Complex.I))]
  have h1 : ∀ idx : F, ∫ y : ℝ, Complex.exp (((c idx.1 * y : ℝ) : ℂ) * Complex.I) ∂gaussianReal 0 1 =
      Complex.exp (-(((c idx.1) ^ 2 : ℝ) : ℂ) / 2) := by
    intro idx
    have hcf := charFun_gaussianReal (μ := 0) (v := 1) (c idx.1)
    rw [charFun_apply_real] at hcf
    have hlhs : (fun y : ℝ => Complex.exp (((c idx.1 * y : ℝ) : ℂ) * Complex.I)) =
        (fun y : ℝ => Complex.exp (↑(c idx.1) * ↑y * Complex.I)) := by
      ext y; push_cast; rfl
    have hrhs : Complex.exp (↑(c idx.1) * ↑(0 : ℝ) * Complex.I - ↑(1 : NNReal) * ↑(c idx.1) ^ 2 / 2) =
        Complex.exp (-(((c idx.1) ^ 2 : ℝ) : ℂ) / 2) := by
      congr 1; push_cast; ring
    rw [hlhs, ← hrhs]
    simpa only [Complex.ofReal_mul] using hcf
  simp_rw [h1, ← Complex.exp_sum]
  congr 1
  rw [← Finset.sum_div, Finset.sum_neg_distrib, ← Complex.ofReal_sum]
  congr 3
  exact Finset.sum_attach F (fun idx => (c idx) ^ 2)

private lemma charFunDual_projectiveFamily (I : Finset NNReal) (L : StrongDual ℝ (I → ℝ)) :
    charFunDual (BrownianReal.projectiveFamily I) L =
      Complex.exp (-((∑ s : I, ∑ t : I,
        L (Pi.single s 1) * L (Pi.single t 1) * min (s.1 : ℝ) (t.1 : ℝ) : ℝ) : ℂ) / 2) := by
  rw [IsGaussian.charFunDual_eq]
  have hmean : (BrownianReal.projectiveFamily I)[L] = 0 := by
    have := L.integral_comp_id_comm (IsGaussian.integrable_id (μ := BrownianReal.projectiveFamily I))
    rw [BrownianReal.integral_id_projectiveFamily, map_zero] at this
    exact this
  let a : I → ℝ := fun s => L (Pi.single s 1)
  have hL_eq : (L : (I → ℝ) → ℝ) = fun x => ∑ s : I, a s * x s := by
    ext x
    conv_lhs => rw [← Finset.univ_sum_single x]
    rw [map_sum]
    refine Finset.sum_congr rfl fun s _ => ?_
    have : Pi.single s (x s) = (x s) • Pi.single s (1 : ℝ) := by
      ext t; by_cases h : t = s <;> simp [h]
    rw [this, map_smul, smul_eq_mul, mul_comm]
  have hmem : ∀ s : I, MemLp (fun x : I → ℝ => a s * x s) 2 (BrownianReal.projectiveFamily I) := by
    intro s
    exact (IsGaussian.hasGaussianLaw_id (μ := BrownianReal.projectiveFamily I) |>.eval s).memLp_two.const_mul (a s)
  have hmem_sum : MemLp (fun x : I → ℝ => ∑ t : I, a t * x t) 2 (BrownianReal.projectiveFamily I) := by
    rw [← hL_eq]
    exact IsGaussian.memLp_dual (BrownianReal.projectiveFamily I) L 2 (by simp)
  have hvar : Var[L; BrownianReal.projectiveFamily I] =
      ∑ s : I, ∑ t : I, a s * a t * min (s.1 : ℝ) (t.1 : ℝ) := by
    rw [hL_eq, ← covariance_self (Measurable.aemeasurable (by fun_prop))]
    rw [covariance_fun_sum_left (fun s => hmem s) hmem_sum]
    refine Finset.sum_congr rfl fun s _ => ?_
    rw [covariance_fun_sum_right (fun t => hmem t) (hmem s)]
    refine Finset.sum_congr rfl fun t _ => ?_
    rw [covariance_const_mul_left, covariance_const_mul_right,
      BrownianReal.covariance_eval_projectiveFamily]
    simp [mul_assoc]
  rw [integral_complex_ofReal, hmean, hvar]
  simp [a, neg_div]

private lemma tendsto_finset_sum_real {α : Type*} (s : Finset α) (f : α → ℕ → ℝ) (g : α → ℝ)
    (hf : ∀ i ∈ s, Tendsto (f i) atTop (𝓝 (g i))) :
    Tendsto (fun N => ∑ i ∈ s, f i N) atTop (𝓝 (∑ i ∈ s, g i)) := by
  classical
  induction s using Finset.induction_on with
  | empty => simp
  | @insert x s' hx ih =>
    simp_rw [Finset.sum_insert hx]
    exact (hf x (Finset.mem_insert_self x s')).add
      (ih fun i hi => hf i (Finset.mem_insert_of_mem hi))

private lemma bmB_isPreBrownianReal : IsPreBrownianReal bmB bmP := by
  refine ⟨fun I => ?_⟩
  have hmeas_res : Measurable (fun ω : BMΩ => I.restrict (bmB · ω)) :=
    Measurable.of_eval fun t => measurable_bmB t.1
  refine ⟨hmeas_res.aemeasurable, ?_⟩
  apply Measure.ext_of_charFunDual
  ext L
  have hcf_meas : AEStronglyMeasurable
      (fun v : I → ℝ => Complex.exp (((L v : ℝ) : ℂ) * Complex.I))
      (bmP.map (fun ω : BMΩ => I.restrict (bmB · ω))) :=
    (Complex.continuous_exp.measurable.comp
      ((Complex.continuous_ofReal.measurable.comp L.continuous.measurable).mul
        measurable_const)).aestronglyMeasurable
  rw [charFunDual_apply, integral_map hmeas_res.aemeasurable hcf_meas]
  rw [charFunDual_projectiveFamily]
  set M : ℕ := I.sup (fun t => Nat.floor (t : ℝ) + 1)
  have hI_le : ∀ t ∈ I, (t : ℝ) ≤ (M : ℝ) := by
    intro t ht
    have h1 : Nat.floor (t : ℝ) + 1 ≤ M :=
      Finset.le_sup (f := fun u : NNReal => Nat.floor (u : ℝ) + 1) ht
    have h2 : (t : ℝ) < (Nat.floor (t : ℝ) : ℝ) + 1 := Nat.lt_floor_add_one _
    have h3 : (Nat.floor (t : ℝ) : ℝ) + 1 ≤ (M : ℝ) := by exact_mod_cast h1
    linarith
  let a : I → ℝ := fun s => L (Pi.single s 1)
  have hL_apply : ∀ x : I → ℝ, L x = ∑ s : I, a s * x s := by
    intro x
    conv_lhs => rw [← Finset.univ_sum_single x]
    rw [map_sum]
    refine Finset.sum_congr rfl fun s _ => ?_
    have : Pi.single s (x s) = (x s) • Pi.single s (1 : ℝ) := by
      ext t; by_cases h : t = s <;> simp [h]
    rw [this, map_smul, smul_eq_mul, mul_comm]
  let Bapprox : ℕ → NNReal → BMΩ → ℝ := fun N t ω =>
    ∑ j ∈ Finset.range M, (ω (j, 0, 0) * clamp01 j (t : ℝ) + ∑ n ∈ Finset.range N, bmTerm j n (clamp01 j (t : ℝ)) ω)
  let fN : ℕ → BMΩ → ℂ := fun N ω =>
    Complex.exp (((L (I.restrict (Bapprox N · ω)) : ℝ) : ℂ) * Complex.I)
  have hfN_tendsto_ae : ∀ᵐ ω ∂bmP,
      Tendsto (fun N => fN N ω) atTop (𝓝 (Complex.exp (((L (I.restrict (bmB · ω)) : ℝ) : ℂ) * Complex.I))) := by
    filter_upwards [ae_iff.mpr bmP_bmGood_compl] with ω hω
    have hωg : ω ∈ bmGood := by simpa using hω
    dsimp [fN]
    refine (Complex.continuous_exp.tendsto _).comp ?_
    refine ((Complex.continuous_ofReal.tendsto _).comp ?_).mul_const Complex.I
    refine (L.continuous.tendsto _).comp ?_
    rw [tendsto_pi_nhds]
    intro t
    change Tendsto (fun N => Bapprox N t.1 ω) atTop (𝓝 (bmB t.1 ω))
    rw [bmB_eq_sum (hI_le t.1 t.2)]
    refine tendsto_finset_sum_real _ _ _ fun j _ => ?_
    have hconv := tendsto_bmBlockPartial j (clamp01 j (t.1 : ℝ)) ω
    unfold bmBlockPartial at hconv
    simpa [Set.indicator_of_mem hωg] using hconv
  have hfN_int : Tendsto (fun N => ∫ ω, fN N ω ∂bmP) atTop
      (𝓝 (∫ ω, Complex.exp (((L (I.restrict (bmB · ω)) : ℝ) : ℂ) * Complex.I) ∂bmP)) := by
    refine tendsto_integral_of_dominated_convergence (fun _ => (1 : ℝ)) ?_ (integrable_const 1) ?_ hfN_tendsto_ae
    · intro N
      have hmeas_B : Measurable (fun ω : BMΩ => I.restrict (Bapprox N · ω)) := by
        refine Measurable.of_eval fun t => Finset.measurable_sum (M := ℝ) _ fun j _ => ?_
        have h1 : Measurable (fun ω : BMΩ => ω (j, 0, 0) * clamp01 j (t.1 : ℝ)) :=
          (measurable_pi_apply _).mul measurable_const
        have h2 : Measurable (fun ω : BMΩ => ∑ n ∈ Finset.range N, bmTerm j n (clamp01 j (t.1 : ℝ)) ω) :=
          Finset.measurable_sum (M := ℝ) _ fun n _ => measurable_bmTerm j n _
        exact h1.add h2
      exact (Complex.continuous_exp.measurable.comp
        ((Complex.continuous_ofReal.measurable.comp (L.continuous.measurable.comp hmeas_B)).mul
          measurable_const)).aestronglyMeasurable
    · intro N
      filter_upwards with ω
      dsimp [fN]
      rw [Complex.norm_exp_ofReal_mul_I]
  let Fset : ℕ → Finset BMIdx := fun N =>
    (Finset.range M).biUnion fun j =>
      insert (j, 0, 0) ((Finset.range N).biUnion fun n =>
        (Finset.range (2 ^ n)).image fun k => (j, n + 1, k))
  let coeff : BMIdx → ℝ := fun idx =>
    match idx with
    | (j, 0, 0) => ∑ s : I, a s * clamp01 j (s.1 : ℝ)
    | (j, n + 1, k) => ∑ s : I, a s * schauder n k (clamp01 j (s.1 : ℝ))
    | _ => 0
  have hsum_F : ∀ N (f : BMIdx → ℝ),
      ∑ idx ∈ Fset N, f idx =
        ∑ j ∈ Finset.range M,
          (f (j, 0, 0) + ∑ n ∈ Finset.range N, ∑ k ∈ Finset.range (2 ^ n), f (j, n + 1, k)) := by
    intro N f
    dsimp [Fset]
    rw [Finset.sum_biUnion]
    · refine Finset.sum_congr rfl fun j _ => ?_
      rw [Finset.sum_insert]
      · congr 1
        rw [Finset.sum_biUnion]
        · refine Finset.sum_congr rfl fun n _ => ?_
          rw [Finset.sum_image]
          intro k₁ _ k₂ _ heq; exact (Prod.mk.inj (Prod.mk.inj heq).2).2
        · intro n₁ _ n₂ _ hne
          dsimp [Function.onFun]
          rw [Finset.disjoint_left]
          intro idx h1 h2
          rcases Finset.mem_image.mp h1 with ⟨k₁, _, rfl⟩
          rcases Finset.mem_image.mp h2 with ⟨k₂, _, heq⟩
          exact hne (Nat.succ.inj (Prod.mk.inj (Prod.mk.inj heq).2).1).symm
      · intro hmem
        rcases Finset.mem_biUnion.mp hmem with ⟨n, _, hmem'⟩
        rcases Finset.mem_image.mp hmem' with ⟨k, _, heq⟩
        exact Nat.succ_ne_zero n (Prod.mk.inj (Prod.mk.inj heq).2).1
    · intro j₁ _ j₂ _ hne
      dsimp [Function.onFun]
      rw [Finset.disjoint_left]
      intro idx h1 h2
      have hfst1 : idx.1 = j₁ := by
        rcases Finset.mem_insert.mp h1 with rfl | h1'
        · rfl
        · rcases Finset.mem_biUnion.mp h1' with ⟨n, _, h1''⟩
          rcases Finset.mem_image.mp h1'' with ⟨k, _, rfl⟩
          rfl
      have hfst2 : idx.1 = j₂ := by
        rcases Finset.mem_insert.mp h2 with rfl | h2'
        · rfl
        · rcases Finset.mem_biUnion.mp h2' with ⟨n, _, h2''⟩
          rcases Finset.mem_image.mp h2'' with ⟨k, _, rfl⟩
          rfl
      exact hne (hfst1.symm.trans hfst2)
  have hfN_eq : ∀ N ω, L (I.restrict (Bapprox N · ω)) = ∑ idx ∈ Fset N, coeff idx * ω idx := by
    intro N ω
    rw [hL_apply, hsum_F]
    dsimp [Bapprox, bmTerm, coeff, Finset.restrict]
    simp_rw [Finset.mul_sum]
    rw [Finset.sum_comm]
    refine Finset.sum_congr rfl fun j _ => ?_
    simp_rw [mul_add, Finset.sum_add_distrib, Finset.sum_mul]
    congr 1
    · refine Finset.sum_congr rfl fun s _ => by ring
    · simp_rw [Finset.mul_sum]
      rw [Finset.sum_comm]
      refine Finset.sum_congr rfl fun n _ => ?_
      rw [Finset.sum_comm]
      refine Finset.sum_congr rfl fun k _ => ?_
      refine Finset.sum_congr rfl fun s _ => by ring
  have hvarN_eq : ∀ N, ∑ idx ∈ Fset N, (coeff idx) ^ 2 =
      ∑ s : I, ∑ t : I, a s * a t *
        ∑ j ∈ Finset.range M, dyadicCov N (clamp01 j (s.1 : ℝ)) (clamp01 j (t.1 : ℝ)) := by
    intro N
    rw [hsum_F]
    dsimp only [coeff]
    have hsq_sum : ∀ (g : I → ℝ), (∑ s : I, a s * g s) ^ 2 = ∑ s : I, ∑ t : I, a s * a t * (g s * g t) := by
      intro g
      rw [sq, Finset.sum_mul]
      refine Finset.sum_congr rfl fun s _ => ?_
      rw [Finset.mul_sum]
      refine Finset.sum_congr rfl fun t _ => by ring
    simp_rw [hsq_sum]
    have hinner : ∀ j ∈ Finset.range M,
        (∑ s : I, ∑ t : I, a s * a t * (clamp01 j (s.1 : ℝ) * clamp01 j (t.1 : ℝ))) +
        ∑ n ∈ Finset.range N, ∑ k ∈ Finset.range (2 ^ n),
          ∑ s : I, ∑ t : I, a s * a t * (schauder n k (clamp01 j (s.1 : ℝ)) * schauder n k (clamp01 j (t.1 : ℝ))) =
        ∑ s : I, ∑ t : I, a s * a t * dyadicCov N (clamp01 j (s.1 : ℝ)) (clamp01 j (t.1 : ℝ)) := by
      intro j _
      have hswap : ∑ n ∈ Finset.range N, ∑ k ∈ Finset.range (2 ^ n),
            ∑ s : I, ∑ t : I, a s * a t * (schauder n k (clamp01 j (s.1 : ℝ)) * schauder n k (clamp01 j (t.1 : ℝ))) =
          ∑ s : I, ∑ t : I, ∑ n ∈ Finset.range N, ∑ k ∈ Finset.range (2 ^ n),
            a s * a t * (schauder n k (clamp01 j (s.1 : ℝ)) * schauder n k (clamp01 j (t.1 : ℝ))) := by
        calc _ = ∑ n ∈ Finset.range N, ∑ s : I, ∑ k ∈ Finset.range (2 ^ n), ∑ t : I,
                  a s * a t * (schauder n k (clamp01 j (s.1 : ℝ)) * schauder n k (clamp01 j (t.1 : ℝ))) :=
                Finset.sum_congr rfl fun n _ => Finset.sum_comm
          _ = ∑ s : I, ∑ n ∈ Finset.range N, ∑ k ∈ Finset.range (2 ^ n), ∑ t : I,
                  a s * a t * (schauder n k (clamp01 j (s.1 : ℝ)) * schauder n k (clamp01 j (t.1 : ℝ))) :=
                Finset.sum_comm
          _ = ∑ s : I, ∑ n ∈ Finset.range N, ∑ t : I, ∑ k ∈ Finset.range (2 ^ n),
                  a s * a t * (schauder n k (clamp01 j (s.1 : ℝ)) * schauder n k (clamp01 j (t.1 : ℝ))) :=
                Finset.sum_congr rfl fun s _ => Finset.sum_congr rfl fun n _ => Finset.sum_comm
          _ = _ := Finset.sum_congr rfl fun s _ => Finset.sum_comm
      rw [hswap, ← Finset.sum_add_distrib]
      refine Finset.sum_congr rfl fun s _ => ?_
      rw [← Finset.sum_add_distrib]
      refine Finset.sum_congr rfl fun t _ => ?_
      simp_rw [← Finset.mul_sum]
      rw [← mul_add]
      congr 1
      exact dyadicCov_eq_sum N (clamp01_bounds j _).1 (clamp01_bounds j _).2
        (clamp01_bounds j _).1 (clamp01_bounds j _).2
    rw [Finset.sum_congr rfl hinner]
    calc ∑ j ∈ Finset.range M, ∑ s : I, ∑ t : I,
            a s * a t * dyadicCov N (clamp01 j (s.1 : ℝ)) (clamp01 j (t.1 : ℝ))
        = ∑ s : I, ∑ j ∈ Finset.range M, ∑ t : I,
            a s * a t * dyadicCov N (clamp01 j (s.1 : ℝ)) (clamp01 j (t.1 : ℝ)) := Finset.sum_comm
      _ = ∑ s : I, ∑ t : I, ∑ j ∈ Finset.range M,
            a s * a t * dyadicCov N (clamp01 j (s.1 : ℝ)) (clamp01 j (t.1 : ℝ)) :=
            Finset.sum_congr rfl fun s _ => Finset.sum_comm
      _ = _ := Finset.sum_congr rfl fun s _ => Finset.sum_congr rfl fun t _ => (Finset.mul_sum _ _ _).symm
  have hfN_exact : ∀ N, ∫ ω, fN N ω ∂bmP =
      Complex.exp (-((∑ s : I, ∑ t : I, a s * a t *
        ∑ j ∈ Finset.range M, dyadicCov N (clamp01 j (s.1 : ℝ)) (clamp01 j (t.1 : ℝ)) : ℝ) : ℂ) / 2) := by
    intro N
    dsimp [fN]
    simp_rw [hfN_eq N]
    rw [bmP_integral_linear_exp (Fset N) coeff, hvarN_eq N]
    rfl
  have hfN_lim : Tendsto (fun N => ∫ ω, fN N ω ∂bmP) atTop
      (𝓝 (Complex.exp (-((∑ s : I, ∑ t : I, a s * a t * min (s.1 : ℝ) (t.1 : ℝ) : ℝ) : ℂ) / 2))) := by
    simp_rw [hfN_exact]
    refine (Complex.continuous_exp.tendsto _).comp ?_
    refine ((Complex.continuous_ofReal.tendsto _).comp ?_).neg.div_const 2
    refine tendsto_finset_sum_real _ _ _ fun s _ => tendsto_finset_sum_real _ _ _ fun t _ => ?_
    have hsum_lim : Tendsto
        (fun N => ∑ j ∈ Finset.range M, dyadicCov N (clamp01 j (s.1 : ℝ)) (clamp01 j (t.1 : ℝ)))
        atTop (𝓝 (min (s.1 : ℝ) (t.1 : ℝ))) := by
      rw [← sum_min_clamp01 M s.1.coe_nonneg (hI_le s.1 s.2) t.1.coe_nonneg (hI_le t.1 t.2)]
      exact tendsto_finset_sum_real _ _ _ fun j _ =>
        tendsto_dyadicCov (clamp01_bounds j _).1 (clamp01_bounds j _).2
          (clamp01_bounds j _).1 (clamp01_bounds j _).2
    exact hsum_lim.const_mul (a s * a t)
  exact tendsto_nhds_unique hfN_int hfN_lim

private noncomputable def bmFiltration :
    MeasureTheory.Filtration NNReal (inferInstance : MeasurableSpace BMΩ) where
  seq s := ⨆ (t : NNReal) (_ : t ≤ s), MeasurableSpace.comap (bmB t) inferInstance
  mono' _ _ hst := iSup₂_mono' fun t ht => ⟨t, ht.trans hst, le_rfl⟩
  le' _s := iSup₂_le fun t _ => (measurable_bmB t).comap_le

/-- Non-vacuity of `IsFiltrationBrownian` in Mathlib `v4.36.0`:
    Parts 2a and 3d quantify over a provably inhabited class of continuous-time
    Brownian filtered probability spaces. -/
theorem witness_exists_filtration_brownian :
    ∃ (Ω : Type) (mΩ : MeasurableSpace Ω) (P : MeasureTheory.Measure Ω)
      (ℱ : MeasureTheory.Filtration NNReal mΩ) (B : NNReal → Ω → ℝ),
      IsFiltrationBrownian B ℱ P := by
  refine ⟨BMΩ, inferInstance, bmP, bmFiltration, bmB, ?_⟩
  refine
    { isProb := inferInstance
      isBrownian := ⟨bmB_isPreBrownianReal, ae_of_all _ continuous_bmB⟩
      continuous_paths := continuous_bmB
      zero_init := bmB_zero
      adapted := fun t =>
        (comap_measurable (bmB t)).mono
          (le_iSup₂ (f := fun u (_ : u ≤ t) => MeasurableSpace.comap (bmB u) inferInstance) t le_rfl)
          le_rfl
      indep_future := fun s => ?_ }
  have hind := bmB_isPreBrownianReal.indepFun_shift s
  have hcomap : MeasurableSpace.comap (fun ω (t : Set.Iic s) => bmB t ω) MeasurableSpace.pi =
      bmFiltration s := by
    change MeasurableSpace.comap (fun ω (t : Set.Iic s) => bmB t ω)
      (⨆ t : Set.Iic s, MeasurableSpace.comap (Function.eval t) inferInstance) = _
    rw [MeasurableSpace.comap_iSup]
    simp_rw [MeasurableSpace.comap_comp]
    dsimp [bmFiltration]
    rw [iSup_subtype']
    rfl
  rw [← hcomap]
  exact hind

/-! ### 4. Concrete `stdNormalCDF` & `europeanPutPrice` Non-Vacuity Witnesses -/

/-- Exact standard normal symmetry at zero: `Φ(0) = 1 / 2`, plus concrete `bsD1`/`bsD2` evaluation. -/
theorem witness_stdNormalCDF_and_bs_params :
    stdNormalCDF 0 = 1 / 2 ∧
    bsD1 1 1 (1 / 2) 1 1 = 1 ∧
    bsD2 1 1 (1 / 2) 1 1 = 0 ∧
    europeanPutPrice 1 1 (1 / 2) 1 1 = Real.exp (-(1 / 2)) * (1 / 2) - stdNormalCDF (-1) := by
  have hcdf0 : stdNormalCDF 0 = 1 / 2 := by
    unfold stdNormalCDF
    have hsym : (gaussianReal 0 1).map (fun x : ℝ => -x) = gaussianReal 0 1 := by
      have hneg := gaussianReal_map_neg (μ := (0 : ℝ)) (v := (1 : NNReal))
      simpa using hneg
    have hici : (gaussianReal 0 1) (Set.Ici (0 : ℝ)) = (gaussianReal 0 1) (Set.Iic (0 : ℝ)) := by
      have hpre : Set.preimage (fun x : ℝ => -x) (Set.Iic (0 : ℝ)) = Set.Ici (0 : ℝ) := by
        ext x; simp
      rw [← hpre, ← Measure.map_apply measurable_neg measurableSet_Iic, hsym]
    have hzero : (gaussianReal 0 1) {(0 : ℝ)} = 0 := by
      rw [gaussianReal_of_var_ne_zero 0 one_ne_zero,
        withDensity_apply _ (measurableSet_singleton 0)]
      exact setLIntegral_measure_zero _ _ Real.volume_singleton
    have hunion : Set.Iic (0 : ℝ) ∪ Set.Ici (0 : ℝ) = Set.univ := by
      ext x; simp
    have hinter : Set.Iic (0 : ℝ) ∩ Set.Ici (0 : ℝ) = {(0 : ℝ)} := by
      ext x; simp [le_antisymm_iff]
    have hadd := measure_union_add_inter (μ := gaussianReal 0 1)
      (s := Set.Iic (0 : ℝ)) (t := Set.Ici (0 : ℝ)) measurableSet_Ici
    rw [hunion, hinter, hici, hzero, add_zero, measure_univ] at hadd
    have hreal := congrArg ENNReal.toReal hadd
    rw [ENNReal.toReal_add (measure_ne_top _ _) (measure_ne_top _ _), ENNReal.toReal_one] at hreal
    change ((gaussianReal 0 1) (Set.Iic 0)).toReal = 1 / 2
    linarith
  have hd1 : bsD1 1 1 (1 / 2) 1 1 = 1 := by
    unfold bsD1; norm_num
  have hd2 : bsD2 1 1 (1 / 2) 1 1 = 0 := by
    unfold bsD2; rw [hd1]; norm_num
  refine ⟨hcdf0, hd1, hd2, ?_⟩
  unfold europeanPutPrice
  rw [hd1, hd2, neg_zero, hcdf0]
  simp only [one_mul, mul_one]

/-! ### 5. SpecGuard Check #4 Triviality Probe -/

example : (0 : Nat) = 0 := by
  fail_if_success (have _ : statementProp := by simp)
  fail_if_success (have _ : ¬ statementProp := by simp)
  rfl

end NonVacuousWitnessConj2
