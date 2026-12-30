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
