-- SPDX-License-Identifier: Apache-2.0
-- @lean-policy: 7
-- @aeneas-crate: xchain-core
-- @aeneas-rev: 7d2dc3990a5947c7769da8ef5e16c028fc49b592
-- @charon-rev: e24d723784bbaf54f33165d3b50ef1fe056de168
-- @rust-source: crates/xchain-core/src/lib.rs

import Aeneas
open Aeneas Aeneas.Std Result ControlFlow Error
set_option linter.dupNamespace false
set_option linter.hashCommand false
set_option linter.unusedVariables false
set_option linter.style.whitespace false
set_option linter.style.setOption false
set_option linter.style.longLine false
set_option linter.internalConstructors false
set_option maxHeartbeats 1000000
set_option maxRecDepth 2048

/-!
# Bidirectional Real-Code Smart-Contract FV (Policy v7 / Aeneas): Cross-Chain Coordination Game Byzantine Pool Solvency

Mechanically extracted via Charon + Aeneas (zero axioms, zero hand-simplified proxies) directly from
Swarm's production cross-chain Coordination Game Solana core:
- `crates/xchain-core/src/lib.rs` (all 47 Rust MIR functions inside `namespace xchain_core`)

Over arbitrary finite sequences (`List XChainAction`) of interleaved `XPayoutPool` liquidity
operations, multi-match tranche locking, optimistic claims, checkpoint superseding, Byzantine
counterparty/local equivocation proofs, terminal certificate settlement, optimistic claim
settlement, and NoCert/Timeout refunds, `statementProp` asserts that every reachable state from
any valid initial cross-chain ledger satisfies:
1. Exact pool locked-tranche parity (`pool.locked_lamports = Σ active locked tranches`) and exact
   global conservation (`pool.free + pool.locked + active stakes + withdrawals + payouts + treasury/prize
   = pool deposits + player stakes`);
2. Late-mirror `WinAll` prevention: every late-mirror claim (`flag_is_late_mirror_claim`) is
   strictly prevented from settling via `plan_settle_xclaim` as `WinAll` or consuming any operator
   float (`tranche_consumed = 0`);
3. Byzantine equivocation slashing integrity: equivocation locks `best_step_count = EQUIVOCATION_FINAL_STEP`,
   blocks `plan_settle_xmatch` bypass, yields order-independent `TimeoutBothForfeit` on dual
   equivocation, and preserves exact pool conservation and `pool.locked` parity;
4. Terminal match immutability & single-disbursement safety: no match in a terminal state
   (`Settled`, `ClaimSettled`, `RefundedNoCert`, `RefundedTimeout`) can ever transition or
   disburse a second time.

Bidirectional campaign (`-- swarm:polarity=bidirectional`, 336h responsible-disclosure embargo on
disproofs): earn the full bounty either by proving `theorem proof : statementProp` or by proving
`theorem disproof : ¬ statementProp` exhibiting a concrete Byzantine pool-solvency counterexample.
-/

namespace xchain_core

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

/-- [xchain_core::TERMINAL_STEP_COUNT]
    Source: 'crates/xchain-core/src/lib.rs', lines 27:0-27:38
    Visibility: public -/
@[global_simps, irreducible] def TERMINAL_STEP_COUNT : Std.U8 := 4#u8

/-- [xchain_core::EQUIVOCATION_FINAL_STEP]
    Source: 'crates/xchain-core/src/lib.rs', lines 29:0-29:48
    Visibility: public -/
@[global_simps, irreducible]
def EQUIVOCATION_FINAL_STEP : Std.U8 := core.num.U8.MAX

/-- [xchain_core::GUESS_UNREVEALED]
    Source: 'crates/xchain-core/src/lib.rs', lines 31:0-31:37
    Visibility: public -/
@[global_simps, irreducible] def GUESS_UNREVEALED : Std.U8 := 255#u8

/-- [xchain_core::MAX_CLAIM_WINDOW_MULTIPLIER]
    Source: 'crates/xchain-core/src/lib.rs', lines 37:0-37:47
    Visibility: public -/
@[global_simps, irreducible] def MAX_CLAIM_WINDOW_MULTIPLIER : Std.U32 := 7#u32

/-- [xchain_core::PLAYER_IS_P1_MASK]
    Source: 'crates/xchain-core/src/lib.rs', lines 43:0-43:39
    Visibility: public -/
@[global_simps, irreducible] def PLAYER_IS_P1_MASK : Std.U8 := 1#u8

/-- [xchain_core::CLAIM_EXTENDED_FLAG]
    Source: 'crates/xchain-core/src/lib.rs', lines 45:0-45:41
    Visibility: public -/
@[global_simps, irreducible] def CLAIM_EXTENDED_FLAG : Std.U8 := 2#u8

/-- [xchain_core::LATE_MIRROR_CLAIM_FLAG]
    Source: 'crates/xchain-core/src/lib.rs', lines 47:0-47:44
    Visibility: public -/
@[global_simps, irreducible] def LATE_MIRROR_CLAIM_FLAG : Std.U8 := 4#u8

/-- [xchain_core::XMatchStatusCore]
    Source: 'crates/xchain-core/src/lib.rs', lines 52:0-61:1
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
    Source: 'crates/xchain-core/src/lib.rs', lines 67:0-77:1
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

/-- [xchain_core::RefundKindCore]
    Source: 'crates/xchain-core/src/lib.rs', lines 82:0-87:1
    Visibility: public -/
@[discriminant u8]
inductive RefundKindCore where
| NoCert : RefundKindCore
| Timeout : RefundKindCore

/-- [xchain_core::XChainCoreError]
    Source: 'crates/xchain-core/src/lib.rs', lines 92:0-106:1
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

/-- [xchain_core::XLegSplitCore]
    Source: 'crates/xchain-core/src/lib.rs', lines 114:0-120:1
    Visibility: public -/
structure XLegSplitCore where
  to_player : Std.U64
  to_treasury : Std.U64
  to_prize : Std.U64
  to_pool_reimburse : Std.U64
  tranche_released : Std.U64

/-- [xchain_core::CoreXMatch]
    Source: 'crates/xchain-core/src/lib.rs', lines 124:0-140:1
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
    Source: 'crates/xchain-core/src/lib.rs', lines 144:0-150:1
    Visibility: public -/
structure CoreXPool where
  free_lamports : Std.U64
  locked_lamports : Std.U64
  max_tranche_lamports : Std.U64
  max_claim_window_secs : Std.U32
  skew_margin_secs : Std.U32

/-- [xchain_core::DailyTrancheWindow]
    Source: 'crates/xchain-core/src/lib.rs', lines 155:0-160:1
    Visibility: public -/
structure DailyTrancheWindow where
  daily_tranche_cap : Std.U64
  window_start : Std.I64
  locked_in_window : Std.U64
  window_secs : Std.I64

/-- [xchain_core::CoreCheckpoint]
    Source: 'crates/xchain-core/src/lib.rs', lines 164:0-170:1
    Visibility: public -/
structure CoreCheckpoint where
  step_count : Std.U8
  p1_guess : Std.U8
  p2_guess : Std.U8
  first_committer : Std.U8
  matchup_type : Std.U8

/-- [xchain_core::LockTranchePlan]
    Source: 'crates/xchain-core/src/lib.rs', lines 174:0-178:1
    Visibility: public -/
structure LockTranchePlan where
  xmatch : CoreXMatch
  pool : CoreXPool
  daily_window : Option DailyTrancheWindow

/-- [xchain_core::SettleXMatchPlan]
    Source: 'crates/xchain-core/src/lib.rs', lines 183:0-194:1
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

/-- [xchain_core::RefundXMatchPlan]
    Source: 'crates/xchain-core/src/lib.rs', lines 199:0-204:1
    Visibility: public -/
structure RefundXMatchPlan where
  xmatch : CoreXMatch
  pool : CoreXPool
  to_player : Std.U64
  tranche_released : Std.U64

/-- [xchain_core::pack_initial_flags]:
    Source: 'crates/xchain-core/src/lib.rs', lines 211:0-217:1
    Visibility: public -/
def pack_initial_flags (player_is_p1 : Bool) : Result Std.U8 := do
  if player_is_p1
  then ok PLAYER_IS_P1_MASK
  else ok 0#u8

/-- [xchain_core::flag_is_p1]:
    Source: 'crates/xchain-core/src/lib.rs', lines 220:0-222:1
    Visibility: public -/
def flag_is_p1 (flags : Std.U8) : Result Bool := do
  let i ← lift (flags &&& PLAYER_IS_P1_MASK)
  ok (i != 0#u8)

/-- [xchain_core::flag_claim_extended]:
    Source: 'crates/xchain-core/src/lib.rs', lines 225:0-227:1
    Visibility: public -/
def flag_claim_extended (flags : Std.U8) : Result Bool := do
  let i ← lift (flags &&& CLAIM_EXTENDED_FLAG)
  ok (i != 0#u8)

/-- [xchain_core::set_claim_extended_flag]:
    Source: 'crates/xchain-core/src/lib.rs', lines 230:0-232:1
    Visibility: public -/
def set_claim_extended_flag (flags : Std.U8) : Result Std.U8 := do
  ok (flags ||| CLAIM_EXTENDED_FLAG)

/-- [xchain_core::flag_is_late_mirror_claim]:
    Source: 'crates/xchain-core/src/lib.rs', lines 235:0-237:1
    Visibility: public -/
def flag_is_late_mirror_claim (flags : Std.U8) : Result Bool := do
  let i ← lift (flags &&& LATE_MIRROR_CLAIM_FLAG)
  ok (i != 0#u8)

/-- [xchain_core::set_late_mirror_claim_flag]:
    Source: 'crates/xchain-core/src/lib.rs', lines 240:0-242:1
    Visibility: public -/
def set_late_mirror_claim_flag (flags : Std.U8) : Result Std.U8 := do
  ok (flags ||| LATE_MIRROR_CLAIM_FLAG)

/-- [xchain_core::outcome_from_u8]:
    Source: 'crates/xchain-core/src/lib.rs', lines 249:0-262:1
    Visibility: public -/
def outcome_from_u8 (value : Std.U8) : Result (Option XOutcomeCore) := do
  match value with
  | 0#uscalar => ok (some XOutcomeCore.HomogBothCorrect)
  | 1#uscalar => ok (some XOutcomeCore.HomogP1Correct)
  | 2#uscalar => ok (some XOutcomeCore.HomogP2Correct)
  | 3#uscalar => ok (some XOutcomeCore.BothWrong)
  | 4#uscalar => ok (some XOutcomeCore.HeteroP1Wins)
  | 5#uscalar => ok (some XOutcomeCore.HeteroP2Wins)
  | 6#uscalar => ok (some XOutcomeCore.TimeoutP1Wins)
  | 7#uscalar => ok (some XOutcomeCore.TimeoutP2Wins)
  | 8#uscalar => ok (some XOutcomeCore.TimeoutBothForfeit)
  | _ => ok none

/-- [xchain_core::outcome_to_u8]:
    Source: 'crates/xchain-core/src/lib.rs', lines 265:0-277:1
    Visibility: public -/
def outcome_to_u8 (outcome : XOutcomeCore) : Result Std.U8 := do
  match outcome with
  | XOutcomeCore.HomogBothCorrect => ok 0#u8
  | XOutcomeCore.HomogP1Correct => ok 1#u8
  | XOutcomeCore.HomogP2Correct => ok 2#u8
  | XOutcomeCore.BothWrong => ok 3#u8
  | XOutcomeCore.HeteroP1Wins => ok 4#u8
  | XOutcomeCore.HeteroP2Wins => ok 5#u8
  | XOutcomeCore.TimeoutP1Wins => ok 6#u8
  | XOutcomeCore.TimeoutP2Wins => ok 7#u8
  | XOutcomeCore.TimeoutBothForfeit => ok 8#u8

/-- [xchain_core::is_timeout_outcome]:
    Source: 'crates/xchain-core/src/lib.rs', lines 280:0-287:1
    Visibility: public -/
def is_timeout_outcome (outcome : XOutcomeCore) : Result Bool := do
  match outcome with
  | XOutcomeCore.HomogBothCorrect => ok false
  | XOutcomeCore.HomogP1Correct => ok false
  | XOutcomeCore.HomogP2Correct => ok false
  | XOutcomeCore.BothWrong => ok false
  | XOutcomeCore.HeteroP1Wins => ok false
  | XOutcomeCore.HeteroP2Wins => ok false
  | XOutcomeCore.TimeoutP1Wins => ok true
  | XOutcomeCore.TimeoutP2Wins => ok true
  | XOutcomeCore.TimeoutBothForfeit => ok true

/-- [xchain_core::is_xleg_win_all]:
    Source: 'crates/xchain-core/src/lib.rs', lines 291:0-301:1
    Visibility: public -/
def is_xleg_win_all
  (outcome : XOutcomeCore) (local_is_p1 : Bool) : Result Bool := do
  match outcome with
  | XOutcomeCore.HomogBothCorrect => ok false
  | XOutcomeCore.HomogP1Correct => ok false
  | XOutcomeCore.HomogP2Correct => ok false
  | XOutcomeCore.BothWrong => ok false
  | XOutcomeCore.HeteroP1Wins => ok local_is_p1
  | XOutcomeCore.HeteroP2Wins => ok (¬ local_is_p1)
  | XOutcomeCore.TimeoutP1Wins => ok local_is_p1
  | XOutcomeCore.TimeoutP2Wins => ok (¬ local_is_p1)
  | XOutcomeCore.TimeoutBothForfeit => ok false

/-- [xchain_core::is_xleg_lose_all]:
    Source: 'crates/xchain-core/src/lib.rs', lines 305:0-315:1
    Visibility: public -/
def is_xleg_lose_all
  (outcome : XOutcomeCore) (local_is_p1 : Bool) : Result Bool := do
  match outcome with
  | XOutcomeCore.HomogBothCorrect => ok false
  | XOutcomeCore.HomogP1Correct => ok false
  | XOutcomeCore.HomogP2Correct => ok false
  | XOutcomeCore.BothWrong => ok false
  | XOutcomeCore.HeteroP1Wins => ok (¬ local_is_p1)
  | XOutcomeCore.HeteroP2Wins => ok local_is_p1
  | XOutcomeCore.TimeoutP1Wins => ok (¬ local_is_p1)
  | XOutcomeCore.TimeoutP2Wins => ok local_is_p1
  | XOutcomeCore.TimeoutBothForfeit => ok false

/-- [xchain_core::outcome_local_won]:
    Source: 'crates/xchain-core/src/lib.rs', lines 319:0-330:1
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

/-- [xchain_core::derive_terminal_outcome]:
    Source: 'crates/xchain-core/src/lib.rs', lines 334:0-369:1
    Visibility: public -/
def derive_terminal_outcome
  (p1_guess : Std.U8) (p2_guess : Std.U8) (first_committer : Std.U8)
  (matchup_type : Std.U8) :
  Result XOutcomeCore
  := do
  if matchup_type = 0#u8
  then
    if p1_guess = matchup_type
    then
      if p2_guess = matchup_type
      then ok XOutcomeCore.HomogBothCorrect
      else
        if p1_guess = matchup_type
        then ok XOutcomeCore.HomogP1Correct
        else
          if p2_guess = matchup_type
          then ok XOutcomeCore.HomogP2Correct
          else ok XOutcomeCore.BothWrong
    else
      if p1_guess = matchup_type
      then ok XOutcomeCore.HomogP1Correct
      else
        if p2_guess = matchup_type
        then ok XOutcomeCore.HomogP2Correct
        else ok XOutcomeCore.BothWrong
  else
    if p1_guess = matchup_type
    then
      if (p1_guess = matchup_type) = (p2_guess = matchup_type)
      then
        if first_committer = 1#u8
        then ok XOutcomeCore.HeteroP1Wins
        else ok XOutcomeCore.HeteroP2Wins
      else
        if p1_guess = matchup_type
        then ok XOutcomeCore.HeteroP1Wins
        else ok XOutcomeCore.HeteroP2Wins
    else
      if p2_guess = matchup_type
      then
        if (p1_guess = matchup_type) = (p2_guess = matchup_type)
        then
          if first_committer = 1#u8
          then ok XOutcomeCore.HeteroP1Wins
          else ok XOutcomeCore.HeteroP2Wins
        else
          if p1_guess = matchup_type
          then ok XOutcomeCore.HeteroP1Wins
          else ok XOutcomeCore.HeteroP2Wins
      else ok XOutcomeCore.BothWrong

/-- [xchain_core::derive_claim_outcome]:
    Source: 'crates/xchain-core/src/lib.rs', lines 374:0-404:1
    Visibility: public -/
def derive_claim_outcome
  (step_count : Std.U8) (p1_guess : Std.U8) (p2_guess : Std.U8)
  (first_committer : Std.U8) (matchup_type : Std.U8) :
  Result XOutcomeCore
  := do
  if step_count = TERMINAL_STEP_COUNT
  then derive_terminal_outcome p1_guess p2_guess first_committer matchup_type
  else
    if step_count = 1#u8
    then
      match first_committer with
      | 1#uscalar => ok XOutcomeCore.TimeoutP1Wins
      | 2#uscalar => ok XOutcomeCore.TimeoutP2Wins
      | _ => ok XOutcomeCore.TimeoutBothForfeit
    else
      if step_count = 3#u8
      then
        if (p1_guess != GUESS_UNREVEALED) = (p2_guess != GUESS_UNREVEALED)
        then ok XOutcomeCore.TimeoutBothForfeit
        else
          if p1_guess != GUESS_UNREVEALED
          then ok XOutcomeCore.TimeoutP1Wins
          else ok XOutcomeCore.TimeoutP2Wins
      else ok XOutcomeCore.TimeoutBothForfeit

/-- [xchain_core::cap_late_mirror_outcome]:
    Source: 'crates/xchain-core/src/lib.rs', lines 410:0-420:1
    Visibility: public -/
def cap_late_mirror_outcome
  (is_late_mirror : Bool) (outcome : XOutcomeCore) (local_is_p1 : Bool) :
  Result XOutcomeCore
  := do
  if is_late_mirror
  then
    let b ← is_xleg_win_all outcome local_is_p1
    if b
    then ok XOutcomeCore.HomogBothCorrect
    else ok outcome
  else ok outcome

/-- [xchain_core::equivocation_outcome]:
    Source: 'crates/xchain-core/src/lib.rs', lines 426:0-442:1
    Visibility: public -/
def equivocation_outcome
  (local_is_p1 : Bool) (local_eq : Bool) (counter_eq : Bool) :
  Result XOutcomeCore
  := do
  if local_eq
  then
    if counter_eq
    then ok XOutcomeCore.TimeoutBothForfeit
    else
      if local_eq
      then
        if local_is_p1
        then ok XOutcomeCore.TimeoutP2Wins
        else ok XOutcomeCore.TimeoutP1Wins
      else
        if local_is_p1
        then ok XOutcomeCore.TimeoutP1Wins
        else ok XOutcomeCore.TimeoutP2Wins
  else
    if local_eq
    then
      if local_is_p1
      then ok XOutcomeCore.TimeoutP2Wins
      else ok XOutcomeCore.TimeoutP1Wins
    else
      if local_is_p1
      then ok XOutcomeCore.TimeoutP1Wins
      else ok XOutcomeCore.TimeoutP2Wins

/-- [xchain_core::mul_div_u64]:
    Source: 'crates/xchain-core/src/lib.rs', lines 451:0-461:1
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

/-- [xchain_core::checked_tranche_u64]:
    Source: 'crates/xchain-core/src/lib.rs', lines 465:0-470:1
    Visibility: public -/
def checked_tranche_u64
  (tranche : Std.U128) :
  Result (core.result.Result Std.U64 XChainCoreError)
  := do
  let i ← lift (UScalar.cast .U128 core.num.U64.MAX)
  if tranche > i
  then ok (core.result.Result.Err XChainCoreError.TrancheTooLarge)
  else
    let i1 ← lift (UScalar.cast .U64 tranche)
    ok (core.result.Result.Ok i1)

/-- [xchain_core::check_quote_freshness]:
    Source: 'crates/xchain-core/src/lib.rs', lines 474:0-492:1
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
    Source: 'crates/xchain-core/src/lib.rs', lines 500:0-649:1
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
    Source: 'crates/xchain-core/src/lib.rs', lines 654:0-667:1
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

/-- [xchain_core::claim_window_end]:
    Source: 'crates/xchain-core/src/lib.rs', lines 670:0-681:1
    Visibility: public -/
def claim_window_end
  (match_deadline : Std.I64) (claim_window_secs : Std.U32)
  (max_claim_window_secs : Std.U32) :
  Result (core.result.Result Std.I64 XChainCoreError)
  := do
  if claim_window_secs > max_claim_window_secs
  then ok (core.result.Result.Err XChainCoreError.BadConfig)
  else
    let i ← lift (UScalar.hcast .I64 claim_window_secs)
    let o ← lift (I64.checked_add match_deadline i)
    core.option.Option.ok_or o XChainCoreError.ArithmeticOverflow

/-- [xchain_core::compute_refund_timeout_opens_at]:
    Source: 'crates/xchain-core/src/lib.rs', lines 686:0-712:1
    Visibility: public -/
def compute_refund_timeout_opens_at
  (match_deadline : Std.I64) (max_claim_window_secs : Std.U32)
  (skew_margin_secs : Std.U32) (claim_window_end_ts : Std.I64) :
  Result (core.result.Result Std.I128 XChainCoreError)
  := do
  let i ← lift (UScalar.hcast .I128 skew_margin_secs)
  let o ← lift (I128.checked_mul 2#i128 i)
  let r ← core.option.Option.ok_or o XChainCoreError.ArithmeticOverflow
  let cf ← core.result.Result.Insts.CoreOpsTry.branch r
  match cf with
  | core.ops.control_flow.ControlFlow.Continue val =>
    let i1 ← lift (UScalar.hcast .I128 MAX_CLAIM_WINDOW_MULTIPLIER)
    let i2 ← lift (UScalar.hcast .I128 max_claim_window_secs)
    let o1 ← lift (I128.checked_mul i1 i2)
    let r1 ← core.option.Option.ok_or o1 XChainCoreError.ArithmeticOverflow
    let cf1 ← core.result.Result.Insts.CoreOpsTry.branch r1
    match cf1 with
    | core.ops.control_flow.ControlFlow.Continue val1 =>
      let i3 ← lift (IScalar.cast .I128 match_deadline)
      let o2 ← lift (I128.checked_add i3 val1)
      let r2 ← core.option.Option.ok_or o2 XChainCoreError.ArithmeticOverflow
      let cf2 ← core.result.Result.Insts.CoreOpsTry.branch r2
      match cf2 with
      | core.ops.control_flow.ControlFlow.Continue val2 =>
        let o3 ← lift (I128.checked_add val2 val)
        let r3 ←
          core.option.Option.ok_or o3 XChainCoreError.ArithmeticOverflow
        let cf3 ← core.result.Result.Insts.CoreOpsTry.branch r3
        match cf3 with
        | core.ops.control_flow.ControlFlow.Continue val3 =>
          let i4 ← lift (IScalar.cast .I128 claim_window_end_ts)
          let o4 ← lift (I128.checked_add i4 val)
          let r4 ←
            core.option.Option.ok_or o4 XChainCoreError.ArithmeticOverflow
          let cf4 ← core.result.Result.Insts.CoreOpsTry.branch r4
          match cf4 with
          | core.ops.control_flow.ControlFlow.Continue val4 =>
            if val3 >= val4
            then ok (core.result.Result.Ok val3)
            else ok (core.result.Result.Ok val4)
          | core.ops.control_flow.ControlFlow.Break residual =>
            core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
              Std.I128 (core.convert.FromSame XChainCoreError) residual
        | core.ops.control_flow.ControlFlow.Break residual =>
          core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
            Std.I128 (core.convert.FromSame XChainCoreError) residual
      | core.ops.control_flow.ControlFlow.Break residual =>
        core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
          Std.I128 (core.convert.FromSame XChainCoreError) residual
    | core.ops.control_flow.ControlFlow.Break residual =>
      core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
        Std.I128 (core.convert.FromSame XChainCoreError) residual
  | core.ops.control_flow.ControlFlow.Break residual =>
    core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
      Std.I128 (core.convert.FromSame XChainCoreError) residual

/-- [xchain_core::maybe_extend_claim_window]:
    Source: 'crates/xchain-core/src/lib.rs', lines 716:0-726:1
    Visibility: public -/
def maybe_extend_claim_window
  (m : CoreXMatch) (now : Std.I64) :
  Result (core.result.Result CoreXMatch XChainCoreError)
  := do
  let i ← lift (UScalar.hcast .I64 m.claim_window_secs)
  let o ← lift (I64.checked_add now i)
  let r ← core.option.Option.ok_or o XChainCoreError.ArithmeticOverflow
  let cf ← core.result.Result.Insts.CoreOpsTry.branch r
  match cf with
  | core.ops.control_flow.ControlFlow.Continue val =>
    if val > m.claim_window_end
    then
      let i1 ← set_claim_extended_flag m.flags
      ok (core.result.Result.Ok
        { m with flags := i1, claim_window_end := val })
    else ok (core.result.Result.Ok m)
  | core.ops.control_flow.ControlFlow.Break residual =>
    core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
      CoreXMatch (core.convert.FromSame XChainCoreError) residual

/-- [xchain_core::can_lock_xtranche]:
    Source: 'crates/xchain-core/src/lib.rs', lines 733:0-735:1
    Visibility: public -/
def can_lock_xtranche (m : CoreXMatch) : Result Bool := do
  match m.status with
  | XMatchStatusCore.None => ok false
  | XMatchStatusCore.Funded => ok true
  | XMatchStatusCore.Locked => ok false
  | XMatchStatusCore.Claiming => ok false
  | XMatchStatusCore.Settled => ok false
  | XMatchStatusCore.ClaimSettled => ok false
  | XMatchStatusCore.RefundedNoCert => ok false
  | XMatchStatusCore.RefundedTimeout => ok false

/-- [xchain_core::can_settle_xmatch]:
    Source: 'crates/xchain-core/src/lib.rs', lines 739:0-750:1
    Visibility: public -/
def can_settle_xmatch (m : CoreXMatch) : Result Bool := do
  match m.status with
  | XMatchStatusCore.None => ok false
  | XMatchStatusCore.Funded => ok false
  | XMatchStatusCore.Locked => ok true
  | XMatchStatusCore.Claiming =>
    if m.local_equivocated
    then ok false
    else ok (¬ m.counter_equivocated)
  | XMatchStatusCore.Settled => ok false
  | XMatchStatusCore.ClaimSettled => ok false
  | XMatchStatusCore.RefundedNoCert => ok false
  | XMatchStatusCore.RefundedTimeout => ok false

/-- [xchain_core::can_close_xmatch]:
    Source: 'crates/xchain-core/src/lib.rs', lines 753:0-761:1
    Visibility: public -/
def can_close_xmatch (status : XMatchStatusCore) : Result Bool := do
  match status with
  | XMatchStatusCore.None => ok false
  | XMatchStatusCore.Funded => ok false
  | XMatchStatusCore.Locked => ok false
  | XMatchStatusCore.Claiming => ok false
  | XMatchStatusCore.Settled => ok true
  | XMatchStatusCore.ClaimSettled => ok true
  | XMatchStatusCore.RefundedNoCert => ok true
  | XMatchStatusCore.RefundedTimeout => ok true

/-- [xchain_core::can_submit_counter_equivocation]:
    Source: 'crates/xchain-core/src/lib.rs', lines 766:0-772:1
    Visibility: public -/
def can_submit_counter_equivocation (m : CoreXMatch) : Result Bool := do
  let active ←
    match m.status with
    | XMatchStatusCore.None => ok false
    | XMatchStatusCore.Funded => ok false
    | XMatchStatusCore.Locked => ok true
    | XMatchStatusCore.Claiming => ok true
    | XMatchStatusCore.Settled => ok false
    | XMatchStatusCore.ClaimSettled => ok false
    | XMatchStatusCore.RefundedNoCert => ok false
    | XMatchStatusCore.RefundedTimeout => ok false
  if active
  then ok (¬ m.counter_equivocated)
  else ok false

/-- [xchain_core::can_prove_local_equivocation]:
    Source: 'crates/xchain-core/src/lib.rs', lines 775:0-780:1
    Visibility: public -/
def can_prove_local_equivocation (m : CoreXMatch) : Result Bool := do
  match m.status with
  | XMatchStatusCore.None => ok false
  | XMatchStatusCore.Funded => ok false
  | XMatchStatusCore.Locked => ok true
  | XMatchStatusCore.Claiming => ok true
  | XMatchStatusCore.Settled => ok false
  | XMatchStatusCore.ClaimSettled => ok false
  | XMatchStatusCore.RefundedNoCert => ok false
  | XMatchStatusCore.RefundedTimeout => ok false

/-- [xchain_core::validate_terminal_outcome]:
    Source: 'crates/xchain-core/src/lib.rs', lines 783:0-792:1
    Visibility: public -/
def validate_terminal_outcome
  (outcome_kind : Std.U8) (step_count : Std.U8) :
  Result (core.result.Result XOutcomeCore XChainCoreError)
  := do
  let o ← outcome_from_u8 outcome_kind
  let r ← core.option.Option.ok_or o XChainCoreError.BadOutcome
  let cf ← core.result.Result.Insts.CoreOpsTry.branch r
  match cf with
  | core.ops.control_flow.ControlFlow.Continue val =>
    if step_count != TERMINAL_STEP_COUNT
    then
      let b ← is_timeout_outcome val
      if b
      then ok (core.result.Result.Ok val)
      else ok (core.result.Result.Err XChainCoreError.BadOutcome)
    else ok (core.result.Result.Ok val)
  | core.ops.control_flow.ControlFlow.Break residual =>
    core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
      XOutcomeCore (core.convert.FromSame XChainCoreError) residual

/-- [xchain_core::validate_open_claim_step]:
    Source: 'crates/xchain-core/src/lib.rs', lines 795:0-800:1
    Visibility: public -/
def validate_open_claim_step
  (step_count : Std.U8) :
  Result (core.result.Result Unit XChainCoreError)
  := do
  if step_count > TERMINAL_STEP_COUNT
  then ok (core.result.Result.Err XChainCoreError.BadOutcome)
  else ok (core.result.Result.Ok ())

/-- [xchain_core::validate_open_xclaim_window]:
    Source: 'crates/xchain-core/src/lib.rs', lines 803:0-825:1
    Visibility: public -/
def validate_open_xclaim_window
  (m : CoreXMatch) (pool : CoreXPool) (now : Std.I64) :
  Result (core.result.Result Bool XChainCoreError)
  := do
  let is_locked ←
    match m.status with
    | XMatchStatusCore.None => ok false
    | XMatchStatusCore.Funded => ok false
    | XMatchStatusCore.Locked => ok true
    | XMatchStatusCore.Claiming => ok false
    | XMatchStatusCore.Settled => ok false
    | XMatchStatusCore.ClaimSettled => ok false
    | XMatchStatusCore.RefundedNoCert => ok false
    | XMatchStatusCore.RefundedTimeout => ok false
  if is_locked
  then
    if m.local_equivocated
    then ok (core.result.Result.Err XChainCoreError.InvalidStatus)
    else
      if now > m.claim_window_end
      then
        let r ←
          compute_refund_timeout_opens_at m.match_deadline
            pool.max_claim_window_secs pool.skew_margin_secs m.claim_window_end
        let cf ← core.result.Result.Insts.CoreOpsTry.branch r
        match cf with
        | core.ops.control_flow.ControlFlow.Continue val =>
          let i ← lift (IScalar.cast .I128 now)
          if i > val
          then ok (core.result.Result.Err XChainCoreError.DeadlinePassed)
          else ok (core.result.Result.Ok (now > m.claim_window_end))
        | core.ops.control_flow.ControlFlow.Break residual =>
          core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
            Bool (core.convert.FromSame XChainCoreError) residual
      else ok (core.result.Result.Ok (now > m.claim_window_end))
  else ok (core.result.Result.Err XChainCoreError.InvalidStatus)

/-- [xchain_core::validate_supersede_window]:
    Source: 'crates/xchain-core/src/lib.rs', lines 828:0-836:1
    Visibility: public -/
def validate_supersede_window
  (m : CoreXMatch) (now : Std.I64) :
  Result (core.result.Result Unit XChainCoreError)
  := do
  let b ←
    match m.status with
    | XMatchStatusCore.None => ok false
    | XMatchStatusCore.Funded => ok false
    | XMatchStatusCore.Locked => ok false
    | XMatchStatusCore.Claiming => ok true
    | XMatchStatusCore.Settled => ok false
    | XMatchStatusCore.ClaimSettled => ok false
    | XMatchStatusCore.RefundedNoCert => ok false
    | XMatchStatusCore.RefundedTimeout => ok false
  if b
  then
    if now > m.claim_window_end
    then ok (core.result.Result.Err XChainCoreError.DeadlinePassed)
    else ok (core.result.Result.Ok ())
  else ok (core.result.Result.Err XChainCoreError.InvalidStatus)

/-- [xchain_core::validate_supersede_step]:
    Source: 'crates/xchain-core/src/lib.rs', lines 840:0-848:1
    Visibility: public -/
def validate_supersede_step
  (m : CoreXMatch) (step_count : Std.U8) :
  Result (core.result.Result Unit XChainCoreError)
  := do
  if m.local_equivocated
  then ok (core.result.Result.Err XChainCoreError.BadOutcome)
  else
    if m.best_step_count = EQUIVOCATION_FINAL_STEP
    then ok (core.result.Result.Err XChainCoreError.BadOutcome)
    else
      if step_count <= m.best_step_count
      then ok (core.result.Result.Err XChainCoreError.BadOutcome)
      else
        if step_count > TERMINAL_STEP_COUNT
        then ok (core.result.Result.Err XChainCoreError.BadOutcome)
        else ok (core.result.Result.Ok ())

/-- [xchain_core::plan_initialize_xpool]:
    Source: 'crates/xchain-core/src/lib.rs', lines 855:0-870:1
    Visibility: public -/
def plan_initialize_xpool
  (max_tranche_lamports : Std.U64) (max_claim_window_secs : Std.U32)
  (skew_margin_secs : Std.U32) :
  Result (core.result.Result CoreXPool XChainCoreError)
  := do
  if skew_margin_secs = 0#u32
  then ok (core.result.Result.Err XChainCoreError.BadConfig)
  else
    ok (core.result.Result.Ok
      {
        free_lamports := 0#u64,
        locked_lamports := 0#u64,
        max_tranche_lamports,
        max_claim_window_secs,
        skew_margin_secs
      })

/-- [xchain_core::plan_pool_deposit]:
    Source: 'crates/xchain-core/src/lib.rs', lines 873:0-888:1
    Visibility: public -/
def plan_pool_deposit
  (pool : CoreXPool) (amount : Std.U64) :
  Result (core.result.Result CoreXPool XChainCoreError)
  := do
  if amount = 0#u64
  then ok (core.result.Result.Err XChainCoreError.BadConfig)
  else
    let o ← lift (U64.checked_add pool.free_lamports amount)
    let r ← core.option.Option.ok_or o XChainCoreError.ArithmeticOverflow
    let cf ← core.result.Result.Insts.CoreOpsTry.branch r
    match cf with
    | core.ops.control_flow.ControlFlow.Continue val =>
      ok (core.result.Result.Ok { pool with free_lamports := val })
    | core.ops.control_flow.ControlFlow.Break residual =>
      core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
        CoreXPool (core.convert.FromSame XChainCoreError) residual

/-- [xchain_core::plan_pool_withdraw]:
    Source: 'crates/xchain-core/src/lib.rs', lines 892:0-916:1
    Visibility: public -/
def plan_pool_withdraw
  (pool : CoreXPool) (amount : Std.U64) (pool_lamports : Std.U64)
  (pool_rent_floor : Std.U64) :
  Result (core.result.Result CoreXPool XChainCoreError)
  := do
  if amount > pool.free_lamports
  then ok (core.result.Result.Err XChainCoreError.PoolInsufficient)
  else
    let after_lamports ←
      lift (core.num.U64.saturating_sub pool_lamports amount)
    if after_lamports < pool_rent_floor
    then ok (core.result.Result.Err XChainCoreError.PoolInsufficient)
    else
      let o ← lift (U64.checked_sub pool.free_lamports amount)
      let r ← core.option.Option.ok_or o XChainCoreError.ArithmeticOverflow
      let cf ← core.result.Result.Insts.CoreOpsTry.branch r
      match cf with
      | core.ops.control_flow.ControlFlow.Continue val =>
        ok (core.result.Result.Ok { pool with free_lamports := val })
      | core.ops.control_flow.ControlFlow.Break residual =>
        core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
          CoreXPool (core.convert.FromSame XChainCoreError) residual

/-- [xchain_core::plan_create_xmatch]:
    Source: 'crates/xchain-core/src/lib.rs', lines 919:0-947:1
    Visibility: public -/
def plan_create_xmatch
  (player_is_p1 : Bool) (stake_lamports : Std.U64) (fund_deadline : Std.I64)
  (match_deadline : Std.I64) (now : Std.I64) :
  Result (core.result.Result CoreXMatch XChainCoreError)
  := do
  if stake_lamports = 0#u64
  then ok (core.result.Result.Err XChainCoreError.BadConfig)
  else
    if fund_deadline <= now
    then ok (core.result.Result.Err XChainCoreError.DeadlinePassed)
    else
      if match_deadline <= fund_deadline
      then ok (core.result.Result.Err XChainCoreError.DeadlinePassed)
      else
        let i ← pack_initial_flags player_is_p1
        ok (core.result.Result.Ok
          {
            flags := i,
            stake_lamports,
            tranche_lamports := 0#u64,
            fund_deadline,
            match_deadline,
            locked_at := 0#i64,
            claim_window_end := 0#i64,
            claim_window_secs := 0#u32,
            best_step_count := 0#u8,
            best_outcome_kind := 0#u8,
            local_equivocated := false,
            counter_equivocated := false,
            status := XMatchStatusCore.Funded
          })

/-- [xchain_core::plan_daily_tranche_rollover]:
    Source: 'crates/xchain-core/src/lib.rs', lines 952:0-983:1
    Visibility: public -/
def plan_daily_tranche_rollover
  (window : DailyTrancheWindow) (tranche_lamports : Std.U64) (now : Std.I64) :
  Result (core.result.Result DailyTrancheWindow XChainCoreError)
  := do
  if window.window_secs <= 0#i64
  then ok (core.result.Result.Err XChainCoreError.BadConfig)
  else
    let o ← lift (I64.checked_add window.window_start window.window_secs)
    let r ← core.option.Option.ok_or o XChainCoreError.ArithmeticOverflow
    let cf ← core.result.Result.Insts.CoreOpsTry.branch r
    match cf with
    | core.ops.control_flow.ControlFlow.Continue val =>
      let base_locked ←
        if now >= val
        then ok 0#u64
        else ok window.locked_in_window
      let o1 ← lift (U64.checked_add base_locked tranche_lamports)
      let r1 ←
        core.option.Option.ok_or o1 XChainCoreError.DailyTrancheCapExceeded
      let cf1 ← core.result.Result.Insts.CoreOpsTry.branch r1
      match cf1 with
      | core.ops.control_flow.ControlFlow.Continue val1 =>
        if val1 > window.daily_tranche_cap
        then
          ok (core.result.Result.Err XChainCoreError.DailyTrancheCapExceeded)
        else
          if now >= val
          then
            ok (core.result.Result.Ok
              { window with window_start := now, locked_in_window := val1 })
          else
            ok (core.result.Result.Ok { window with locked_in_window := val1 })
      | core.ops.control_flow.ControlFlow.Break residual =>
        core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
          DailyTrancheWindow (core.convert.FromSame XChainCoreError) residual
    | core.ops.control_flow.ControlFlow.Break residual =>
      core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
        DailyTrancheWindow (core.convert.FromSame XChainCoreError) residual

/-- [xchain_core::plan_lock_tranche]:
    Source: 'crates/xchain-core/src/lib.rs', lines 988:0-1043:1
    Visibility: public -/
def plan_lock_tranche
  (m : CoreXMatch) (pool : CoreXPool)
  (daily_window : Option DailyTrancheWindow) (tranche_lamports : Std.U64)
  (claim_window_secs : Std.U32) (now : Std.I64) :
  Result (core.result.Result LockTranchePlan XChainCoreError)
  := do
  let b ← can_lock_xtranche m
  if b
  then
    if tranche_lamports > pool.max_tranche_lamports
    then ok (core.result.Result.Err XChainCoreError.TrancheTooLarge)
    else
      if tranche_lamports > pool.free_lamports
      then ok (core.result.Result.Err XChainCoreError.PoolInsufficient)
      else
        match daily_window with
        | none =>
          let r ←
            claim_window_end m.match_deadline claim_window_secs
              pool.max_claim_window_secs
          let cf ← core.result.Result.Insts.CoreOpsTry.branch r
          match cf with
          | core.ops.control_flow.ControlFlow.Continue val =>
            let o ←
              lift (U64.checked_sub pool.free_lamports tranche_lamports)
            let r1 ←
              core.option.Option.ok_or o XChainCoreError.ArithmeticOverflow
            let cf1 ← core.result.Result.Insts.CoreOpsTry.branch r1
            match cf1 with
            | core.ops.control_flow.ControlFlow.Continue val1 =>
              let o1 ←
                lift (U64.checked_add pool.locked_lamports tranche_lamports)
              let r2 ←
                core.option.Option.ok_or o1 XChainCoreError.ArithmeticOverflow
              let cf2 ← core.result.Result.Insts.CoreOpsTry.branch r2
              match cf2 with
              | core.ops.control_flow.ControlFlow.Continue val2 =>
                ok (core.result.Result.Ok
                  {
                    xmatch :=
                      {
                        m
                          with
                          tranche_lamports,
                          locked_at := now,
                          claim_window_end := val,
                          claim_window_secs,
                          status := XMatchStatusCore.Locked
                      },
                    pool :=
                      {
                        pool
                          with
                          free_lamports := val1, locked_lamports := val2
                      },
                    daily_window := none
                  })
              | core.ops.control_flow.ControlFlow.Break residual =>
                core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                  LockTranchePlan (core.convert.FromSame XChainCoreError)
                  residual
            | core.ops.control_flow.ControlFlow.Break residual =>
              core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                LockTranchePlan (core.convert.FromSame XChainCoreError)
                residual
          | core.ops.control_flow.ControlFlow.Break residual =>
            core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
              LockTranchePlan (core.convert.FromSame XChainCoreError) residual
        | some w =>
          let r ← plan_daily_tranche_rollover w tranche_lamports now
          let cf ← core.result.Result.Insts.CoreOpsTry.branch r
          match cf with
          | core.ops.control_flow.ControlFlow.Continue val =>
            let r1 ←
              claim_window_end m.match_deadline claim_window_secs
                pool.max_claim_window_secs
            let cf1 ← core.result.Result.Insts.CoreOpsTry.branch r1
            match cf1 with
            | core.ops.control_flow.ControlFlow.Continue val1 =>
              let o ←
                lift (U64.checked_sub pool.free_lamports tranche_lamports)
              let r2 ←
                core.option.Option.ok_or o XChainCoreError.ArithmeticOverflow
              let cf2 ← core.result.Result.Insts.CoreOpsTry.branch r2
              match cf2 with
              | core.ops.control_flow.ControlFlow.Continue val2 =>
                let o1 ←
                  lift (U64.checked_add pool.locked_lamports tranche_lamports)
                let r3 ←
                  core.option.Option.ok_or o1
                    XChainCoreError.ArithmeticOverflow
                let cf3 ← core.result.Result.Insts.CoreOpsTry.branch r3
                match cf3 with
                | core.ops.control_flow.ControlFlow.Continue val3 =>
                  ok (core.result.Result.Ok
                    {
                      xmatch :=
                        {
                          m
                            with
                            tranche_lamports,
                            locked_at := now,
                            claim_window_end := val1,
                            claim_window_secs,
                            status := XMatchStatusCore.Locked
                        },
                      pool :=
                        {
                          pool
                            with
                            free_lamports := val2, locked_lamports := val3
                        },
                      daily_window := (some val)
                    })
                | core.ops.control_flow.ControlFlow.Break residual =>
                  core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                    LockTranchePlan (core.convert.FromSame XChainCoreError)
                    residual
              | core.ops.control_flow.ControlFlow.Break residual =>
                core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                  LockTranchePlan (core.convert.FromSame XChainCoreError)
                  residual
            | core.ops.control_flow.ControlFlow.Break residual =>
              core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                LockTranchePlan (core.convert.FromSame XChainCoreError)
                residual
          | core.ops.control_flow.ControlFlow.Break residual =>
            core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
              LockTranchePlan (core.convert.FromSame XChainCoreError) residual
  else ok (core.result.Result.Err XChainCoreError.InvalidStatus)

/-- [xchain_core::plan_open_xclaim]:
    Source: 'crates/xchain-core/src/lib.rs', lines 1047:0-1074:1
    Visibility: public -/
def plan_open_xclaim
  (m : CoreXMatch) (pool : CoreXPool) (cp : CoreCheckpoint) (now : Std.I64) :
  Result (core.result.Result CoreXMatch XChainCoreError)
  := do
  let r ← validate_open_xclaim_window m pool now
  let cf ← core.result.Result.Insts.CoreOpsTry.branch r
  match cf with
  | core.ops.control_flow.ControlFlow.Continue val =>
    let r1 ← validate_open_claim_step cp.step_count
    let cf1 ← core.result.Result.Insts.CoreOpsTry.branch r1
    match cf1 with
    | core.ops.control_flow.ControlFlow.Continue _ =>
      let claimed_outcome ←
        derive_claim_outcome cp.step_count cp.p1_guess cp.p2_guess
          cp.first_committer cp.matchup_type
      if val
      then
        let b ← flag_is_p1 m.flags
        let b1 ← is_xleg_lose_all claimed_outcome b
        if b1
        then
          let i ← set_late_mirror_claim_flag m.flags
          let r2 ← maybe_extend_claim_window { m with flags := i } now
          let cf2 ← core.result.Result.Insts.CoreOpsTry.branch r2
          match cf2 with
          | core.ops.control_flow.ControlFlow.Continue val1 =>
            let i1 ← outcome_to_u8 claimed_outcome
            ok (core.result.Result.Ok
              {
                val1
                  with
                  best_step_count := cp.step_count,
                  best_outcome_kind := i1,
                  status := XMatchStatusCore.Claiming
              })
          | core.ops.control_flow.ControlFlow.Break residual =>
            core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
              CoreXMatch (core.convert.FromSame XChainCoreError) residual
        else ok (core.result.Result.Err XChainCoreError.DeadlinePassed)
      else
        let r2 ← maybe_extend_claim_window m now
        let cf2 ← core.result.Result.Insts.CoreOpsTry.branch r2
        match cf2 with
        | core.ops.control_flow.ControlFlow.Continue val1 =>
          let i ← outcome_to_u8 claimed_outcome
          ok (core.result.Result.Ok
            {
              val1
                with
                best_step_count := cp.step_count,
                best_outcome_kind := i,
                status := XMatchStatusCore.Claiming
            })
        | core.ops.control_flow.ControlFlow.Break residual =>
          core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
            CoreXMatch (core.convert.FromSame XChainCoreError) residual
    | core.ops.control_flow.ControlFlow.Break residual =>
      core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
        CoreXMatch (core.convert.FromSame XChainCoreError) residual
  | core.ops.control_flow.ControlFlow.Break residual =>
    core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
      CoreXMatch (core.convert.FromSame XChainCoreError) residual

/-- [xchain_core::plan_supersede_xclaim]:
    Source: 'crates/xchain-core/src/lib.rs', lines 1079:0-1102:1
    Visibility: public -/
def plan_supersede_xclaim
  (m : CoreXMatch) (cp : CoreCheckpoint) (now : Std.I64) :
  Result (core.result.Result CoreXMatch XChainCoreError)
  := do
  let r ← validate_supersede_window m now
  let cf ← core.result.Result.Insts.CoreOpsTry.branch r
  match cf with
  | core.ops.control_flow.ControlFlow.Continue _ =>
    let r1 ← validate_supersede_step m cp.step_count
    let cf1 ← core.result.Result.Insts.CoreOpsTry.branch r1
    match cf1 with
    | core.ops.control_flow.ControlFlow.Continue _ =>
      let r2 ← maybe_extend_claim_window m now
      let cf2 ← core.result.Result.Insts.CoreOpsTry.branch r2
      match cf2 with
      | core.ops.control_flow.ControlFlow.Continue val =>
        let raw_outcome ←
          derive_claim_outcome cp.step_count cp.p1_guess cp.p2_guess
            cp.first_committer cp.matchup_type
        let b ← flag_is_late_mirror_claim val.flags
        let b1 ← flag_is_p1 val.flags
        let capped ← cap_late_mirror_outcome b raw_outcome b1
        let i ← outcome_to_u8 capped
        ok (core.result.Result.Ok
          { val with best_step_count := cp.step_count, best_outcome_kind := i })
      | core.ops.control_flow.ControlFlow.Break residual =>
        core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
          CoreXMatch (core.convert.FromSame XChainCoreError) residual
    | core.ops.control_flow.ControlFlow.Break residual =>
      core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
        CoreXMatch (core.convert.FromSame XChainCoreError) residual
  | core.ops.control_flow.ControlFlow.Break residual =>
    core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
      CoreXMatch (core.convert.FromSame XChainCoreError) residual

/-- [xchain_core::plan_counter_equivocation]:
    Source: 'crates/xchain-core/src/lib.rs', lines 1107:0-1132:1
    Visibility: public -/
def plan_counter_equivocation
  (m : CoreXMatch) (step_a : Std.U8) (step_b : Std.U8)
  (digests_distinct : Bool) (now : Std.I64) :
  Result (core.result.Result CoreXMatch XChainCoreError)
  := do
  let b ← can_submit_counter_equivocation m
  if b
  then
    if now > m.claim_window_end
    then ok (core.result.Result.Err XChainCoreError.DeadlinePassed)
    else
      if step_a != step_b
      then ok (core.result.Result.Err XChainCoreError.BadOutcome)
      else
        if digests_distinct
        then
          let r ← maybe_extend_claim_window m now
          let cf ← core.result.Result.Insts.CoreOpsTry.branch r
          match cf with
          | core.ops.control_flow.ControlFlow.Continue val =>
            let local_is_p1 ← flag_is_p1 val.flags
            let raw ←
              equivocation_outcome local_is_p1 val.local_equivocated true
            let b1 ← flag_is_late_mirror_claim val.flags
            let capped ← cap_late_mirror_outcome b1 raw local_is_p1
            let i ← outcome_to_u8 capped
            ok (core.result.Result.Ok
              {
                val
                  with
                  best_step_count := EQUIVOCATION_FINAL_STEP,
                  best_outcome_kind := i,
                  counter_equivocated := true,
                  status := XMatchStatusCore.Claiming
              })
          | core.ops.control_flow.ControlFlow.Break residual =>
            core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
              CoreXMatch (core.convert.FromSame XChainCoreError) residual
        else ok (core.result.Result.Err XChainCoreError.BadOutcome)
  else ok (core.result.Result.Err XChainCoreError.InvalidStatus)

/-- [xchain_core::plan_local_equivocation]:
    Source: 'crates/xchain-core/src/lib.rs', lines 1137:0-1156:1
    Visibility: public -/
def plan_local_equivocation
  (m : CoreXMatch) (step_a : Std.U8) (step_b : Std.U8)
  (digests_distinct : Bool) :
  Result (core.result.Result CoreXMatch XChainCoreError)
  := do
  let b ← can_prove_local_equivocation m
  if b
  then
    if step_a != step_b
    then ok (core.result.Result.Err XChainCoreError.BadOutcome)
    else
      if digests_distinct
      then
        let b1 ← flag_is_p1 m.flags
        let verdict ← equivocation_outcome b1 true m.counter_equivocated
        let i ← outcome_to_u8 verdict
        ok (core.result.Result.Ok
          {
            m
              with
              best_step_count := EQUIVOCATION_FINAL_STEP,
              best_outcome_kind := i,
              local_equivocated := true,
              status := XMatchStatusCore.Claiming
          })
      else ok (core.result.Result.Err XChainCoreError.BadOutcome)
  else ok (core.result.Result.Err XChainCoreError.InvalidStatus)

/-- [xchain_core::plan_execute_settlement]:
    Source: 'crates/xchain-core/src/lib.rs', lines 1159:0-1239:1 -/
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

/-- [xchain_core::plan_settle_xmatch]:
    Source: 'crates/xchain-core/src/lib.rs', lines 1245:0-1274:1
    Visibility: public -/
def plan_settle_xmatch
  (m : CoreXMatch) (pool : CoreXPool) (outcome_kind : Std.U8)
  (step_count : Std.U8) (treasury_split_bps : Std.U16)
  (tournament_finalized : Bool) (pool_lamports : Std.U64)
  (pool_rent_floor : Std.U64) (xmatch_lamports : Std.U64)
  (xmatch_rent_floor : Std.U64) :
  Result (core.result.Result SettleXMatchPlan XChainCoreError)
  := do
  let b ← can_settle_xmatch m
  if b
  then
    let r ← validate_terminal_outcome outcome_kind step_count
    let cf ← core.result.Result.Insts.CoreOpsTry.branch r
    match cf with
    | core.ops.control_flow.ControlFlow.Continue val =>
      plan_execute_settlement { m with status := XMatchStatusCore.Settled }
        pool val treasury_split_bps tournament_finalized pool_lamports
        pool_rent_floor xmatch_lamports xmatch_rent_floor
    | core.ops.control_flow.ControlFlow.Break residual =>
      core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
        SettleXMatchPlan (core.convert.FromSame XChainCoreError) residual
  else ok (core.result.Result.Err XChainCoreError.InvalidStatus)

/-- [xchain_core::plan_settle_xclaim]:
    Source: 'crates/xchain-core/src/lib.rs', lines 1280:0-1311:1
    Visibility: public -/
def plan_settle_xclaim
  (m : CoreXMatch) (pool : CoreXPool) (now : Std.I64)
  (treasury_split_bps : Std.U16) (tournament_finalized : Bool)
  (pool_lamports : Std.U64) (pool_rent_floor : Std.U64)
  (xmatch_lamports : Std.U64) (xmatch_rent_floor : Std.U64) :
  Result (core.result.Result SettleXMatchPlan XChainCoreError)
  := do
  let b ←
    match m.status with
    | XMatchStatusCore.None => ok false
    | XMatchStatusCore.Funded => ok false
    | XMatchStatusCore.Locked => ok false
    | XMatchStatusCore.Claiming => ok true
    | XMatchStatusCore.Settled => ok false
    | XMatchStatusCore.ClaimSettled => ok false
    | XMatchStatusCore.RefundedNoCert => ok false
    | XMatchStatusCore.RefundedTimeout => ok false
  if b
  then
    if m.local_equivocated
    then
      let o ← outcome_from_u8 m.best_outcome_kind
      let r ← core.option.Option.ok_or o XChainCoreError.InvalidGameState
      let cf ← core.result.Result.Insts.CoreOpsTry.branch r
      match cf with
      | core.ops.control_flow.ControlFlow.Continue val =>
        plan_execute_settlement
          { m with status := XMatchStatusCore.ClaimSettled } pool val
          treasury_split_bps tournament_finalized pool_lamports pool_rent_floor
          xmatch_lamports xmatch_rent_floor
      | core.ops.control_flow.ControlFlow.Break residual =>
        core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
          SettleXMatchPlan (core.convert.FromSame XChainCoreError) residual
    else
      if now <= m.claim_window_end
      then ok (core.result.Result.Err XChainCoreError.DeadlineNotReached)
      else
        let o ← outcome_from_u8 m.best_outcome_kind
        let r ← core.option.Option.ok_or o XChainCoreError.InvalidGameState
        let cf ← core.result.Result.Insts.CoreOpsTry.branch r
        match cf with
        | core.ops.control_flow.ControlFlow.Continue val =>
          plan_execute_settlement
            { m with status := XMatchStatusCore.ClaimSettled } pool val
            treasury_split_bps tournament_finalized pool_lamports
            pool_rent_floor xmatch_lamports xmatch_rent_floor
        | core.ops.control_flow.ControlFlow.Break residual =>
          core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
            SettleXMatchPlan (core.convert.FromSame XChainCoreError) residual
  else ok (core.result.Result.Err XChainCoreError.InvalidStatus)

/-- [xchain_core::plan_refund_xmatch]:
    Source: 'crates/xchain-core/src/lib.rs', lines 1320:0-1397:1
    Visibility: public -/
def plan_refund_xmatch
  (m : CoreXMatch) (pool : CoreXPool) (kind : RefundKindCore) (now : Std.I64)
  (pool_lamports : Std.U64) (pool_rent_floor : Std.U64)
  (xmatch_lamports : Std.U64) (xmatch_rent_floor : Std.U64) :
  Result (core.result.Result RefundXMatchPlan XChainCoreError)
  := do
  match kind with
  | RefundKindCore.NoCert =>
    let b ←
      match m.status with
      | XMatchStatusCore.None => ok false
      | XMatchStatusCore.Funded => ok true
      | XMatchStatusCore.Locked => ok false
      | XMatchStatusCore.Claiming => ok false
      | XMatchStatusCore.Settled => ok false
      | XMatchStatusCore.ClaimSettled => ok false
      | XMatchStatusCore.RefundedNoCert => ok false
      | XMatchStatusCore.RefundedTimeout => ok false
    if b
    then
      if now <= m.fund_deadline
      then ok (core.result.Result.Err XChainCoreError.DeadlineNotReached)
      else
        let i ←
          lift (core.num.U64.saturating_sub xmatch_lamports m.stake_lamports)
        if i < xmatch_rent_floor
        then ok (core.result.Result.Err XChainCoreError.InsufficientLamports)
        else
          ok (core.result.Result.Ok
            {
              xmatch := { m with status := XMatchStatusCore.RefundedNoCert },
              pool,
              to_player := m.stake_lamports,
              tranche_released := 0#u64
            })
    else ok (core.result.Result.Err XChainCoreError.InvalidStatus)
  | RefundKindCore.Timeout =>
    let b ←
      match m.status with
      | XMatchStatusCore.None => ok false
      | XMatchStatusCore.Funded => ok false
      | XMatchStatusCore.Locked => ok true
      | XMatchStatusCore.Claiming => ok false
      | XMatchStatusCore.Settled => ok false
      | XMatchStatusCore.ClaimSettled => ok false
      | XMatchStatusCore.RefundedNoCert => ok false
      | XMatchStatusCore.RefundedTimeout => ok false
    if b
    then
      let r ←
        compute_refund_timeout_opens_at m.match_deadline
          pool.max_claim_window_secs pool.skew_margin_secs m.claim_window_end
      let cf ← core.result.Result.Insts.CoreOpsTry.branch r
      match cf with
      | core.ops.control_flow.ControlFlow.Continue val =>
        let i ← lift (IScalar.cast .I128 now)
        if i <= val
        then ok (core.result.Result.Err XChainCoreError.DeadlineNotReached)
        else
          if pool_lamports < pool_rent_floor
          then ok (core.result.Result.Err XChainCoreError.PoolInsufficient)
          else
            let i1 ←
              lift (core.num.U64.saturating_sub xmatch_lamports
                m.stake_lamports)
            if i1 < xmatch_rent_floor
            then
              ok (core.result.Result.Err XChainCoreError.InsufficientLamports)
            else
              let o ←
                lift (U64.checked_sub pool.locked_lamports m.tranche_lamports)
              let r1 ←
                core.option.Option.ok_or o XChainCoreError.ArithmeticOverflow
              let cf1 ← core.result.Result.Insts.CoreOpsTry.branch r1
              match cf1 with
              | core.ops.control_flow.ControlFlow.Continue val1 =>
                let o1 ←
                  lift (U64.checked_add pool.free_lamports m.tranche_lamports)
                let r2 ←
                  core.option.Option.ok_or o1
                    XChainCoreError.ArithmeticOverflow
                let cf2 ← core.result.Result.Insts.CoreOpsTry.branch r2
                match cf2 with
                | core.ops.control_flow.ControlFlow.Continue val2 =>
                  ok (core.result.Result.Ok
                    {
                      xmatch :=
                        { m with status := XMatchStatusCore.RefundedTimeout },
                      pool :=
                        {
                          pool
                            with
                            free_lamports := val2, locked_lamports := val1
                        },
                      to_player := m.stake_lamports,
                      tranche_released := m.tranche_lamports
                    })
                | core.ops.control_flow.ControlFlow.Break residual =>
                  core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                    RefundXMatchPlan (core.convert.FromSame XChainCoreError)
                    residual
              | core.ops.control_flow.ControlFlow.Break residual =>
                core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                  RefundXMatchPlan (core.convert.FromSame XChainCoreError)
                  residual
      | core.ops.control_flow.ControlFlow.Break residual =>
        core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
          RefundXMatchPlan (core.convert.FromSame XChainCoreError) residual
    else ok (core.result.Result.Err XChainCoreError.InvalidStatus)

end xchain_core

namespace SwarmXChainSpec

structure XChainLedger where
  pool : xchain_core.CoreXPool
  dailyWindow : Option xchain_core.DailyTrancheWindow
  nextMatchId : Nat
  xmatches : Nat → Option xchain_core.CoreXMatch
  matchDisbursements : Nat → Nat
  totalPoolDeposits : Nat
  totalPoolWithdrawals : Nat
  totalPlayerStakes : Nat
  totalPlayerPayouts : Nat
  totalTreasuryAndPrize : Nat

def fnUpdate {α : Type} (f : Nat → α) (k : Nat) (v : α) : Nat → α :=
  fun i => if i = k then v else f i

def natSumRange (f : Nat → Nat) : Nat → Nat
  | 0 => 0
  | n + 1 => natSumRange f n + f n

def isActiveMatchStatus : xchain_core.XMatchStatusCore → Bool
  | .Funded => true
  | .Locked => true
  | .Claiming => true
  | _ => false

def hasLockedTrancheStatus : xchain_core.XMatchStatusCore → Bool
  | .Locked => true
  | .Claiming => true
  | _ => false

def isTerminalMatchStatus : xchain_core.XMatchStatusCore → Bool
  | .Settled => true
  | .ClaimSettled => true
  | .RefundedNoCert => true
  | .RefundedTimeout => true
  | _ => false

def activeLockedTranches (s : XChainLedger) : Nat :=
  natSumRange (fun id =>
    match s.xmatches id with
    | some m => if hasLockedTrancheStatus m.status then m.tranche_lamports.val else 0
    | none => 0) s.nextMatchId

def activeMatchStakes (s : XChainLedger) : Nat :=
  natSumRange (fun id =>
    match s.xmatches id with
    | some m => if isActiveMatchStatus m.status then m.stake_lamports.val else 0
    | none => 0) s.nextMatchId

def poolTotalLamports (s : XChainLedger) : Nat :=
  s.pool.free_lamports.val + s.pool.locked_lamports.val

inductive XChainAction where
  | poolDeposit (amount : Std.U64)
  | poolWithdraw (amount poolLamports poolRentFloor : Std.U64)
  | createXMatch
      (playerIsP1 : Bool) (stakeLamports : Std.U64)
      (fundDeadline matchDeadline now : Std.I64)
  | lockTranche
      (matchId : Nat) (trancheLamports : Std.U64)
      (claimWindowSecs : Std.U32) (now : Std.I64)
  | openXClaim
      (matchId : Nat) (cp : xchain_core.CoreCheckpoint) (now : Std.I64)
  | supersedeXClaim
      (matchId : Nat) (cp : xchain_core.CoreCheckpoint) (now : Std.I64)
  | counterEquivocation
      (matchId : Nat) (stepA stepB : Std.U8) (digestsDistinct : Bool) (now : Std.I64)
  | localEquivocation
      (matchId : Nat) (stepA stepB : Std.U8) (digestsDistinct : Bool)
  | settleXMatch
      (matchId : Nat) (outcomeKind stepCount : Std.U8)
      (treasurySplitBps : Std.U16) (tournamentFinalized : Bool)
      (poolLamports poolRentFloor xmatchLamports xmatchRentFloor : Std.U64)
  | settleXClaim
      (matchId : Nat) (now : Std.I64)
      (treasurySplitBps : Std.U16) (tournamentFinalized : Bool)
      (poolLamports poolRentFloor xmatchLamports xmatchRentFloor : Std.U64)
  | refundXMatch
      (matchId : Nat) (kind : xchain_core.RefundKindCore) (now : Std.I64)
      (poolLamports poolRentFloor xmatchLamports xmatchRentFloor : Std.U64)

inductive XChainStep : XChainLedger → XChainAction → XChainLedger → Prop where
  | poolDeposit
      (s : XChainLedger) (amount : Std.U64) (nextPool : xchain_core.CoreXPool)
      (hplan : xchain_core.plan_pool_deposit s.pool amount = ok (core.result.Result.Ok nextPool)) :
      XChainStep s (.poolDeposit amount)
        { s with
            pool := nextPool
            totalPoolDeposits := s.totalPoolDeposits + amount.val }

  | poolWithdraw
      (s : XChainLedger) (amount poolLamports poolRentFloor : Std.U64)
      (nextPool : xchain_core.CoreXPool)
      (hplan : xchain_core.plan_pool_withdraw s.pool amount poolLamports poolRentFloor =
        ok (core.result.Result.Ok nextPool)) :
      XChainStep s (.poolWithdraw amount poolLamports poolRentFloor)
        { s with
            pool := nextPool
            totalPoolWithdrawals := s.totalPoolWithdrawals + amount.val }

  | createXMatch
      (s : XChainLedger) (playerIsP1 : Bool) (stakeLamports : Std.U64)
      (fundDeadline matchDeadline now : Std.I64) (m : xchain_core.CoreXMatch)
      (hplan : xchain_core.plan_create_xmatch playerIsP1 stakeLamports fundDeadline matchDeadline now =
        ok (core.result.Result.Ok m)) :
      XChainStep s (.createXMatch playerIsP1 stakeLamports fundDeadline matchDeadline now)
        { s with
            nextMatchId := s.nextMatchId + 1
            xmatches := fnUpdate s.xmatches s.nextMatchId (some m)
            totalPlayerStakes := s.totalPlayerStakes + stakeLamports.val }

  | lockTranche
      (s : XChainLedger) (matchId : Nat) (trancheLamports : Std.U64)
      (claimWindowSecs : Std.U32) (now : Std.I64)
      (m : xchain_core.CoreXMatch) (plan : xchain_core.LockTranchePlan)
      (hm : s.xmatches matchId = some m)
      (hplan : xchain_core.plan_lock_tranche m s.pool s.dailyWindow trancheLamports
        claimWindowSecs now = ok (core.result.Result.Ok plan)) :
      XChainStep s (.lockTranche matchId trancheLamports claimWindowSecs now)
        { s with
            pool := plan.pool
            dailyWindow := plan.daily_window
            xmatches := fnUpdate s.xmatches matchId (some plan.xmatch) }

  | openXClaim
      (s : XChainLedger) (matchId : Nat) (cp : xchain_core.CoreCheckpoint) (now : Std.I64)
      (m nextM : xchain_core.CoreXMatch)
      (hm : s.xmatches matchId = some m)
      (hplan : xchain_core.plan_open_xclaim m s.pool cp now = ok (core.result.Result.Ok nextM)) :
      XChainStep s (.openXClaim matchId cp now)
        { s with xmatches := fnUpdate s.xmatches matchId (some nextM) }

  | supersedeXClaim
      (s : XChainLedger) (matchId : Nat) (cp : xchain_core.CoreCheckpoint) (now : Std.I64)
      (m nextM : xchain_core.CoreXMatch)
      (hm : s.xmatches matchId = some m)
      (hplan : xchain_core.plan_supersede_xclaim m cp now = ok (core.result.Result.Ok nextM)) :
      XChainStep s (.supersedeXClaim matchId cp now)
        { s with xmatches := fnUpdate s.xmatches matchId (some nextM) }

  | counterEquivocation
      (s : XChainLedger) (matchId : Nat) (stepA stepB : Std.U8) (digestsDistinct : Bool)
      (now : Std.I64) (m nextM : xchain_core.CoreXMatch)
      (hm : s.xmatches matchId = some m)
      (hplan : xchain_core.plan_counter_equivocation m stepA stepB digestsDistinct now =
        ok (core.result.Result.Ok nextM)) :
      XChainStep s (.counterEquivocation matchId stepA stepB digestsDistinct now)
        { s with xmatches := fnUpdate s.xmatches matchId (some nextM) }

  | localEquivocation
      (s : XChainLedger) (matchId : Nat) (stepA stepB : Std.U8) (digestsDistinct : Bool)
      (m nextM : xchain_core.CoreXMatch)
      (hm : s.xmatches matchId = some m)
      (hplan : xchain_core.plan_local_equivocation m stepA stepB digestsDistinct =
        ok (core.result.Result.Ok nextM)) :
      XChainStep s (.localEquivocation matchId stepA stepB digestsDistinct)
        { s with xmatches := fnUpdate s.xmatches matchId (some nextM) }

  | settleXMatch
      (s : XChainLedger) (matchId : Nat) (outcomeKind stepCount : Std.U8)
      (treasurySplitBps : Std.U16) (tournamentFinalized : Bool)
      (poolLamports poolRentFloor xmatchLamports xmatchRentFloor : Std.U64)
      (m : xchain_core.CoreXMatch) (plan : xchain_core.SettleXMatchPlan)
      (hm : s.xmatches matchId = some m)
      (hplan : xchain_core.plan_settle_xmatch m s.pool outcomeKind stepCount treasurySplitBps
        tournamentFinalized poolLamports poolRentFloor xmatchLamports xmatchRentFloor =
        ok (core.result.Result.Ok plan)) :
      XChainStep s
        (.settleXMatch matchId outcomeKind stepCount treasurySplitBps tournamentFinalized
          poolLamports poolRentFloor xmatchLamports xmatchRentFloor)
        { s with
            pool := plan.pool
            xmatches := fnUpdate s.xmatches matchId (some plan.xmatch)
            matchDisbursements := fnUpdate s.matchDisbursements matchId (s.matchDisbursements matchId + 1)
            totalPlayerPayouts := s.totalPlayerPayouts + plan.split.to_player.val
            totalTreasuryAndPrize :=
              s.totalTreasuryAndPrize + plan.effective_to_treasury.val + plan.effective_to_prize.val }

  | settleXClaim
      (s : XChainLedger) (matchId : Nat) (now : Std.I64)
      (treasurySplitBps : Std.U16) (tournamentFinalized : Bool)
      (poolLamports poolRentFloor xmatchLamports xmatchRentFloor : Std.U64)
      (m : xchain_core.CoreXMatch) (plan : xchain_core.SettleXMatchPlan)
      (hm : s.xmatches matchId = some m)
      (hplan : xchain_core.plan_settle_xclaim m s.pool now treasurySplitBps tournamentFinalized
        poolLamports poolRentFloor xmatchLamports xmatchRentFloor =
        ok (core.result.Result.Ok plan)) :
      XChainStep s
        (.settleXClaim matchId now treasurySplitBps tournamentFinalized
          poolLamports poolRentFloor xmatchLamports xmatchRentFloor)
        { s with
            pool := plan.pool
            xmatches := fnUpdate s.xmatches matchId (some plan.xmatch)
            matchDisbursements := fnUpdate s.matchDisbursements matchId (s.matchDisbursements matchId + 1)
            totalPlayerPayouts := s.totalPlayerPayouts + plan.split.to_player.val
            totalTreasuryAndPrize :=
              s.totalTreasuryAndPrize + plan.effective_to_treasury.val + plan.effective_to_prize.val }

  | refundXMatch
      (s : XChainLedger) (matchId : Nat) (kind : xchain_core.RefundKindCore) (now : Std.I64)
      (poolLamports poolRentFloor xmatchLamports xmatchRentFloor : Std.U64)
      (m : xchain_core.CoreXMatch) (plan : xchain_core.RefundXMatchPlan)
      (hm : s.xmatches matchId = some m)
      (hplan : xchain_core.plan_refund_xmatch m s.pool kind now
        poolLamports poolRentFloor xmatchLamports xmatchRentFloor =
        ok (core.result.Result.Ok plan)) :
      XChainStep s
        (.refundXMatch matchId kind now poolLamports poolRentFloor xmatchLamports xmatchRentFloor)
        { s with
            pool := plan.pool
            xmatches := fnUpdate s.xmatches matchId (some plan.xmatch)
            matchDisbursements := fnUpdate s.matchDisbursements matchId (s.matchDisbursements matchId + 1)
            totalPlayerPayouts := s.totalPlayerPayouts + plan.to_player.val }

inductive XChainTrace : XChainLedger → List XChainAction → XChainLedger → Prop where
  | nil (s : XChainLedger) : XChainTrace s [] s
  | cons {s0 s1 s2 : XChainLedger} {a : XChainAction} {rest : List XChainAction}
      (hstep : XChainStep s0 a s1)
      (htail : XChainTrace s1 rest s2) :
      XChainTrace s0 (a :: rest) s2

def ValidInitialXChainLedger (s : XChainLedger) : Prop :=
  (∀ mid, mid ≥ s.nextMatchId → s.xmatches mid = none ∧ s.matchDisbursements mid = 0) ∧
  (∀ mid, s.xmatches mid = none → s.matchDisbursements mid = 0) ∧
  (∀ mid m, s.xmatches mid = some m →
    (isTerminalMatchStatus m.status = false → s.matchDisbursements mid = 0) ∧
    (isTerminalMatchStatus m.status = true → s.matchDisbursements mid ≤ 1)) ∧
  (∀ mid m, s.xmatches mid = some m →
    xchain_core.flag_is_late_mirror_claim m.flags = ok true →
    (m.status = xchain_core.XMatchStatusCore.Claiming ∨ isTerminalMatchStatus m.status = true) ∧
    ∀ o lp1,
      xchain_core.outcome_from_u8 m.best_outcome_kind = ok (some o) →
      xchain_core.flag_is_p1 m.flags = ok lp1 →
      xchain_core.is_xleg_win_all o lp1 = ok false) ∧
  (∀ mid m, s.xmatches mid = some m →
    (m.local_equivocated = true ∨ m.counter_equivocated = true) →
    (m.status = xchain_core.XMatchStatusCore.Claiming ∨ isTerminalMatchStatus m.status = true) ∧
    m.best_step_count = xchain_core.EQUIVOCATION_FINAL_STEP) ∧
  (∀ mid m, s.xmatches mid = some m →
    m.local_equivocated = true → m.counter_equivocated = true →
    m.best_outcome_kind = 8#u8) ∧
  (s.pool.locked_lamports.val = activeLockedTranches s) ∧
  (poolTotalLamports s + activeMatchStakes s + s.totalPoolWithdrawals +
    s.totalPlayerPayouts + s.totalTreasuryAndPrize =
    s.totalPoolDeposits + s.totalPlayerStakes)

end SwarmXChainSpec

/-- Universal multi-match cross-chain pool solvency, late-mirror `WinAll` prevention,
    Byzantine equivocation slashing conservation/order-independence, and terminal-match
    immutability over all 47 Aeneas-extracted Rust MIR functions of `xchain_core`. -/
def statementProp : Prop :=
  ∀ (s0 s1 : SwarmXChainSpec.XChainLedger)
    (actions : List SwarmXChainSpec.XChainAction),
    SwarmXChainSpec.ValidInitialXChainLedger s0 →
    SwarmXChainSpec.XChainTrace s0 actions s1 →
    (s1.pool.locked_lamports.val = SwarmXChainSpec.activeLockedTranches s1) ∧
    (SwarmXChainSpec.poolTotalLamports s1 + SwarmXChainSpec.activeMatchStakes s1 +
      s1.totalPoolWithdrawals + s1.totalPlayerPayouts + s1.totalTreasuryAndPrize =
      s1.totalPoolDeposits + s1.totalPlayerStakes) ∧
    (∀ (mid : Nat) (m : xchain_core.CoreXMatch),
      s1.xmatches mid = some m →
      xchain_core.flag_is_late_mirror_claim m.flags = ok true →
      (∀ (o : xchain_core.XOutcomeCore) (lp1 : Bool),
        xchain_core.outcome_from_u8 m.best_outcome_kind = ok (some o) →
        xchain_core.flag_is_p1 m.flags = ok lp1 →
        xchain_core.is_xleg_win_all o lp1 = ok false) ∧
      (∀ (now : Std.I64) (bps : Std.U16) (fin : Bool)
        (pl pr ml mr : Std.U64) (plan : xchain_core.SettleXMatchPlan) (lp1 : Bool),
        xchain_core.plan_settle_xclaim m s1.pool now bps fin pl pr ml mr =
          ok (core.result.Result.Ok plan) →
        xchain_core.flag_is_p1 m.flags = ok lp1 →
        xchain_core.is_xleg_win_all plan.outcome lp1 = ok false ∧
        plan.tranche_consumed = 0#u64)) ∧
    (∀ (mid : Nat) (m : xchain_core.CoreXMatch),
      s1.xmatches mid = some m →
      ((m.local_equivocated = true ∨ m.counter_equivocated = true) →
        m.best_step_count = xchain_core.EQUIVOCATION_FINAL_STEP ∧
        xchain_core.can_settle_xmatch m = ok false) ∧
      (m.local_equivocated = true → m.counter_equivocated = true →
        m.best_outcome_kind = 8#u8)) ∧
    (∀ (mid : Nat), s1.matchDisbursements mid ≤ 1) ∧
    (∀ (mid : Nat) (m1 : xchain_core.CoreXMatch)
      (more : List SwarmXChainSpec.XChainAction)
      (s2 : SwarmXChainSpec.XChainLedger),
      s1.xmatches mid = some m1 →
      SwarmXChainSpec.isTerminalMatchStatus m1.status = true →
      SwarmXChainSpec.XChainTrace s1 more s2 →
      s2.xmatches mid = some m1 ∧ s2.matchDisbursements mid = s1.matchDisbursements mid)


/-!
  Machine-checked non-vacuity witness for
  `bidir-aeneas-xchain-byzantine-pool-solvency.lean` (Policy v7, Lean v4.36.0 + Aeneas):
  1. Proves `ValidInitialXChainLedger emptyLedger` (preconditions are inhabited).
  2. Constructs a real 6-step `XChainTrace` over the verbatim Aeneas-extracted `xchain_core`:
       poolDeposit(5M) -> createXMatch(1M) -> lockTranche(1M)
       -> openXClaim(late-mirror) -> supersedeXClaim(WinAll capped to HomogBothCorrect)
       -> settleXClaim(tranche_consumed = 0, full 1M tranche returned to pool)
     verifying exact pool conservation, active locked-tranche equality, late-mirror cap,
     and single-disbursement (`matchDisbursements <= 1`).
  3. Proves Byzantine equivocation order-independence: `counter -> local` and
     `local -> counter` both yield `best_outcome_kind = 8` (`TimeoutBothForfeit`)
     and `can_settle_xmatch = ok false`.
  Zero `sorry`, zero `native_decide`, standard Lean axioms only.
-/
namespace NonVacuousWitnessB2

open Aeneas.Std Result SwarmXChainSpec

private theorem uscalar_checked_sub_eval {ty} (x y : UScalar ty) :
    core.num.checked_sub_UScalar x y = if y.val ≤ x.val then some ⟨x.bv - y.bv⟩ else none := by
  have hs := core.num.checked_sub_UScalar_bv_spec x y
  cases hcs : core.num.checked_sub_UScalar x y with
  | none => rw [hcs] at hs; split_ifs <;> [omega; rfl]
  | some w => rw [hcs] at hs; split_ifs <;> [ (cases w; simp_all) ; omega ]

private theorem uscalar_checked_add_eval {ty} (x y : UScalar ty) :
    core.num.checked_add_UScalar x y = if x.val + y.val < 2 ^ ty.numBits then some ⟨x.bv + y.bv⟩ else none := by
  have hs := core.num.checked_add_UScalar_bv_spec x y
  have hmax : UScalar.max ty = 2 ^ ty.numBits - 1 := by simp [UScalar.max]
  have hpos : 0 < 2 ^ ty.numBits := Nat.two_pow_pos _
  cases hca : core.num.checked_add_UScalar x y with
  | none => rw [hca, hmax] at hs; split_ifs <;> [omega; rfl]
  | some w => rw [hca, hmax] at hs; split_ifs <;> [ (cases w; simp_all) ; omega ]

private theorem uscalar_checked_mul_eval {ty} (x y : UScalar ty) :
    core.num.checked_mul_UScalar x y = if x.val * y.val < 2 ^ ty.numBits then some ⟨x.bv * y.bv⟩ else none := by
  have hs := core.num.checked_mul_UScalar_bv_spec x y
  have hmax : UScalar.max ty = 2 ^ ty.numBits - 1 := by simp [UScalar.max]
  have hpos : 0 < 2 ^ ty.numBits := Nat.two_pow_pos _
  cases hcm : core.num.checked_mul_UScalar x y with
  | none => rw [hcm, hmax] at hs; split_ifs <;> [omega; rfl]
  | some w => rw [hcm, hmax] at hs; split_ifs <;> [ (cases w; simp_all) ; omega ]

private theorem uscalar_checked_div_eval {ty} (x y : UScalar ty) :
    core.num.checked_div_UScalar x y = if y.val ≠ 0 then some ⟨x.bv / y.bv⟩ else none := by
  have hs := core.num.checked_div_UScalar_bv_spec x y
  cases hcd : core.num.checked_div_UScalar x y with
  | none => rw [hcd] at hs; split_ifs <;> [omega; rfl]
  | some w => rw [hcd] at hs; split_ifs <;> [ (cases w; simp_all) ; omega ]

private theorem iscalar_checked_add_eval {ty} (x y : IScalar ty) :
    core.num.checked_add_IScalar x y =
      if IScalar.min ty ≤ x.val + y.val ∧ x.val + y.val ≤ IScalar.max ty then some ⟨x.bv + y.bv⟩ else none := by
  have hs := core.num.checked_add_IScalar_bv_spec x y
  cases hca : core.num.checked_add_IScalar x y with
  | none => rw [hca] at hs; split_ifs with h <;> [exact absurd h hs; rfl]
  | some w => rw [hca] at hs; split_ifs with h <;> [ (cases w; simp_all) ; exact absurd ⟨hs.1, hs.2.1⟩ h ]

private theorem iscalar_checked_mul_eval {ty} (x y : IScalar ty) :
    core.num.checked_mul_IScalar x y =
      if IScalar.min ty ≤ x.val * y.val ∧ x.val * y.val ≤ IScalar.max ty then some ⟨x.bv * y.bv⟩ else none := by
  have hs := core.num.checked_mul_IScalar_bv_spec x y
  cases hcm : core.num.checked_mul_IScalar x y with
  | none => rw [hcm] at hs; split_ifs with h <;> [exact absurd h hs; rfl]
  | some w => rw [hcm] at hs; split_ifs with h <;> [ (cases w; simp_all) ; exact absurd ⟨hs.1, hs.2.1⟩ h ]

private theorem ofu_0 : xchain_core.outcome_from_u8 0#u8 = ok (some .HomogBothCorrect) := rfl
private theorem ofu_4 : xchain_core.outcome_from_u8 4#u8 = ok (some .HeteroP1Wins) := rfl
private theorem ofu_6 : xchain_core.outcome_from_u8 6#u8 = ok (some .TimeoutP1Wins) := rfl
private theorem ofu_7 : xchain_core.outcome_from_u8 7#u8 = ok (some .TimeoutP2Wins) := rfl
private theorem ofu_8 : xchain_core.outcome_from_u8 8#u8 = ok (some .TimeoutBothForfeit) := rfl
private theorem dco_lose : xchain_core.derive_claim_outcome 1#u8 255#u8 255#u8 2#u8 1#u8 = ok .TimeoutP2Wins := by
  unfold xchain_core.derive_claim_outcome xchain_core.TERMINAL_STEP_COUNT
  have h1 : (1#u8 = 4#u8) = False := by decide
  simp only [h1, ↓reduceIte]; rfl
private theorem dco_win : xchain_core.derive_claim_outcome 3#u8 1#u8 255#u8 1#u8 1#u8 = ok .TimeoutP1Wins := by
  unfold xchain_core.derive_claim_outcome xchain_core.TERMINAL_STEP_COUNT xchain_core.GUESS_UNREVEALED
  simp +decide
private theorem md_500k : xchain_core.mul_div_u64 (500000#64#uscalar) (5000#64#uscalar) 10000#u64 = ok (some 250000#u64) := by
  simp only [xchain_core.mul_div_u64, U128.checked_mul, U128.checked_div,
    uscalar_checked_mul_eval, uscalar_checked_div_eval,
    xchain_core.core.option.Option.Insts.CoreOpsTry_traitTry.branch,
    xchain_core.core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual,
    UScalar.cast, lift]; simp +decide
private theorem md_1m : xchain_core.mul_div_u64 1000000#u64 (5000#64#uscalar) 10000#u64 = ok (some 500000#u64) := by
  simp only [xchain_core.mul_div_u64, U128.checked_mul, U128.checked_div,
    uscalar_checked_mul_eval, uscalar_checked_div_eval,
    xchain_core.core.option.Option.Insts.CoreOpsTry_traitTry.branch,
    xchain_core.core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual,
    UScalar.cast, lift]; simp +decide

local syntax "eval_b2" : tactic
local macro_rules
  | `(tactic| eval_b2) => `(tactic|
      simp only [
        ofu_0, ofu_4, ofu_6, ofu_7, ofu_8, dco_lose, dco_win,
        xchain_core.plan_pool_deposit,
        xchain_core.plan_create_xmatch, xchain_core.pack_initial_flags,
        xchain_core.plan_lock_tranche, xchain_core.can_lock_xtranche,
        xchain_core.plan_daily_tranche_rollover, xchain_core.claim_window_end,
        xchain_core.plan_open_xclaim, xchain_core.validate_open_xclaim_window,
        xchain_core.validate_open_claim_step, xchain_core.compute_refund_timeout_opens_at,
        xchain_core.is_xleg_lose_all, xchain_core.is_xleg_win_all,
        xchain_core.flag_is_p1, xchain_core.flag_is_late_mirror_claim,
        xchain_core.set_late_mirror_claim_flag, xchain_core.set_claim_extended_flag,
        xchain_core.maybe_extend_claim_window, xchain_core.outcome_to_u8,
        xchain_core.is_timeout_outcome, xchain_core.outcome_local_won,
        xchain_core.plan_supersede_xclaim, xchain_core.validate_supersede_window,
        xchain_core.validate_supersede_step, xchain_core.cap_late_mirror_outcome,
        xchain_core.plan_counter_equivocation, xchain_core.can_submit_counter_equivocation,
        xchain_core.plan_local_equivocation, xchain_core.can_prove_local_equivocation,
        xchain_core.equivocation_outcome,
        xchain_core.can_settle_xmatch,
        xchain_core.plan_settle_xclaim,
        xchain_core.plan_execute_settlement, xchain_core.compute_xleg_payoff,
        xchain_core.route_xleg_prize_for_tournament,
        xchain_core.BPS_DENOMINATOR, xchain_core.MIN_TREASURY_SPLIT_BPS,
        xchain_core.MAX_TREASURY_SPLIT_BPS, xchain_core.TERMINAL_STEP_COUNT,
        xchain_core.EQUIVOCATION_FINAL_STEP, xchain_core.GUESS_UNREVEALED,
        xchain_core.MAX_CLAIM_WINDOW_MULTIPLIER, xchain_core.PLAYER_IS_P1_MASK,
        xchain_core.CLAIM_EXTENDED_FLAG, xchain_core.LATE_MIRROR_CLAIM_FLAG,
        core.option.Option.ok_or,
        core.result.Result.Insts.CoreOpsTry.branch,
        core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual,
        xchain_core.core.option.Option.Insts.CoreOpsTry_traitTry.branch,
        xchain_core.core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual,
        core.num.U64.saturating_sub,
        U64.checked_add, U64.checked_sub, U64.checked_mul, U64.checked_div,
        U128.checked_mul, U128.checked_div,
        I64.checked_add, I128.checked_add, I128.checked_mul,
        uscalar_checked_sub_eval, uscalar_checked_add_eval,
        uscalar_checked_mul_eval, uscalar_checked_div_eval,
        iscalar_checked_add_eval, iscalar_checked_mul_eval,
        UScalar.saturating_sub,
        IScalar.min, IScalar.max, IScalar.cMin, IScalar.cMax,
        UScalar.cast, IScalar.cast,
        lift] <;> simp +decide [md_500k, md_1m])

private abbrev initPool : xchain_core.CoreXPool :=
  { free_lamports := 0#u64, locked_lamports := 0#u64, max_tranche_lamports := 10000000#u64, max_claim_window_secs := 300#u32, skew_margin_secs := 30#u32 }

private abbrev initWin : xchain_core.DailyTrancheWindow :=
  { daily_tranche_cap := 20000000#u64, window_start := 0#i64, locked_in_window := 0#u64, window_secs := 86400#i64 }

private def emptyLedger : XChainLedger :=
  { pool := initPool, dailyWindow := some initWin, nextMatchId := 0, xmatches := fun _ => none, matchDisbursements := fun _ => 0, totalPoolDeposits := 0, totalPoolWithdrawals := 0, totalPlayerStakes := 0, totalPlayerPayouts := 0, totalTreasuryAndPrize := 0 }

theorem witness_initial_xchain_ledger_valid : ValidInitialXChainLedger emptyLedger := by
  refine ⟨?_, ?_, ?_, ?_, ?_, ?_, rfl, rfl⟩
  · intro _ _; exact ⟨rfl, rfl⟩
  · intro _ _; rfl
  · intro _ _ h; cases h
  · intro _ _ h; cases h
  · intro _ _ h; cases h
  · intro _ _ h; cases h

private abbrev cpLoseP1 : xchain_core.CoreCheckpoint :=
  { step_count := 1#u8, p1_guess := 255#u8, p2_guess := 255#u8, first_committer := 2#u8, matchup_type := 1#u8 }
private abbrev cpWinP1 : xchain_core.CoreCheckpoint :=
  { step_count := 3#u8, p1_guess := 1#u8, p2_guess := 255#u8, first_committer := 1#u8, matchup_type := 1#u8 }
private abbrev pool1 : xchain_core.CoreXPool := { initPool with free_lamports := 5000000#u64 }
private abbrev pool2 : xchain_core.CoreXPool := { initPool with free_lamports := 4000000#u64, locked_lamports := 1000000#u64 }
private abbrev m0 : xchain_core.CoreXMatch :=
  { flags := 1#u8, stake_lamports := 1000000#u64, tranche_lamports := 0#u64, fund_deadline := 200#i64, match_deadline := 500#i64, locked_at := 0#i64, claim_window_end := 0#i64, claim_window_secs := 0#u32, best_step_count := 0#u8, best_outcome_kind := 0#u8, local_equivocated := false, counter_equivocated := false, status := .Funded }
private abbrev m0_locked : xchain_core.CoreXMatch :=
  { m0 with tranche_lamports := 1000000#u64, locked_at := 90000#i64, claim_window_end := 600#i64, claim_window_secs := 100#u32, status := .Locked }
private abbrev win1 : xchain_core.DailyTrancheWindow :=
  { daily_tranche_cap := 20000000#u64, window_start := 90000#i64, locked_in_window := 1000000#u64, window_secs := 86400#i64 }
private abbrev lp0 : xchain_core.LockTranchePlan := { xmatch := m0_locked, pool := pool2, daily_window := some win1 }
private abbrev m0_late : xchain_core.CoreXMatch :=
  { m0_locked with flags := 7#u8, claim_window_end := 800#i64, best_step_count := 1#u8, best_outcome_kind := 7#u8, status := .Claiming }
private abbrev m0_sup : xchain_core.CoreXMatch :=
  { m0_late with claim_window_end := 850#i64, best_step_count := 3#u8, best_outcome_kind := 0#u8 }
private abbrev sp0 : xchain_core.SettleXMatchPlan :=
  { xmatch := { m0_sup with status := .ClaimSettled }, pool := pool1, outcome := .HomogBothCorrect, split := { to_player := 1000000#u64, to_treasury := 0#u64, to_prize := 0#u64, to_pool_reimburse := 0#u64, tranche_released := 1000000#u64 }, effective_to_treasury := 0#u64, effective_to_prize := 0#u64, tranche_consumed := 0#u64, from_match_to_player := 1000000#u64, from_match_total := 1000000#u64, local_player_won := true }

theorem witness_6step_late_mirror_cap_trace :
    ∃ acts sFinal,
      ValidInitialXChainLedger emptyLedger ∧
      XChainTrace emptyLedger acts sFinal ∧
      sFinal.pool.locked_lamports.val = activeLockedTranches sFinal ∧
      poolTotalLamports sFinal + activeMatchStakes sFinal + sFinal.totalPoolWithdrawals + sFinal.totalPlayerPayouts + sFinal.totalTreasuryAndPrize =
        sFinal.totalPoolDeposits + sFinal.totalPlayerStakes ∧
      xchain_core.flag_is_late_mirror_claim m0_sup.flags = ok true ∧
      sp0.tranche_consumed = 0#u64 ∧
      (∀ mid, sFinal.matchDisbursements mid ≤ 1) := by
  have h1 : xchain_core.plan_pool_deposit initPool 5000000#u64 = ok (core.result.Result.Ok pool1) := by eval_b2
  have h2 : xchain_core.plan_create_xmatch true 1000000#u64 200#i64 500#i64 100#i64 = ok (core.result.Result.Ok m0) := by eval_b2
  have h3 : xchain_core.plan_lock_tranche m0 pool1 (some initWin) 1000000#u64 100#u32 90000#i64 = ok (core.result.Result.Ok lp0) := by eval_b2
  have h4 : xchain_core.plan_open_xclaim m0_locked pool2 cpLoseP1 700#i64 = ok (core.result.Result.Ok m0_late) := by eval_b2
  have h5 : xchain_core.plan_supersede_xclaim m0_late cpWinP1 750#i64 = ok (core.result.Result.Ok m0_sup) := by eval_b2
  have h6 : xchain_core.plan_settle_xclaim m0_sup pool2 1000#i64 5000#u16 false 50000000#u64 1000000#u64 50000000#u64 1000000#u64 = ok (core.result.Result.Ok sp0) := by eval_b2
  let s1 : XChainLedger := { emptyLedger with pool := pool1, totalPoolDeposits := emptyLedger.totalPoolDeposits + 5000000 }
  let s2 : XChainLedger := { s1 with nextMatchId := 1, xmatches := fnUpdate s1.xmatches 0 (some m0), totalPlayerStakes := s1.totalPlayerStakes + m0.stake_lamports.val }
  let s3 : XChainLedger := { s2 with pool := lp0.pool, dailyWindow := lp0.daily_window, xmatches := fnUpdate s2.xmatches 0 (some lp0.xmatch) }
  let s4 : XChainLedger := { s3 with xmatches := fnUpdate s3.xmatches 0 (some m0_late) }
  let s5 : XChainLedger := { s4 with xmatches := fnUpdate s4.xmatches 0 (some m0_sup) }
  let s6 : XChainLedger :=
    { s5 with pool := sp0.pool, xmatches := fnUpdate s5.xmatches 0 (some sp0.xmatch), matchDisbursements := fnUpdate s5.matchDisbursements 0 (s5.matchDisbursements 0 + 1), totalPlayerPayouts := s5.totalPlayerPayouts + sp0.split.to_player.val, totalTreasuryAndPrize := s5.totalTreasuryAndPrize + sp0.effective_to_treasury.val + sp0.effective_to_prize.val }
  have hstep1 : XChainStep emptyLedger _ s1 := XChainStep.poolDeposit emptyLedger 5000000#u64 pool1 h1
  have hstep2 : XChainStep s1 _ s2 := XChainStep.createXMatch s1 true 1000000#u64 200#i64 500#i64 100#i64 m0 h2
  have hstep3 : XChainStep s2 _ s3 := XChainStep.lockTranche s2 0 1000000#u64 100#u32 90000#i64 m0 lp0 rfl h3
  have hstep4 : XChainStep s3 _ s4 := XChainStep.openXClaim s3 0 cpLoseP1 700#i64 m0_locked m0_late rfl h4
  have hstep5 : XChainStep s4 _ s5 := XChainStep.supersedeXClaim s4 0 cpWinP1 750#i64 m0_late m0_sup rfl h5
  have hstep6 : XChainStep s5 _ s6 := XChainStep.settleXClaim s5 0 1000#i64 5000#u16 false 50000000#u64 1000000#u64 50000000#u64 1000000#u64 m0_sup sp0 rfl h6
  have htrace :=
    XChainTrace.cons hstep1 (XChainTrace.cons hstep2 (XChainTrace.cons hstep3
    (XChainTrace.cons hstep4 (XChainTrace.cons hstep5 (XChainTrace.cons hstep6
    (XChainTrace.nil s6))))))
  refine ⟨_, s6, witness_initial_xchain_ledger_valid, htrace, ?_, ?_, by eval_b2, rfl, ?_⟩
  · simp [s6, s5, s4, s3, s2, activeLockedTranches, natSumRange, fnUpdate, hasLockedTrancheStatus]
  · simp [s6, s5, s4, s3, s2, s1, poolTotalLamports, activeMatchStakes, natSumRange, fnUpdate, isActiveMatchStatus, emptyLedger]
  · intro mid
    by_cases h0 : mid = 0
    · subst h0; simp [s6, s5, s4, s3, s2, s1, fnUpdate, emptyLedger]
    · simp [s6, s5, s4, s3, s2, s1, fnUpdate, emptyLedger, h0]

private abbrev mEq : xchain_core.CoreXMatch :=
  { flags := 1#u8, stake_lamports := 1000000#u64, tranche_lamports := 1000000#u64, fund_deadline := 200#i64, match_deadline := 500#i64, locked_at := 150#i64, claim_window_end := 600#i64, claim_window_secs := 100#u32, best_step_count := 0#u8, best_outcome_kind := 0#u8, local_equivocated := false, counter_equivocated := false, status := .Locked }
private abbrev mEqC : xchain_core.CoreXMatch :=
  { mEq with flags := 3#u8, claim_window_end := 650#i64, status := .Claiming, counter_equivocated := true, best_step_count := 255#u8, best_outcome_kind := 6#u8 }
private abbrev mEqL : xchain_core.CoreXMatch :=
  { mEq with status := .Claiming, local_equivocated := true, best_step_count := 255#u8, best_outcome_kind := 7#u8 }
private abbrev mEqCL : xchain_core.CoreXMatch := { mEqC with local_equivocated := true, best_outcome_kind := 8#u8 }
private abbrev mEqLC : xchain_core.CoreXMatch :=
  { mEqL with flags := 3#u8, claim_window_end := 650#i64, counter_equivocated := true, best_outcome_kind := 8#u8 }

theorem witness_equivocation_order_independence :
    xchain_core.plan_counter_equivocation mEq 2#u8 2#u8 true 550#i64 = ok (core.result.Result.Ok mEqC) ∧
    xchain_core.plan_local_equivocation mEq 2#u8 2#u8 true = ok (core.result.Result.Ok mEqL) ∧
    xchain_core.plan_local_equivocation mEqC 3#u8 3#u8 true = ok (core.result.Result.Ok mEqCL) ∧
    xchain_core.plan_counter_equivocation mEqL 3#u8 3#u8 true 550#i64 = ok (core.result.Result.Ok mEqLC) ∧
    xchain_core.can_settle_xmatch mEqCL = ok false ∧
    xchain_core.can_settle_xmatch mEqLC = ok false := by
  refine ⟨?_, ?_, ?_, ?_, ?_, ?_⟩ <;> eval_b2

end NonVacuousWitnessB2
