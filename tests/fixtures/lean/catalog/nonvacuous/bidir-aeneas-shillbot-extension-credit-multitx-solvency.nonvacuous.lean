-- SPDX-License-Identifier: Apache-2.0
-- @lean-policy: 7
-- @aeneas-crates: shillbot-core, extension-credit-core
-- @aeneas-rev: 7d2dc3990a5947c7769da8ef5e16c028fc49b592
-- @charon-rev: e24d723784bbaf54f33165d3b50ef1fe056de168
-- @rust-sources: crates/shillbot-core/src/lib.rs, crates/extension-credit-core/src/lib.rs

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
# Bidirectional Real-Code Smart-Contract FV (Policy v7 / Aeneas): Shillbot + Extension-Credit Multi-Transaction Cross-Program Solvency

Mechanically extracted via Charon + Aeneas (zero axioms, zero hand-simplified proxies) directly from
Swarm's production Solana program cores:
- `crates/shillbot-core/src/lib.rs` (all 36 Rust MIR functions inside `namespace shillbot_core`)
- `crates/extension-credit-core/src/lib.rs` (all 9 Rust MIR functions inside `namespace extension_credit_core`)

Over arbitrary finite sequences (`List ProtocolAction`) of interleaved `shillbot_core` and
`extension_credit_core` planner transitions (including cross-program routing of task payouts into
live or closed extension-credit advance vaults), `statementProp` asserts that every reachable
ledger state from any valid initial ledger satisfies:
1. Exact global lamport conservation across all active Task escrows, active Challenge bonds, and
   Extension-Credit advance vaults (`totalHeldLamports s1 + s1.totalOutflows = s1.totalInflows`);
2. Strict advance recoupment bound (`recouped_lamports <= principal_lamports`) across all advances;
3. Permanent terminal-task immutability and single-disbursement safety: no task in a terminal state
   (`Finalized`, `Resolved`, `Expired`, `EmergencyReturned`) can ever transition again or disburse
   a second payout across any finite continuation trace.

Bidirectional campaign (`-- swarm:polarity=bidirectional`, 336h responsible-disclosure embargo on
disproofs): earn the full bounty either by proving `theorem proof : statementProp` or by proving
`theorem disproof : ¬ statementProp` exhibiting a concrete cross-program solvency/safety counterexample.
-/

namespace shillbot_core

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

/-- [shillbot_core::MAX_SCORE]
    Source: 'crates/shillbot-core/src/lib.rs', lines 19:0-19:37
    Visibility: public -/
@[global_simps, irreducible] def MAX_SCORE : Std.U64 := 1000000#u64

/-- [shillbot_core::BPS_DENOMINATOR]
    Source: 'crates/shillbot-core/src/lib.rs', lines 21:0-21:40
    Visibility: public -/
@[global_simps, irreducible] def BPS_DENOMINATOR : Std.U64 := 10000#u64

/-- [shillbot_core::MIN_PROTOCOL_FEE_BPS]
    Source: 'crates/shillbot-core/src/lib.rs', lines 23:0-23:42
    Visibility: public -/
@[global_simps, irreducible] def MIN_PROTOCOL_FEE_BPS : Std.U16 := 100#u16

/-- [shillbot_core::MAX_PROTOCOL_FEE_BPS]
    Source: 'crates/shillbot-core/src/lib.rs', lines 25:0-25:44
    Visibility: public -/
@[global_simps, irreducible] def MAX_PROTOCOL_FEE_BPS : Std.U16 := 2500#u16

/-- [shillbot_core::MIN_CHALLENGE_BOND_MULTIPLIER]
    Source: 'crates/shillbot-core/src/lib.rs', lines 27:0-27:48
    Visibility: public -/
@[global_simps, irreducible] def MIN_CHALLENGE_BOND_MULTIPLIER : Std.U8 := 2#u8

/-- [shillbot_core::MAX_CHALLENGE_BOND_MULTIPLIER]
    Source: 'crates/shillbot-core/src/lib.rs', lines 29:0-29:49
    Visibility: public -/
@[global_simps, irreducible]
def MAX_CHALLENGE_BOND_MULTIPLIER : Std.U8 := 10#u8

/-- [shillbot_core::MAX_CONTENT_ID_LENGTH]
    Source: 'crates/shillbot-core/src/lib.rs', lines 31:0-31:43
    Visibility: public -/
@[global_simps, irreducible] def MAX_CONTENT_ID_LENGTH : Std.U64 := 256#u64

/-- [shillbot_core::MIN_CAMPAIGN_ESCROW_LAMPORTS]
    Source: 'crates/shillbot-core/src/lib.rs', lines 33:0-33:56
    Visibility: public -/
@[global_simps, irreducible]
def MIN_CAMPAIGN_ESCROW_LAMPORTS : Std.U64 := 5000000#u64

/-- [shillbot_core::MIN_ONCHAIN_ACTION_ATTESTATION_DELAY_SECONDS]
    Source: 'crates/shillbot-core/src/lib.rs', lines 35:0-35:65
    Visibility: public -/
@[global_simps, irreducible]
def MIN_ONCHAIN_ACTION_ATTESTATION_DELAY_SECONDS : Std.U32 := 60#u32

/-- [shillbot_core::MIN_STANDARD_ATTESTATION_DELAY_SECONDS]
    Source: 'crates/shillbot-core/src/lib.rs', lines 37:0-37:62
    Visibility: public -/
@[global_simps, irreducible]
def MIN_STANDARD_ATTESTATION_DELAY_SECONDS : Std.U32 := 3600#u32

/-- [shillbot_core::MAX_ATTESTATION_DELAY_OVERRIDE_SECONDS]
    Source: 'crates/shillbot-core/src/lib.rs', lines 39:0-39:66
    Visibility: public -/
@[global_simps, irreducible]
def MAX_ATTESTATION_DELAY_OVERRIDE_SECONDS : Std.U32 := 2592000#u32

/-- [shillbot_core::MIN_ONCHAIN_ACTION_CHALLENGE_WINDOW_SECONDS]
    Source: 'crates/shillbot-core/src/lib.rs', lines 41:0-41:65
    Visibility: public -/
@[global_simps, irreducible]
def MIN_ONCHAIN_ACTION_CHALLENGE_WINDOW_SECONDS : Std.U32 := 900#u32

/-- [shillbot_core::MIN_STANDARD_CHALLENGE_WINDOW_SECONDS]
    Source: 'crates/shillbot-core/src/lib.rs', lines 43:0-43:61
    Visibility: public -/
@[global_simps, irreducible]
def MIN_STANDARD_CHALLENGE_WINDOW_SECONDS : Std.U32 := 3600#u32

/-- [shillbot_core::MAX_CHALLENGE_WINDOW_OVERRIDE_SECONDS]
    Source: 'crates/shillbot-core/src/lib.rs', lines 45:0-45:63
    Visibility: public -/
@[global_simps, irreducible]
def MAX_CHALLENGE_WINDOW_OVERRIDE_SECONDS : Std.U32 := 604800#u32

/-- [shillbot_core::MIN_VERIFICATION_TIMEOUT_OVERRIDE_SECONDS]
    Source: 'crates/shillbot-core/src/lib.rs', lines 47:0-47:66
    Visibility: public -/
@[global_simps, irreducible]
def MIN_VERIFICATION_TIMEOUT_OVERRIDE_SECONDS : Std.U32 := 86400#u32

/-- [shillbot_core::MAX_VERIFICATION_TIMEOUT_OVERRIDE_SECONDS]
    Source: 'crates/shillbot-core/src/lib.rs', lines 49:0-49:69
    Visibility: public -/
@[global_simps, irreducible]
def MAX_VERIFICATION_TIMEOUT_OVERRIDE_SECONDS : Std.U32 := 2592000#u32

/-- [shillbot_core::MAX_TASK_DEADLINE_HORIZON_SECONDS]
    Source: 'crates/shillbot-core/src/lib.rs', lines 51:0-51:62
    Visibility: public -/
@[global_simps, irreducible]
def MAX_TASK_DEADLINE_HORIZON_SECONDS : Std.I64 := 31536000#i64

/-- [shillbot_core::MAX_ONCHAIN_ACTION_DEADLINE_HORIZON_SECONDS]
    Source: 'crates/shillbot-core/src/lib.rs', lines 53:0-53:71
    Visibility: public -/
@[global_simps, irreducible]
def MAX_ONCHAIN_ACTION_DEADLINE_HORIZON_SECONDS : Std.I64 := 7776000#i64

/-- [shillbot_core::SCORE_ZERO_COOLDOWN_SECONDS]
    Source: 'crates/shillbot-core/src/lib.rs', lines 55:0-55:48
    Visibility: public -/
@[global_simps, irreducible]
def SCORE_ZERO_COOLDOWN_SECONDS : Std.I64 := 60#i64

/-- [shillbot_core::MIN_RATE_LIMIT_WINDOW_SECONDS]
    Source: 'crates/shillbot-core/src/lib.rs', lines 57:0-57:50
    Visibility: public -/
@[global_simps, irreducible]
def MIN_RATE_LIMIT_WINDOW_SECONDS : Std.I64 := 60#i64

/-- [shillbot_core::MAX_RATE_LIMIT_WINDOW_SECONDS]
    Source: 'crates/shillbot-core/src/lib.rs', lines 59:0-59:54
    Visibility: public -/
@[global_simps, irreducible]
def MAX_RATE_LIMIT_WINDOW_SECONDS : Std.I64 := 86400#i64

/-- [shillbot_core::MIN_TASKS_PER_RATE_WINDOW]
    Source: 'crates/shillbot-core/src/lib.rs', lines 61:0-61:45
    Visibility: public -/
@[global_simps, irreducible] def MIN_TASKS_PER_RATE_WINDOW : Std.U32 := 1#u32

/-- [shillbot_core::MAX_TASKS_PER_RATE_WINDOW_CEILING]
    Source: 'crates/shillbot-core/src/lib.rs', lines 63:0-63:55
    Visibility: public -/
@[global_simps, irreducible]
def MAX_TASKS_PER_RATE_WINDOW_CEILING : Std.U32 := 100#u32

/-- [shillbot_core::MIN_DISPUTE_RESOLUTION_WINDOW_SECONDS]
    Source: 'crates/shillbot-core/src/lib.rs', lines 65:0-65:61
    Visibility: public -/
@[global_simps, irreducible]
def MIN_DISPUTE_RESOLUTION_WINDOW_SECONDS : Std.I64 := 3600#i64

/-- [shillbot_core::MAX_DISPUTE_RESOLUTION_WINDOW_SECONDS]
    Source: 'crates/shillbot-core/src/lib.rs', lines 67:0-67:65
    Visibility: public -/
@[global_simps, irreducible]
def MAX_DISPUTE_RESOLUTION_WINDOW_SECONDS : Std.I64 := 2592000#i64

/-- [shillbot_core::PLATFORM_LEAN_PROOF]
    Source: 'crates/shillbot-core/src/lib.rs', lines 72:0-72:39
    Visibility: public -/
@[global_simps, irreducible] def PLATFORM_LEAN_PROOF : Std.U8 := 10#u8

/-- [shillbot_core::PLATFORM_ONCHAIN_ACTION]
    Source: 'crates/shillbot-core/src/lib.rs', lines 74:0-74:43
    Visibility: public -/
@[global_simps, irreducible] def PLATFORM_ONCHAIN_ACTION : Std.U8 := 11#u8

/-- [shillbot_core::VERIFICATION_KIND_ORACLE_METRICS]
    Source: 'crates/shillbot-core/src/lib.rs', lines 77:0-77:51
    Visibility: public -/
@[global_simps, irreducible]
def VERIFICATION_KIND_ORACLE_METRICS : Std.U8 := 0#u8

/-- [shillbot_core::VERIFICATION_KIND_DETERMINISTIC_ATTESTED]
    Source: 'crates/shillbot-core/src/lib.rs', lines 79:0-79:59
    Visibility: public -/
@[global_simps, irreducible]
def VERIFICATION_KIND_DETERMINISTIC_ATTESTED : Std.U8 := 1#u8

/-- [shillbot_core::PAYOUT_ROUTE_UNSET_OR_LEGACY]
    Source: 'crates/shillbot-core/src/lib.rs', lines 82:0-82:47
    Visibility: public -/
@[global_simps, irreducible] def PAYOUT_ROUTE_UNSET_OR_LEGACY : Std.U8 := 0#u8

/-- [shillbot_core::PAYOUT_ROUTE_SYSTEM_WALLET]
    Source: 'crates/shillbot-core/src/lib.rs', lines 84:0-84:45
    Visibility: public -/
@[global_simps, irreducible] def PAYOUT_ROUTE_SYSTEM_WALLET : Std.U8 := 2#u8

/-- [shillbot_core::SESSION_CLAIM_TASK_BIT]
    Source: 'crates/shillbot-core/src/lib.rs', lines 87:0-87:44
    Visibility: public -/
@[global_simps, irreducible] def SESSION_CLAIM_TASK_BIT : Std.U8 := 1#u8

/-- [shillbot_core::SESSION_SUBMIT_WORK_BIT]
    Source: 'crates/shillbot-core/src/lib.rs', lines 88:0-88:45
    Visibility: public -/
@[global_simps, irreducible] def SESSION_SUBMIT_WORK_BIT : Std.U8 := 2#u8

/-- [shillbot_core::SESSION_DEFINED_BITS]
    Source: 'crates/shillbot-core/src/lib.rs', lines 89:0-89:42
    Visibility: public -/
@[global_simps, irreducible] def SESSION_DEFINED_BITS : Std.U8 := 3#u8

/-- [shillbot_core::TaskStatusCore]
    Source: 'crates/shillbot-core/src/lib.rs', lines 96:0-107:1
    Visibility: public -/
@[discriminant u8]
inductive TaskStatusCore where
| Open : TaskStatusCore
| Claimed : TaskStatusCore
| Submitted : TaskStatusCore
| Verified : TaskStatusCore
| Finalized : TaskStatusCore
| Disputed : TaskStatusCore
| Resolved : TaskStatusCore
| Approved : TaskStatusCore
| Expired : TaskStatusCore
| EmergencyReturned : TaskStatusCore

/-- [shillbot_core::ClaimBundleMode]
    Source: 'crates/shillbot-core/src/lib.rs', lines 112:0-119:1
    Visibility: public -/
@[discriminant u8]
inductive ClaimBundleMode where
| Standalone : ClaimBundleMode
| AtomicSubmitM1 : ClaimBundleMode
| AtomicVerifiedM2 : ClaimBundleMode

/-- [shillbot_core::CoreError]
    Source: 'crates/shillbot-core/src/lib.rs', lines 124:0-172:1
    Visibility: public -/
@[discriminant u8]
inductive CoreError where
| InvalidTaskState : CoreError
| NotTaskClient : CoreError
| NotTaskAgent : CoreError
| NotAuthority : CoreError
| DeadlineExpired : CoreError
| ClaimBufferInsufficient : CoreError
| SubmitMarginInsufficient : CoreError
| MaxConcurrentClaimsExceeded : CoreError
| AttestationStale : CoreError
| ScoreOutOfBounds : CoreError
| ChallengeWindowClosed : CoreError
| ChallengeWindowOpen : CoreError
| InsufficientBond : CoreError
| VerificationTimeoutNotReached : CoreError
| InvalidSessionDelegate : CoreError
| ArithmeticOverflow : CoreError
| PaymentExceedsEscrow : CoreError
| ContentIdTooLong : CoreError
| ProtocolFeeBoundsExceeded : CoreError
| QualityThresholdBoundsExceeded : CoreError
| ProtocolPaused : CoreError
| PlatformPaused : CoreError
| InvalidPlatform : CoreError
| OracleAuthorityMismatch : CoreError
| SessionExpired : CoreError
| TimingOverrideOutOfBounds : CoreError
| InvalidVerificationHash : CoreError
| RateLimitExceeded : CoreError
| InvalidParameter : CoreError
| NoActiveClaim : CoreError
| AgentStateHasActiveClaims : CoreError
| PayoutRouteLocked : CoreError
| InvalidPayoutTarget : CoreError
| InvalidVerificationKind : CoreError
| VerificationKindMismatch : CoreError
| AttestedScoreNotBinary : CoreError
| QualityThresholdTooHighForBinary : CoreError
| ArmsLengthViolation : CoreError
| DisputeWindowDisabled : CoreError
| DisputeWindowStillOpen : CoreError
| InvalidTimeoutOrdering : CoreError
| InvalidInstructionBundle : CoreError
| DevnetOnly : CoreError
| BelowMinimumEscrow : CoreError
| DeadlineTooFarInFuture : CoreError
| VerificationTimeoutExceeded : CoreError
| StrikeCooldownActive : CoreError

/-- [shillbot_core::CoreGlobalParams]
    Source: 'crates/shillbot-core/src/lib.rs', lines 176:0-192:1
    Visibility: public -/
structure CoreGlobalParams where
  protocol_fee_bps : Std.U16
  quality_threshold : Std.U64
  challenge_window_seconds : Std.I64
  verification_timeout_seconds : Std.I64
  attestation_delay_seconds : Std.I64
  staleness_window_seconds : Std.I64
  max_concurrent_claims : Std.U8
  challenge_bond_multiplier_bps : Std.U16
  bond_slash_treasury_bps : Std.U16
  paused : Bool
  paused_platforms : Std.U16
  rate_limit_window_seconds : Std.I64
  max_tasks_per_rate_window : Std.U32
  dispute_resolution_window_seconds : Std.I64
  devnet_enabled : Bool

/-- [shillbot_core::CoreTaskState]
    Source: 'crates/shillbot-core/src/lib.rs', lines 196:0-217:1
    Visibility: public -/
structure CoreTaskState where
  status : TaskStatusCore
  platform : Std.U8
  escrow_lamports : Std.U64
  composite_score : Std.U64
  payment_amount : Std.U64
  fee_amount : Std.U64
  deadline : Std.I64
  submit_margin : Std.I64
  claim_buffer : Std.I64
  created_at : Std.I64
  submitted_at : Std.I64
  verified_at : Std.I64
  challenge_deadline : Std.I64
  attestation_delay_override : Std.U32
  challenge_window_override : Std.U32
  verification_timeout_override : Std.U32
  requires_approval : Std.U8
  verification_kind : Std.U8
  payout_route_kind : Std.U8
  has_payout_override : Bool

/-- [shillbot_core::CoreAgentState]
    Source: 'crates/shillbot-core/src/lib.rs', lines 221:0-229:1
    Visibility: public -/
structure CoreAgentState where
  claimed_count : Std.U8
  total_completed : Std.U64
  total_earned : Std.U64
  total_score_sum : Std.U64
  total_tasks_claimed : Std.U64
  total_challenges_lost : Std.U64
  last_strike_at : Std.I64

/-- [shillbot_core::CoreChallengeState]
    Source: 'crates/shillbot-core/src/lib.rs', lines 233:0-239:1
    Visibility: public -/
structure CoreChallengeState where
  bond_lamports : Std.U64
  is_client_challenge : Bool
  created_at : Std.I64
  resolved : Bool
  challenger_won : Bool

/-- [shillbot_core::CoreSessionState]
    Source: 'crates/shillbot-core/src/lib.rs', lines 243:0-246:1
    Visibility: public -/
structure CoreSessionState where
  allowed_instructions : Std.U8
  expires_at : Std.I64

/-- [shillbot_core::CoreClientRateState]
    Source: 'crates/shillbot-core/src/lib.rs', lines 250:0-255:1
    Visibility: public -/
structure CoreClientRateState where
  is_initialized : Bool
  window_start_ts : Std.I64
  tasks_in_window : Std.U32
  total_tasks_created : Std.U64

/-- [shillbot_core::PayoutSplit]
    Source: 'crates/shillbot-core/src/lib.rs', lines 260:0-264:1
    Visibility: public -/
structure PayoutSplit where
  payment_amount : Std.U64
  fee_amount : Std.U64
  client_refund : Std.U64

/-- [shillbot_core::BondSlashSplit]
    Source: 'crates/shillbot-core/src/lib.rs', lines 269:0-272:1
    Visibility: public -/
structure BondSlashSplit where
  agent_share : Std.U64
  treasury_share : Std.U64

/-- [shillbot_core::CreateTaskPlan]
    Source: 'crates/shillbot-core/src/lib.rs', lines 276:0-280:1
    Visibility: public -/
structure CreateTaskPlan where
  task : CoreTaskState
  client_rate : CoreClientRateState
  escrow_inflow : Std.U64

/-- [shillbot_core::ClaimPlan]
    Source: 'crates/shillbot-core/src/lib.rs', lines 284:0-288:1
    Visibility: public -/
structure ClaimPlan where
  next_task : CoreTaskState
  next_agent : CoreAgentState
  bundle_mode : ClaimBundleMode

/-- [shillbot_core::SubmitPlan]
    Source: 'crates/shillbot-core/src/lib.rs', lines 292:0-295:1
    Visibility: public -/
structure SubmitPlan where
  next_task : CoreTaskState
  next_agent : CoreAgentState

/-- [shillbot_core::VerifyPlan]
    Source: 'crates/shillbot-core/src/lib.rs', lines 299:0-305:1
    Visibility: public -/
structure VerifyPlan where
  reopened : Bool
  payment_amount : Std.U64
  fee_amount : Std.U64
  client_refund : Std.U64
  next_task : CoreTaskState

/-- [shillbot_core::AtomicM2VerifyPlan]
    Source: 'crates/shillbot-core/src/lib.rs', lines 309:0-315:1
    Visibility: public -/
structure AtomicM2VerifyPlan where
  payment_amount : Std.U64
  fee_amount : Std.U64
  client_refund : Std.U64
  next_task : CoreTaskState
  next_agent : CoreAgentState

/-- [shillbot_core::FinalizePlan]
    Source: 'crates/shillbot-core/src/lib.rs', lines 320:0-327:1
    Visibility: public -/
structure FinalizePlan where
  next_task : CoreTaskState
  to_agent : Std.U64
  to_treasury : Std.U64
  to_client : Std.U64
  escrow_released : Std.U64
  should_update_agent_stats : Bool

/-- [shillbot_core::ChallengePlan]
    Source: 'crates/shillbot-core/src/lib.rs', lines 331:0-335:1
    Visibility: public -/
structure ChallengePlan where
  next_task : CoreTaskState
  challenge : CoreChallengeState
  bond_inflow : Std.U64

/-- [shillbot_core::ResolveChallengePlan]
    Source: 'crates/shillbot-core/src/lib.rs', lines 341:0-355:1
    Visibility: public -/
structure ResolveChallengePlan where
  next_task : CoreTaskState
  next_challenge : CoreChallengeState
  escrow_to_agent : Std.U64
  escrow_to_treasury : Std.U64
  escrow_to_client : Std.U64
  escrow_released : Std.U64
  bond_to_agent : Std.U64
  bond_to_treasury : Std.U64
  bond_to_challenger : Std.U64
  bond_released : Std.U64
  bond_slashed : Std.U64
  should_update_agent_stats : Bool
  should_bump_challenges_lost : Bool

/-- [shillbot_core::ExpirePlan]
    Source: 'crates/shillbot-core/src/lib.rs', lines 359:0-363:1
    Visibility: public -/
structure ExpirePlan where
  next_task : CoreTaskState
  escrow_to_client : Std.U64
  decrement_agent_claimed_count : Bool

/-- [shillbot_core::EmergencyReturnPlan]
    Source: 'crates/shillbot-core/src/lib.rs', lines 367:0-371:1
    Visibility: public -/
structure EmergencyReturnPlan where
  next_task : CoreTaskState
  lamports_to_client : Std.U64
  decrement_agent_claimed_count : Bool

/-- [shillbot_core::mul_div_u64]:
    Source: 'crates/shillbot-core/src/lib.rs', lines 376:0-386:1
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

/-- [shillbot_core::platform_bit_mask]:
    Source: 'crates/shillbot-core/src/lib.rs', lines 389:0-405:1
    Visibility: public -/
def platform_bit_mask (platform : Std.U8) : Result (Option Std.U16) := do
  match platform with
  | 0#uscalar => ok (some 1#u16)
  | 1#uscalar => ok (some 2#u16)
  | 2#uscalar => ok (some 4#u16)
  | 3#uscalar => ok (some 8#u16)
  | 4#uscalar => ok (some 16#u16)
  | 5#uscalar => ok (some 32#u16)
  | 6#uscalar => ok (some 64#u16)
  | 7#uscalar => ok (some 128#u16)
  | 8#uscalar => ok (some 256#u16)
  | 9#uscalar => ok (some 512#u16)
  | 10#uscalar => ok (some 1024#u16)
  | 11#uscalar => ok (some 2048#u16)
  | _ => ok none

/-- [shillbot_core::effective_i64_override]:
    Source: 'crates/shillbot-core/src/lib.rs', lines 407:0-413:1 -/
def effective_i64_override
  (override_val : Std.U32) (default_val : Std.I64) : Result Std.I64 := do
  if override_val > 0#u32
  then ok (UScalar.hcast .I64 override_val)
  else ok default_val

/-- [shillbot_core::min_attestation_delay_for_platform]:
    Source: 'crates/shillbot-core/src/lib.rs', lines 415:0-421:1 -/
def min_attestation_delay_for_platform
  (platform : Std.U8) : Result Std.U32 := do
  if platform = PLATFORM_ONCHAIN_ACTION
  then ok MIN_ONCHAIN_ACTION_ATTESTATION_DELAY_SECONDS
  else ok MIN_STANDARD_ATTESTATION_DELAY_SECONDS

/-- [shillbot_core::min_challenge_window_for_platform]:
    Source: 'crates/shillbot-core/src/lib.rs', lines 423:0-429:1 -/
def min_challenge_window_for_platform
  (platform : Std.U8) : Result Std.U32 := do
  if platform = PLATFORM_ONCHAIN_ACTION
  then ok MIN_ONCHAIN_ACTION_CHALLENGE_WINDOW_SECONDS
  else ok MIN_STANDARD_CHALLENGE_WINDOW_SECONDS

/-- [shillbot_core::max_deadline_horizon_for_platform]:
    Source: 'crates/shillbot-core/src/lib.rs', lines 431:0-437:1 -/
def max_deadline_horizon_for_platform
  (platform : Std.U8) : Result Std.I64 := do
  if platform = PLATFORM_ONCHAIN_ACTION
  then ok MAX_ONCHAIN_ACTION_DEADLINE_HORIZON_SECONDS
  else ok MAX_TASK_DEADLINE_HORIZON_SECONDS

/-- [shillbot_core::check_optional_override_bounds]:
    Source: 'crates/shillbot-core/src/lib.rs', lines 439:0-447:1 -/
def check_optional_override_bounds
  (val : Std.U32) (min_val : Std.U32) (max_val : Std.U32) :
  Result (core.result.Result Unit CoreError)
  := do
  if val = 0#u32
  then ok (core.result.Result.Ok ())
  else
    if val < min_val
    then ok (core.result.Result.Err CoreError.TimingOverrideOutOfBounds)
    else
      if val > max_val
      then ok (core.result.Result.Err CoreError.TimingOverrideOutOfBounds)
      else ok (core.result.Result.Ok ())

/-- [shillbot_core::check_session_permission]:
    Source: 'crates/shillbot-core/src/lib.rs', lines 449:0-461:1 -/
def check_session_permission
  (session : CoreSessionState) (required_bit : Std.U8) (now : Std.I64) :
  Result (core.result.Result Unit CoreError)
  := do
  let i ← lift (session.allowed_instructions &&& required_bit)
  if i = 0#u8
  then ok (core.result.Result.Err CoreError.InvalidSessionDelegate)
  else
    if session.expires_at > 0#i64
    then
      if now >= session.expires_at
      then ok (core.result.Result.Err CoreError.SessionExpired)
      else ok (core.result.Result.Ok ())
    else ok (core.result.Result.Ok ())

/-- [shillbot_core::check_bundle_requirement]:
    Source: 'crates/shillbot-core/src/lib.rs', lines 463:0-477:1 -/
def check_bundle_requirement
  (mode : ClaimBundleMode) (bundle_satisfied : Bool) :
  Result (core.result.Result Unit CoreError)
  := do
  match mode with
  | ClaimBundleMode.Standalone => ok (core.result.Result.Ok ())
  | ClaimBundleMode.AtomicSubmitM1 =>
    if bundle_satisfied
    then ok (core.result.Result.Ok ())
    else ok (core.result.Result.Err CoreError.InvalidInstructionBundle)
  | ClaimBundleMode.AtomicVerifiedM2 =>
    if bundle_satisfied
    then ok (core.result.Result.Ok ())
    else ok (core.result.Result.Err CoreError.InvalidInstructionBundle)

/-- [shillbot_core::compute_payout]:
    Source: 'crates/shillbot-core/src/lib.rs', lines 482:0-538:1
    Visibility: public -/
def compute_payout
  (escrow_lamports : Std.U64) (score : Std.U64) (threshold : Std.U64)
  (fee_bps : Std.U16) :
  Result (core.result.Result PayoutSplit CoreError)
  := do
  if score > MAX_SCORE
  then ok (core.result.Result.Err CoreError.ScoreOutOfBounds)
  else
    if threshold > MAX_SCORE
    then ok (core.result.Result.Err CoreError.ScoreOutOfBounds)
    else
      if fee_bps > MAX_PROTOCOL_FEE_BPS
      then ok (core.result.Result.Err CoreError.ArithmeticOverflow)
      else
        if score < threshold
        then
          ok (core.result.Result.Ok
            {
              payment_amount := 0#u64,
              fee_amount := 0#u64,
              client_refund := escrow_lamports
            })
        else
          let o ← lift (U64.checked_sub MAX_SCORE threshold)
          let r ← core.option.Option.ok_or o CoreError.ArithmeticOverflow
          let cf ← core.result.Result.Insts.CoreOpsTry.branch r
          match cf with
          | core.ops.control_flow.ControlFlow.Continue val =>
            if val = 0#u64
            then
              ok (core.result.Result.Ok
                {
                  payment_amount := 0#u64,
                  fee_amount := 0#u64,
                  client_refund := escrow_lamports
                })
            else
              let o1 ← lift (U64.checked_sub score threshold)
              let r1 ←
                core.option.Option.ok_or o1 CoreError.ArithmeticOverflow
              let cf1 ← core.result.Result.Insts.CoreOpsTry.branch r1
              match cf1 with
              | core.ops.control_flow.ControlFlow.Continue val1 =>
                let o2 ← mul_div_u64 escrow_lamports val1 val
                let r2 ←
                  core.option.Option.ok_or o2 CoreError.ArithmeticOverflow
                let cf2 ← core.result.Result.Insts.CoreOpsTry.branch r2
                match cf2 with
                | core.ops.control_flow.ControlFlow.Continue val2 =>
                  let i ← lift (UScalar.cast .U64 fee_bps)
                  let o3 ← mul_div_u64 val2 i BPS_DENOMINATOR
                  let r3 ←
                    core.option.Option.ok_or o3 CoreError.ArithmeticOverflow
                  let cf3 ← core.result.Result.Insts.CoreOpsTry.branch r3
                  match cf3 with
                  | core.ops.control_flow.ControlFlow.Continue val3 =>
                    let o4 ← lift (U64.checked_sub val2 val3)
                    let r4 ←
                      core.option.Option.ok_or o4 CoreError.ArithmeticOverflow
                    let cf4 ← core.result.Result.Insts.CoreOpsTry.branch r4
                    match cf4 with
                    | core.ops.control_flow.ControlFlow.Continue val4 =>
                      let o5 ← lift (U64.checked_add val4 val3)
                      let r5 ←
                        core.option.Option.ok_or o5
                          CoreError.ArithmeticOverflow
                      let cf5 ← core.result.Result.Insts.CoreOpsTry.branch r5
                      match cf5 with
                      | core.ops.control_flow.ControlFlow.Continue val5 =>
                        if val5 > escrow_lamports
                        then
                          ok (core.result.Result.Err
                            CoreError.PaymentExceedsEscrow)
                        else
                          let o6 ←
                            lift (U64.checked_sub escrow_lamports val5)
                          let r6 ←
                            core.option.Option.ok_or o6
                              CoreError.ArithmeticOverflow
                          let cf6 ←
                            core.result.Result.Insts.CoreOpsTry.branch r6
                          match cf6 with
                          | core.ops.control_flow.ControlFlow.Continue val6 =>
                            ok (core.result.Result.Ok
                              {
                                payment_amount := val4,
                                fee_amount := val3,
                                client_refund := val6
                              })
                          | core.ops.control_flow.ControlFlow.Break residual =>
                            core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                              PayoutSplit (core.convert.FromSame CoreError)
                              residual
                      | core.ops.control_flow.ControlFlow.Break residual =>
                        core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                          PayoutSplit (core.convert.FromSame CoreError)
                          residual
                    | core.ops.control_flow.ControlFlow.Break residual =>
                      core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                        PayoutSplit (core.convert.FromSame CoreError) residual
                  | core.ops.control_flow.ControlFlow.Break residual =>
                    core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                      PayoutSplit (core.convert.FromSame CoreError) residual
                | core.ops.control_flow.ControlFlow.Break residual =>
                  core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                    PayoutSplit (core.convert.FromSame CoreError) residual
              | core.ops.control_flow.ControlFlow.Break residual =>
                core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                  PayoutSplit (core.convert.FromSame CoreError) residual
          | core.ops.control_flow.ControlFlow.Break residual =>
            core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
              PayoutSplit (core.convert.FromSame CoreError) residual

/-- [shillbot_core::compute_challenge_bond]:
    Source: 'crates/shillbot-core/src/lib.rs', lines 542:0-549:1
    Visibility: public -/
def compute_challenge_bond
  (escrow_lamports : Std.U64) (multiplier : Std.U8) :
  Result (core.result.Result Std.U64 CoreError)
  := do
  if multiplier < MIN_CHALLENGE_BOND_MULTIPLIER
  then ok (core.result.Result.Err CoreError.InsufficientBond)
  else
    if multiplier > MAX_CHALLENGE_BOND_MULTIPLIER
    then ok (core.result.Result.Err CoreError.InsufficientBond)
    else
      let i ← lift (UScalar.cast .U64 multiplier)
      let o ← lift (U64.checked_mul escrow_lamports i)
      core.option.Option.ok_or o CoreError.ArithmeticOverflow

/-- [shillbot_core::compute_bond_slash]:
    Source: 'crates/shillbot-core/src/lib.rs', lines 553:0-575:1
    Visibility: public -/
def compute_bond_slash
  (bond_lamports : Std.U64) (treasury_bps : Std.U16) :
  Result (core.result.Result BondSlashSplit CoreError)
  := do
  if bond_lamports = 0#u64
  then ok (core.result.Result.Err CoreError.InsufficientBond)
  else
    let i ← lift (UScalar.cast .U64 treasury_bps)
    let o ← mul_div_u64 bond_lamports i BPS_DENOMINATOR
    let r ← core.option.Option.ok_or o CoreError.ArithmeticOverflow
    let cf ← core.result.Result.Insts.CoreOpsTry.branch r
    match cf with
    | core.ops.control_flow.ControlFlow.Continue val =>
      let o1 ← lift (U64.checked_sub bond_lamports val)
      let r1 ← core.option.Option.ok_or o1 CoreError.ArithmeticOverflow
      let cf1 ← core.result.Result.Insts.CoreOpsTry.branch r1
      match cf1 with
      | core.ops.control_flow.ControlFlow.Continue val1 =>
        let o2 ← lift (U64.checked_add val1 val)
        let r2 ← core.option.Option.ok_or o2 CoreError.ArithmeticOverflow
        let cf2 ← core.result.Result.Insts.CoreOpsTry.branch r2
        match cf2 with
        | core.ops.control_flow.ControlFlow.Continue val2 =>
          if val2 != bond_lamports
          then ok (core.result.Result.Err CoreError.PaymentExceedsEscrow)
          else
            ok (core.result.Result.Ok
              { agent_share := val1, treasury_share := val })
        | core.ops.control_flow.ControlFlow.Break residual =>
          core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
            BondSlashSplit (core.convert.FromSame CoreError) residual
      | core.ops.control_flow.ControlFlow.Break residual =>
        core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
          BondSlashSplit (core.convert.FromSame CoreError) residual
    | core.ops.control_flow.ControlFlow.Break residual =>
      core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
        BondSlashSplit (core.convert.FromSame CoreError) residual

/-- [shillbot_core::required_claim_bundle_mode]:
    Source: 'crates/shillbot-core/src/lib.rs', lines 578:0-590:1
    Visibility: public -/
def required_claim_bundle_mode
  (platform : Std.U8) (verification_kind : Std.U8) (requires_approval : Std.U8)
  :
  Result ClaimBundleMode
  := do
  if verification_kind = VERIFICATION_KIND_DETERMINISTIC_ATTESTED
  then
    if requires_approval = 0#u8
    then ok ClaimBundleMode.AtomicVerifiedM2
    else
      if platform = PLATFORM_ONCHAIN_ACTION
      then ok ClaimBundleMode.AtomicSubmitM1
      else
        if platform = PLATFORM_LEAN_PROOF
        then ok ClaimBundleMode.AtomicSubmitM1
        else ok ClaimBundleMode.Standalone
  else
    if platform = PLATFORM_ONCHAIN_ACTION
    then ok ClaimBundleMode.AtomicSubmitM1
    else
      if platform = PLATFORM_LEAN_PROOF
      then ok ClaimBundleMode.AtomicSubmitM1
      else ok ClaimBundleMode.Standalone

/-- [shillbot_core::validate_strike_cooldown]:
    Source: 'crates/shillbot-core/src/lib.rs', lines 593:0-601:1
    Visibility: public -/
def validate_strike_cooldown
  (last_strike_at : Std.I64) (now : Std.I64) :
  Result (core.result.Result Unit CoreError)
  := do
  if last_strike_at > 0#i64
  then
    let cooldown_until ←
      lift (core.num.I64.saturating_add last_strike_at
        SCORE_ZERO_COOLDOWN_SECONDS)
    if now < cooldown_until
    then ok (core.result.Result.Err CoreError.StrikeCooldownActive)
    else ok (core.result.Result.Ok ())
  else ok (core.result.Result.Ok ())

/-- [shillbot_core::validate_update_params]:
    Source: 'crates/shillbot-core/src/lib.rs', lines 604:0-669:1
    Visibility: public -/
def validate_update_params
  (protocol_fee_bps : Std.U16) (quality_threshold : Std.U64)
  (challenge_window_seconds : Std.I64) (verification_timeout_seconds : Std.I64)
  (attestation_delay_seconds : Std.I64) (staleness_window_seconds : Std.I64)
  (max_concurrent_claims : Std.U8) (challenge_bond_multiplier : Std.U8)
  (bond_slash_treasury_bps : Std.U16) (rate_limit_window_seconds : Std.I64)
  (max_tasks_per_rate_window : Std.U32)
  (dispute_resolution_window_seconds : Std.I64) :
  Result (core.result.Result Unit CoreError)
  := do
  if protocol_fee_bps < MIN_PROTOCOL_FEE_BPS
  then ok (core.result.Result.Err CoreError.ProtocolFeeBoundsExceeded)
  else
    if protocol_fee_bps > MAX_PROTOCOL_FEE_BPS
    then ok (core.result.Result.Err CoreError.ProtocolFeeBoundsExceeded)
    else
      if quality_threshold >= MAX_SCORE
      then ok (core.result.Result.Err CoreError.QualityThresholdBoundsExceeded)
      else
        if challenge_window_seconds <= 0#i64
        then ok (core.result.Result.Err CoreError.InvalidParameter)
        else
          if verification_timeout_seconds <= 0#i64
          then ok (core.result.Result.Err CoreError.InvalidParameter)
          else
            if attestation_delay_seconds <= 0#i64
            then ok (core.result.Result.Err CoreError.InvalidParameter)
            else
              if staleness_window_seconds <= 0#i64
              then ok (core.result.Result.Err CoreError.InvalidParameter)
              else
                let i ←
                  lift (core.num.I64.saturating_add attestation_delay_seconds
                    staleness_window_seconds)
                if verification_timeout_seconds <= i
                then
                  ok (core.result.Result.Err CoreError.InvalidTimeoutOrdering)
                else
                  if max_concurrent_claims = 0#u8
                  then ok (core.result.Result.Err CoreError.InvalidParameter)
                  else
                    if challenge_bond_multiplier <
                      MIN_CHALLENGE_BOND_MULTIPLIER
                    then ok (core.result.Result.Err CoreError.InsufficientBond)
                    else
                      if challenge_bond_multiplier >
                        MAX_CHALLENGE_BOND_MULTIPLIER
                      then
                        ok (core.result.Result.Err CoreError.InsufficientBond)
                      else
                        let i1 ←
                          lift (UScalar.cast .U64 bond_slash_treasury_bps)
                        if i1 > BPS_DENOMINATOR
                        then
                          ok (core.result.Result.Err
                            CoreError.ProtocolFeeBoundsExceeded)
                        else
                          if rate_limit_window_seconds <
                            MIN_RATE_LIMIT_WINDOW_SECONDS
                          then
                            ok (core.result.Result.Err
                              CoreError.RateLimitExceeded)
                          else
                            if rate_limit_window_seconds >
                              MAX_RATE_LIMIT_WINDOW_SECONDS
                            then
                              ok (core.result.Result.Err
                                CoreError.RateLimitExceeded)
                            else
                              if max_tasks_per_rate_window <
                                MIN_TASKS_PER_RATE_WINDOW
                              then
                                ok (core.result.Result.Err
                                  CoreError.RateLimitExceeded)
                              else
                                if max_tasks_per_rate_window >
                                  MAX_TASKS_PER_RATE_WINDOW_CEILING
                                then
                                  ok (core.result.Result.Err
                                    CoreError.RateLimitExceeded)
                                else
                                  if dispute_resolution_window_seconds != 0#i64
                                  then
                                    if dispute_resolution_window_seconds <
                                      MIN_DISPUTE_RESOLUTION_WINDOW_SECONDS
                                    then
                                      ok (core.result.Result.Err
                                        CoreError.InvalidParameter)
                                    else
                                      if dispute_resolution_window_seconds >
                                        MAX_DISPUTE_RESOLUTION_WINDOW_SECONDS
                                      then
                                        ok (core.result.Result.Err
                                          CoreError.InvalidParameter)
                                      else ok (core.result.Result.Ok ())
                                  else ok (core.result.Result.Ok ())

/-- [shillbot_core::validate_platform_and_kind]:
    Source: 'crates/shillbot-core/src/lib.rs', lines 672:0-708:1
    Visibility: public -/
def validate_platform_and_kind
  (platform : Std.U8) (content_hash_is_nonzero : Bool)
  (requires_approval : Bool) (verification_kind : Std.U8)
  (devnet_enabled : Bool) (escrow_lamports : Std.U64) :
  Result (core.result.Result Unit CoreError)
  := do
  if verification_kind > VERIFICATION_KIND_DETERMINISTIC_ATTESTED
  then ok (core.result.Result.Err CoreError.InvalidVerificationKind)
  else
    if platform = PLATFORM_LEAN_PROOF
    then
      if verification_kind != VERIFICATION_KIND_DETERMINISTIC_ATTESTED
      then ok (core.result.Result.Err CoreError.VerificationKindMismatch)
      else ok (core.result.Result.Ok ())
    else
      if platform = PLATFORM_ONCHAIN_ACTION
      then
        if content_hash_is_nonzero
        then
          if requires_approval
          then ok (core.result.Result.Err CoreError.InvalidParameter)
          else
            if verification_kind = VERIFICATION_KIND_ORACLE_METRICS
            then
              if devnet_enabled
              then
                if escrow_lamports < MIN_CAMPAIGN_ESCROW_LAMPORTS
                then ok (core.result.Result.Err CoreError.BelowMinimumEscrow)
                else ok (core.result.Result.Ok ())
              else ok (core.result.Result.Err CoreError.DevnetOnly)
            else
              if escrow_lamports < MIN_CAMPAIGN_ESCROW_LAMPORTS
              then ok (core.result.Result.Err CoreError.BelowMinimumEscrow)
              else ok (core.result.Result.Ok ())
        else ok (core.result.Result.Err CoreError.InvalidParameter)
      else
        if verification_kind != VERIFICATION_KIND_ORACLE_METRICS
        then ok (core.result.Result.Err CoreError.VerificationKindMismatch)
        else ok (core.result.Result.Ok ())

/-- [shillbot_core::validate_timing_overrides]:
    Source: 'crates/shillbot-core/src/lib.rs', lines 711:0-754:1
    Visibility: public -/
def validate_timing_overrides
  (global : CoreGlobalParams) (platform : Std.U8)
  (attestation_delay_override : Std.U32) (challenge_window_override : Std.U32)
  (verification_timeout_override : Std.U32) :
  Result (core.result.Result Unit CoreError)
  := do
  let min_attestation_delay ← min_attestation_delay_for_platform platform
  let min_challenge_window ← min_challenge_window_for_platform platform
  let r ←
    check_optional_override_bounds attestation_delay_override
      min_attestation_delay MAX_ATTESTATION_DELAY_OVERRIDE_SECONDS
  let cf ← core.result.Result.Insts.CoreOpsTry.branch r
  match cf with
  | core.ops.control_flow.ControlFlow.Continue _ =>
    let r1 ←
      check_optional_override_bounds challenge_window_override
        min_challenge_window MAX_CHALLENGE_WINDOW_OVERRIDE_SECONDS
    let cf1 ← core.result.Result.Insts.CoreOpsTry.branch r1
    match cf1 with
    | core.ops.control_flow.ControlFlow.Continue _ =>
      let r2 ←
        check_optional_override_bounds verification_timeout_override
          MIN_VERIFICATION_TIMEOUT_OVERRIDE_SECONDS
          MAX_VERIFICATION_TIMEOUT_OVERRIDE_SECONDS
      let cf2 ← core.result.Result.Insts.CoreOpsTry.branch r2
      match cf2 with
      | core.ops.control_flow.ControlFlow.Continue _ =>
        let effective_attestation_delay ←
          effective_i64_override attestation_delay_override
            global.attestation_delay_seconds
        if platform = PLATFORM_ONCHAIN_ACTION
        then
          let i ←
            lift (UScalar.hcast .I64
              MIN_ONCHAIN_ACTION_ATTESTATION_DELAY_SECONDS)
          if effective_attestation_delay < i
          then ok (core.result.Result.Err CoreError.TimingOverrideOutOfBounds)
          else
            let effective_verification_timeout ←
              effective_i64_override verification_timeout_override
                global.verification_timeout_seconds
            let i1 ←
              lift (core.num.I64.saturating_add effective_attestation_delay
                global.staleness_window_seconds)
            if effective_verification_timeout <= i1
            then ok (core.result.Result.Err CoreError.InvalidTimeoutOrdering)
            else ok (core.result.Result.Ok ())
        else
          let effective_verification_timeout ←
            effective_i64_override verification_timeout_override
              global.verification_timeout_seconds
          let i ←
            lift (core.num.I64.saturating_add effective_attestation_delay
              global.staleness_window_seconds)
          if effective_verification_timeout <= i
          then ok (core.result.Result.Err CoreError.InvalidTimeoutOrdering)
          else ok (core.result.Result.Ok ())
      | core.ops.control_flow.ControlFlow.Break residual =>
        core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
          Unit (core.convert.FromSame CoreError) residual
    | core.ops.control_flow.ControlFlow.Break residual =>
      core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
        Unit (core.convert.FromSame CoreError) residual
  | core.ops.control_flow.ControlFlow.Break residual =>
    core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
      Unit (core.convert.FromSame CoreError) residual

/-- [shillbot_core::rate_limit_window_expired]:
    Source: 'crates/shillbot-core/src/lib.rs', lines 756:0-768:1 -/
def rate_limit_window_expired
  (client_rate : CoreClientRateState) (rate_limit_window_seconds : Std.I64)
  (now : Std.I64) :
  Result (core.result.Result Bool CoreError)
  := do
  if client_rate.is_initialized
  then
    let o ← lift (I64.checked_sub now client_rate.window_start_ts)
    let r ← core.option.Option.ok_or o CoreError.ArithmeticOverflow
    let cf ← core.result.Result.Insts.CoreOpsTry.branch r
    match cf with
    | core.ops.control_flow.ControlFlow.Continue val =>
      ok (core.result.Result.Ok (val >= rate_limit_window_seconds))
    | core.ops.control_flow.ControlFlow.Break residual =>
      core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
        Bool (core.convert.FromSame CoreError) residual
  else ok (core.result.Result.Ok true)

/-- [shillbot_core::plan_rate_limit]:
    Source: 'crates/shillbot-core/src/lib.rs', lines 771:0-804:1
    Visibility: public -/
def plan_rate_limit
  (client_rate : CoreClientRateState) (rate_limit_window_seconds : Std.I64)
  (max_tasks_per_rate_window : Std.U32) (now : Std.I64) :
  Result (core.result.Result CoreClientRateState CoreError)
  := do
  let r ← rate_limit_window_expired client_rate rate_limit_window_seconds now
  let cf ← core.result.Result.Insts.CoreOpsTry.branch r
  match cf with
  | core.ops.control_flow.ControlFlow.Continue val =>
    if val
    then
      if 1#u32 > max_tasks_per_rate_window
      then ok (core.result.Result.Err CoreError.RateLimitExceeded)
      else
        let (client_rate1, new_window_start) ←
          if val
          then ok (client_rate, now)
          else ok (client_rate, client_rate.window_start_ts)
        let o ← lift (U64.checked_add client_rate1.total_tasks_created 1#u64)
        let r1 ← core.option.Option.ok_or o CoreError.ArithmeticOverflow
        let cf1 ← core.result.Result.Insts.CoreOpsTry.branch r1
        match cf1 with
        | core.ops.control_flow.ControlFlow.Continue val1 =>
          ok (core.result.Result.Ok
            {
              is_initialized := true,
              window_start_ts := new_window_start,
              tasks_in_window := 1#u32,
              total_tasks_created := val1
            })
        | core.ops.control_flow.ControlFlow.Break residual =>
          core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
            CoreClientRateState (core.convert.FromSame CoreError) residual
    else
      let o ← lift (U32.checked_add client_rate.tasks_in_window 1#u32)
      let r1 ← core.option.Option.ok_or o CoreError.ArithmeticOverflow
      let cf1 ← core.result.Result.Insts.CoreOpsTry.branch r1
      match cf1 with
      | core.ops.control_flow.ControlFlow.Continue val1 =>
        if val1 > max_tasks_per_rate_window
        then ok (core.result.Result.Err CoreError.RateLimitExceeded)
        else
          let new_window_start ←
            if val
            then ok now
            else ok client_rate.window_start_ts
          let o1 ←
            lift (U64.checked_add client_rate.total_tasks_created 1#u64)
          let r2 ← core.option.Option.ok_or o1 CoreError.ArithmeticOverflow
          let cf2 ← core.result.Result.Insts.CoreOpsTry.branch r2
          match cf2 with
          | core.ops.control_flow.ControlFlow.Continue val2 =>
            ok (core.result.Result.Ok
              {
                is_initialized := true,
                window_start_ts := new_window_start,
                tasks_in_window := val1,
                total_tasks_created := val2
              })
          | core.ops.control_flow.ControlFlow.Break residual =>
            core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
              CoreClientRateState (core.convert.FromSame CoreError) residual
      | core.ops.control_flow.ControlFlow.Break residual =>
        core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
          CoreClientRateState (core.convert.FromSame CoreError) residual
  | core.ops.control_flow.ControlFlow.Break residual =>
    core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
      CoreClientRateState (core.convert.FromSame CoreError) residual

/-- [shillbot_core::validate_create_task_inputs]:
    Source: 'crates/shillbot-core/src/lib.rs', lines 807:0-863:1
    Visibility: public -/
def validate_create_task_inputs
  (global : CoreGlobalParams) (platform : Std.U8)
  (content_hash_is_nonzero : Bool) (deadline : Std.I64)
  (submit_margin : Std.I64) (claim_buffer : Std.I64)
  (escrow_lamports : Std.U64) (attestation_delay_override : Std.U32)
  (challenge_window_override : Std.U32)
  (verification_timeout_override : Std.U32) (requires_approval : Bool)
  (verification_kind : Std.U8) (now : Std.I64) :
  Result (core.result.Result Unit CoreError)
  := do
  if global.paused
  then ok (core.result.Result.Err CoreError.ProtocolPaused)
  else
    let o ← platform_bit_mask platform
    let r ← core.option.Option.ok_or o CoreError.InvalidPlatform
    let cf ← core.result.Result.Insts.CoreOpsTry.branch r
    match cf with
    | core.ops.control_flow.ControlFlow.Continue val =>
      let r1 ←
        validate_platform_and_kind platform content_hash_is_nonzero
          requires_approval verification_kind global.devnet_enabled
          escrow_lamports
      let cf1 ← core.result.Result.Insts.CoreOpsTry.branch r1
      match cf1 with
      | core.ops.control_flow.ControlFlow.Continue _ =>
        let i ← lift (global.paused_platforms &&& val)
        if i != 0#u16
        then ok (core.result.Result.Err CoreError.PlatformPaused)
        else
          if deadline <= now
          then ok (core.result.Result.Err CoreError.DeadlineExpired)
          else
            let max_horizon ← max_deadline_horizon_for_platform platform
            let o1 ← lift (I64.checked_add now max_horizon)
            let r2 ← core.option.Option.ok_or o1 CoreError.ArithmeticOverflow
            let cf2 ← core.result.Result.Insts.CoreOpsTry.branch r2
            match cf2 with
            | core.ops.control_flow.ControlFlow.Continue val1 =>
              if deadline > val1
              then ok (core.result.Result.Err CoreError.DeadlineTooFarInFuture)
              else
                if submit_margin < 0#i64
                then ok (core.result.Result.Err CoreError.InvalidParameter)
                else
                  if claim_buffer < submit_margin
                  then ok (core.result.Result.Err CoreError.InvalidParameter)
                  else
                    if escrow_lamports = 0#u64
                    then ok (core.result.Result.Err CoreError.InvalidParameter)
                    else
                      validate_timing_overrides global platform
                        attestation_delay_override challenge_window_override
                        verification_timeout_override
            | core.ops.control_flow.ControlFlow.Break residual =>
              core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                Unit (core.convert.FromSame CoreError) residual
      | core.ops.control_flow.ControlFlow.Break residual =>
        core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
          Unit (core.convert.FromSame CoreError) residual
    | core.ops.control_flow.ControlFlow.Break residual =>
      core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
        Unit (core.convert.FromSame CoreError) residual

/-- [shillbot_core::plan_create_task]:
    Source: 'crates/shillbot-core/src/lib.rs', lines 866:0-931:1
    Visibility: public -/
def plan_create_task
  (global : CoreGlobalParams) (client_rate : CoreClientRateState)
  (platform : Std.U8) (content_hash_is_nonzero : Bool) (deadline : Std.I64)
  (submit_margin : Std.I64) (claim_buffer : Std.I64)
  (escrow_lamports : Std.U64) (attestation_delay_override : Std.U32)
  (challenge_window_override : Std.U32)
  (verification_timeout_override : Std.U32) (requires_approval : Bool)
  (verification_kind : Std.U8) (now : Std.I64) :
  Result (core.result.Result CreateTaskPlan CoreError)
  := do
  let r ←
    validate_create_task_inputs global platform content_hash_is_nonzero
      deadline submit_margin claim_buffer escrow_lamports
      attestation_delay_override challenge_window_override
      verification_timeout_override requires_approval verification_kind now
  let cf ← core.result.Result.Insts.CoreOpsTry.branch r
  match cf with
  | core.ops.control_flow.ControlFlow.Continue _ =>
    let r1 ←
      plan_rate_limit client_rate global.rate_limit_window_seconds
        global.max_tasks_per_rate_window now
    let cf1 ← core.result.Result.Insts.CoreOpsTry.branch r1
    match cf1 with
    | core.ops.control_flow.ControlFlow.Continue val =>
      if requires_approval
      then
        ok (core.result.Result.Ok
          {
            task :=
              {
                status := TaskStatusCore.Open,
                platform,
                escrow_lamports,
                composite_score := 0#u64,
                payment_amount := 0#u64,
                fee_amount := 0#u64,
                deadline,
                submit_margin,
                claim_buffer,
                created_at := now,
                submitted_at := 0#i64,
                verified_at := 0#i64,
                challenge_deadline := 0#i64,
                attestation_delay_override,
                challenge_window_override,
                verification_timeout_override,
                requires_approval := 1#u8,
                verification_kind,
                payout_route_kind := PAYOUT_ROUTE_UNSET_OR_LEGACY,
                has_payout_override := false
              },
            client_rate := val,
            escrow_inflow := escrow_lamports
          })
      else
        ok (core.result.Result.Ok
          {
            task :=
              {
                status := TaskStatusCore.Open,
                platform,
                escrow_lamports,
                composite_score := 0#u64,
                payment_amount := 0#u64,
                fee_amount := 0#u64,
                deadline,
                submit_margin,
                claim_buffer,
                created_at := now,
                submitted_at := 0#i64,
                verified_at := 0#i64,
                challenge_deadline := 0#i64,
                attestation_delay_override,
                challenge_window_override,
                verification_timeout_override,
                requires_approval := 0#u8,
                verification_kind,
                payout_route_kind := PAYOUT_ROUTE_UNSET_OR_LEGACY,
                has_payout_override := false
              },
            client_rate := val,
            escrow_inflow := escrow_lamports
          })
    | core.ops.control_flow.ControlFlow.Break residual =>
      core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
        CreateTaskPlan (core.convert.FromSame CoreError) residual
  | core.ops.control_flow.ControlFlow.Break residual =>
    core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
      CreateTaskPlan (core.convert.FromSame CoreError) residual

/-- [shillbot_core::commit_claim_plan]:
    Source: 'crates/shillbot-core/src/lib.rs', lines 933:0-964:1 -/
def commit_claim_plan
  (task : CoreTaskState) (agent : CoreAgentState)
  (bundle_mode : ClaimBundleMode) :
  Result (core.result.Result ClaimPlan CoreError)
  := do
  let o ← lift (U8.checked_add agent.claimed_count 1#u8)
  let r ← core.option.Option.ok_or o CoreError.ArithmeticOverflow
  let cf ← core.result.Result.Insts.CoreOpsTry.branch r
  match cf with
  | core.ops.control_flow.ControlFlow.Continue val =>
    let o1 ← lift (U64.checked_add agent.total_tasks_claimed 1#u64)
    let r1 ← core.option.Option.ok_or o1 CoreError.ArithmeticOverflow
    let cf1 ← core.result.Result.Insts.CoreOpsTry.branch r1
    match cf1 with
    | core.ops.control_flow.ControlFlow.Continue val1 =>
      ok (core.result.Result.Ok
        {
          next_task := { task with status := TaskStatusCore.Claimed },
          next_agent :=
            { agent with claimed_count := val, total_tasks_claimed := val1 },
          bundle_mode
        })
    | core.ops.control_flow.ControlFlow.Break residual =>
      core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
        ClaimPlan (core.convert.FromSame CoreError) residual
  | core.ops.control_flow.ControlFlow.Break residual =>
    core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
      ClaimPlan (core.convert.FromSame CoreError) residual

/-- [shillbot_core::plan_claim]:
    Source: 'crates/shillbot-core/src/lib.rs', lines 967:0-998:1
    Visibility: public -/
def plan_claim
  (task : CoreTaskState) (agent : CoreAgentState) (global : CoreGlobalParams)
  (now : Std.I64) (bundle_satisfied : Bool) :
  Result (core.result.Result ClaimPlan CoreError)
  := do
  if global.paused
  then ok (core.result.Result.Err CoreError.ProtocolPaused)
  else
    match task.status with
    | TaskStatusCore.Open =>
      let bundle_mode ←
        required_claim_bundle_mode task.platform task.verification_kind
          task.requires_approval
      let r ← check_bundle_requirement bundle_mode bundle_satisfied
      let cf ← core.result.Result.Insts.CoreOpsTry.branch r
      match cf with
      | core.ops.control_flow.ControlFlow.Continue _ =>
        let o ← lift (I64.checked_add now task.claim_buffer)
        let r1 ← core.option.Option.ok_or o CoreError.ArithmeticOverflow
        let cf1 ← core.result.Result.Insts.CoreOpsTry.branch r1
        match cf1 with
        | core.ops.control_flow.ControlFlow.Continue val =>
          if val >= task.deadline
          then ok (core.result.Result.Err CoreError.ClaimBufferInsufficient)
          else
            if agent.claimed_count >= global.max_concurrent_claims
            then
              ok (core.result.Result.Err CoreError.MaxConcurrentClaimsExceeded)
            else
              let r2 ← validate_strike_cooldown agent.last_strike_at now
              let cf2 ← core.result.Result.Insts.CoreOpsTry.branch r2
              match cf2 with
              | core.ops.control_flow.ControlFlow.Continue _ =>
                commit_claim_plan task agent bundle_mode
              | core.ops.control_flow.ControlFlow.Break residual =>
                core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                  ClaimPlan (core.convert.FromSame CoreError) residual
        | core.ops.control_flow.ControlFlow.Break residual =>
          core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
            ClaimPlan (core.convert.FromSame CoreError) residual
      | core.ops.control_flow.ControlFlow.Break residual =>
        core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
          ClaimPlan (core.convert.FromSame CoreError) residual
    | TaskStatusCore.Claimed =>
      ok (core.result.Result.Err CoreError.InvalidTaskState)
    | TaskStatusCore.Submitted =>
      ok (core.result.Result.Err CoreError.InvalidTaskState)
    | TaskStatusCore.Verified =>
      ok (core.result.Result.Err CoreError.InvalidTaskState)
    | TaskStatusCore.Finalized =>
      ok (core.result.Result.Err CoreError.InvalidTaskState)
    | TaskStatusCore.Disputed =>
      ok (core.result.Result.Err CoreError.InvalidTaskState)
    | TaskStatusCore.Resolved =>
      ok (core.result.Result.Err CoreError.InvalidTaskState)
    | TaskStatusCore.Approved =>
      ok (core.result.Result.Err CoreError.InvalidTaskState)
    | TaskStatusCore.Expired =>
      ok (core.result.Result.Err CoreError.InvalidTaskState)
    | TaskStatusCore.EmergencyReturned =>
      ok (core.result.Result.Err CoreError.InvalidTaskState)

/-- [shillbot_core::plan_claim_session]:
    Source: 'crates/shillbot-core/src/lib.rs', lines 1001:0-1034:1
    Visibility: public -/
def plan_claim_session
  (task : CoreTaskState) (agent : CoreAgentState) (session : CoreSessionState)
  (global : CoreGlobalParams) (now : Std.I64) (bundle_satisfied : Bool) :
  Result (core.result.Result ClaimPlan CoreError)
  := do
  if global.paused
  then ok (core.result.Result.Err CoreError.ProtocolPaused)
  else
    let r ← check_session_permission session SESSION_CLAIM_TASK_BIT now
    let cf ← core.result.Result.Insts.CoreOpsTry.branch r
    match cf with
    | core.ops.control_flow.ControlFlow.Continue _ =>
      match task.status with
      | TaskStatusCore.Open =>
        let o ← lift (I64.checked_add now task.claim_buffer)
        let r1 ← core.option.Option.ok_or o CoreError.ArithmeticOverflow
        let cf1 ← core.result.Result.Insts.CoreOpsTry.branch r1
        match cf1 with
        | core.ops.control_flow.ControlFlow.Continue val =>
          if val >= task.deadline
          then ok (core.result.Result.Err CoreError.ClaimBufferInsufficient)
          else
            if agent.claimed_count >= global.max_concurrent_claims
            then
              ok (core.result.Result.Err CoreError.MaxConcurrentClaimsExceeded)
            else
              let r2 ← validate_strike_cooldown agent.last_strike_at now
              let cf2 ← core.result.Result.Insts.CoreOpsTry.branch r2
              match cf2 with
              | core.ops.control_flow.ControlFlow.Continue _ =>
                let bundle_mode ←
                  required_claim_bundle_mode task.platform
                    task.verification_kind task.requires_approval
                let r3 ←
                  check_bundle_requirement bundle_mode bundle_satisfied
                let cf3 ← core.result.Result.Insts.CoreOpsTry.branch r3
                match cf3 with
                | core.ops.control_flow.ControlFlow.Continue _ =>
                  commit_claim_plan task agent bundle_mode
                | core.ops.control_flow.ControlFlow.Break residual =>
                  core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                    ClaimPlan (core.convert.FromSame CoreError) residual
              | core.ops.control_flow.ControlFlow.Break residual =>
                core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                  ClaimPlan (core.convert.FromSame CoreError) residual
        | core.ops.control_flow.ControlFlow.Break residual =>
          core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
            ClaimPlan (core.convert.FromSame CoreError) residual
      | TaskStatusCore.Claimed =>
        ok (core.result.Result.Err CoreError.InvalidTaskState)
      | TaskStatusCore.Submitted =>
        ok (core.result.Result.Err CoreError.InvalidTaskState)
      | TaskStatusCore.Verified =>
        ok (core.result.Result.Err CoreError.InvalidTaskState)
      | TaskStatusCore.Finalized =>
        ok (core.result.Result.Err CoreError.InvalidTaskState)
      | TaskStatusCore.Disputed =>
        ok (core.result.Result.Err CoreError.InvalidTaskState)
      | TaskStatusCore.Resolved =>
        ok (core.result.Result.Err CoreError.InvalidTaskState)
      | TaskStatusCore.Approved =>
        ok (core.result.Result.Err CoreError.InvalidTaskState)
      | TaskStatusCore.Expired =>
        ok (core.result.Result.Err CoreError.InvalidTaskState)
      | TaskStatusCore.EmergencyReturned =>
        ok (core.result.Result.Err CoreError.InvalidTaskState)
    | core.ops.control_flow.ControlFlow.Break residual =>
      core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
        ClaimPlan (core.convert.FromSame CoreError) residual

/-- [shillbot_core::plan_set_payout_to]:
    Source: 'crates/shillbot-core/src/lib.rs', lines 1037:0-1061:1
    Visibility: public -/
def plan_set_payout_to
  (task : CoreTaskState) (caller_is_agent : Bool) (target_is_valid : Bool)
  (route_kind : Std.U8) :
  Result (core.result.Result CoreTaskState CoreError)
  := do
  if caller_is_agent
  then
    match task.status with
    | TaskStatusCore.Open =>
      ok (core.result.Result.Err CoreError.InvalidTaskState)
    | TaskStatusCore.Claimed =>
      if task.has_payout_override
      then ok (core.result.Result.Err CoreError.PayoutRouteLocked)
      else
        if target_is_valid
        then
          ok (core.result.Result.Ok
            {
              task
                with
                payout_route_kind := route_kind, has_payout_override := true
            })
        else ok (core.result.Result.Err CoreError.InvalidPayoutTarget)
    | TaskStatusCore.Submitted =>
      if task.has_payout_override
      then ok (core.result.Result.Err CoreError.PayoutRouteLocked)
      else
        if target_is_valid
        then
          ok (core.result.Result.Ok
            {
              task
                with
                payout_route_kind := route_kind, has_payout_override := true
            })
        else ok (core.result.Result.Err CoreError.InvalidPayoutTarget)
    | TaskStatusCore.Verified =>
      ok (core.result.Result.Err CoreError.InvalidTaskState)
    | TaskStatusCore.Finalized =>
      ok (core.result.Result.Err CoreError.InvalidTaskState)
    | TaskStatusCore.Disputed =>
      ok (core.result.Result.Err CoreError.InvalidTaskState)
    | TaskStatusCore.Resolved =>
      ok (core.result.Result.Err CoreError.InvalidTaskState)
    | TaskStatusCore.Approved =>
      if task.has_payout_override
      then ok (core.result.Result.Err CoreError.PayoutRouteLocked)
      else
        if target_is_valid
        then
          ok (core.result.Result.Ok
            {
              task
                with
                payout_route_kind := route_kind, has_payout_override := true
            })
        else ok (core.result.Result.Err CoreError.InvalidPayoutTarget)
    | TaskStatusCore.Expired =>
      ok (core.result.Result.Err CoreError.InvalidTaskState)
    | TaskStatusCore.EmergencyReturned =>
      ok (core.result.Result.Err CoreError.InvalidTaskState)
  else ok (core.result.Result.Err CoreError.NotTaskAgent)

/-- [shillbot_core::can_fallback_on_closed_payout_vault]:
    Source: 'crates/shillbot-core/src/lib.rs', lines 1066:0-1073:1
    Visibility: public -/
def can_fallback_on_closed_payout_vault
  (payout_route_kind : Std.U8) (payment_amount : Std.U64)
  (zero_byte_rent_floor : Std.U64) :
  Result Bool
  := do
  if payout_route_kind != PAYOUT_ROUTE_SYSTEM_WALLET
  then ok true
  else
    if payment_amount > 0#u64
    then ok (payment_amount < zero_byte_rent_floor)
    else ok false

/-- [shillbot_core::check_submit_content_len]:
    Source: 'crates/shillbot-core/src/lib.rs', lines 1075:0-1085:1 -/
def check_submit_content_len
  (platform : Std.U8) (content_id_len : Std.U64) :
  Result (core.result.Result Unit CoreError)
  := do
  if platform = PLATFORM_ONCHAIN_ACTION
  then
    if content_id_len = 0#u64
    then ok (core.result.Result.Err CoreError.InvalidParameter)
    else
      if content_id_len > MAX_CONTENT_ID_LENGTH
      then ok (core.result.Result.Err CoreError.ContentIdTooLong)
      else ok (core.result.Result.Ok ())
  else
    if platform = PLATFORM_LEAN_PROOF
    then
      if content_id_len = 0#u64
      then ok (core.result.Result.Err CoreError.InvalidParameter)
      else
        if content_id_len > MAX_CONTENT_ID_LENGTH
        then ok (core.result.Result.Err CoreError.ContentIdTooLong)
        else ok (core.result.Result.Ok ())
    else
      if content_id_len > MAX_CONTENT_ID_LENGTH
      then ok (core.result.Result.Err CoreError.ContentIdTooLong)
      else ok (core.result.Result.Ok ())

/-- [shillbot_core::plan_submit]:
    Source: 'crates/shillbot-core/src/lib.rs', lines 1088:0-1138:1
    Visibility: public -/
def plan_submit
  (task : CoreTaskState) (agent : CoreAgentState) (global : CoreGlobalParams)
  (content_id_len : Std.U64) (caller_is_agent : Bool)
  (agent_state_matches : Bool) (now : Std.I64) :
  Result (core.result.Result SubmitPlan CoreError)
  := do
  if global.paused
  then ok (core.result.Result.Err CoreError.ProtocolPaused)
  else
    let r ← check_submit_content_len task.platform content_id_len
    let cf ← core.result.Result.Insts.CoreOpsTry.branch r
    match cf with
    | core.ops.control_flow.ControlFlow.Continue _ =>
      match task.status with
      | TaskStatusCore.Open =>
        ok (core.result.Result.Err CoreError.InvalidTaskState)
      | TaskStatusCore.Claimed =>
        if caller_is_agent
        then
          let o ← lift (I64.checked_sub task.deadline task.submit_margin)
          let r1 ← core.option.Option.ok_or o CoreError.ArithmeticOverflow
          let cf1 ← core.result.Result.Insts.CoreOpsTry.branch r1
          match cf1 with
          | core.ops.control_flow.ControlFlow.Continue val =>
            if now >= val
            then ok (core.result.Result.Err CoreError.SubmitMarginInsufficient)
            else
              if agent_state_matches
              then
                if agent.claimed_count = 0#u8
                then ok (core.result.Result.Err CoreError.NoActiveClaim)
                else
                  let o1 ← lift (U8.checked_sub agent.claimed_count 1#u8)
                  let r2 ←
                    core.option.Option.ok_or o1 CoreError.ArithmeticOverflow
                  let cf2 ← core.result.Result.Insts.CoreOpsTry.branch r2
                  match cf2 with
                  | core.ops.control_flow.ControlFlow.Continue val1 =>
                    ok (core.result.Result.Ok
                      {
                        next_task :=
                          {
                            task
                              with
                              status := TaskStatusCore.Submitted,
                              submitted_at := now
                          },
                        next_agent := { agent with claimed_count := val1 }
                      })
                  | core.ops.control_flow.ControlFlow.Break residual =>
                    core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                      SubmitPlan (core.convert.FromSame CoreError) residual
              else ok (core.result.Result.Err CoreError.NotTaskAgent)
          | core.ops.control_flow.ControlFlow.Break residual =>
            core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
              SubmitPlan (core.convert.FromSame CoreError) residual
        else ok (core.result.Result.Err CoreError.NotTaskAgent)
      | TaskStatusCore.Submitted =>
        ok (core.result.Result.Err CoreError.InvalidTaskState)
      | TaskStatusCore.Verified =>
        ok (core.result.Result.Err CoreError.InvalidTaskState)
      | TaskStatusCore.Finalized =>
        ok (core.result.Result.Err CoreError.InvalidTaskState)
      | TaskStatusCore.Disputed =>
        ok (core.result.Result.Err CoreError.InvalidTaskState)
      | TaskStatusCore.Resolved =>
        ok (core.result.Result.Err CoreError.InvalidTaskState)
      | TaskStatusCore.Approved =>
        ok (core.result.Result.Err CoreError.InvalidTaskState)
      | TaskStatusCore.Expired =>
        ok (core.result.Result.Err CoreError.InvalidTaskState)
      | TaskStatusCore.EmergencyReturned =>
        ok (core.result.Result.Err CoreError.InvalidTaskState)
    | core.ops.control_flow.ControlFlow.Break residual =>
      core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
        SubmitPlan (core.convert.FromSame CoreError) residual

/-- [shillbot_core::validate_submit_session]:
    Source: 'crates/shillbot-core/src/lib.rs', lines 1141:0-1143:1
    Visibility: public -/
def validate_submit_session
  (session : CoreSessionState) (now : Std.I64) :
  Result (core.result.Result Unit CoreError)
  := do
  check_session_permission session SESSION_SUBMIT_WORK_BIT now

/-- [shillbot_core::plan_submit_session]:
    Source: 'crates/shillbot-core/src/lib.rs', lines 1146:0-1166:1
    Visibility: public -/
def plan_submit_session
  (task : CoreTaskState) (agent : CoreAgentState) (session : CoreSessionState)
  (global : CoreGlobalParams) (content_id_len : Std.U64)
  (caller_is_agent : Bool) (agent_state_matches : Bool) (now : Std.I64) :
  Result (core.result.Result SubmitPlan CoreError)
  := do
  let r ← validate_submit_session session now
  let cf ← core.result.Result.Insts.CoreOpsTry.branch r
  match cf with
  | core.ops.control_flow.ControlFlow.Continue _ =>
    plan_submit task agent global content_id_len caller_is_agent
      agent_state_matches now
  | core.ops.control_flow.ControlFlow.Break residual =>
    core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
      SubmitPlan (core.convert.FromSame CoreError) residual

/-- [shillbot_core::plan_approve]:
    Source: 'crates/shillbot-core/src/lib.rs', lines 1169:0-1187:1
    Visibility: public -/
def plan_approve
  (task : CoreTaskState) (caller_is_client : Bool) :
  Result (core.result.Result CoreTaskState CoreError)
  := do
  match task.status with
  | TaskStatusCore.Open =>
    ok (core.result.Result.Err CoreError.InvalidTaskState)
  | TaskStatusCore.Claimed =>
    ok (core.result.Result.Err CoreError.InvalidTaskState)
  | TaskStatusCore.Submitted =>
    if task.requires_approval != 1#u8
    then ok (core.result.Result.Err CoreError.InvalidTaskState)
    else
      if caller_is_client
      then
        ok (core.result.Result.Ok
          { task with status := TaskStatusCore.Approved })
      else ok (core.result.Result.Err CoreError.NotTaskClient)
  | TaskStatusCore.Verified =>
    ok (core.result.Result.Err CoreError.InvalidTaskState)
  | TaskStatusCore.Finalized =>
    ok (core.result.Result.Err CoreError.InvalidTaskState)
  | TaskStatusCore.Disputed =>
    ok (core.result.Result.Err CoreError.InvalidTaskState)
  | TaskStatusCore.Resolved =>
    ok (core.result.Result.Err CoreError.InvalidTaskState)
  | TaskStatusCore.Approved =>
    ok (core.result.Result.Err CoreError.InvalidTaskState)
  | TaskStatusCore.Expired =>
    ok (core.result.Result.Err CoreError.InvalidTaskState)
  | TaskStatusCore.EmergencyReturned =>
    ok (core.result.Result.Err CoreError.InvalidTaskState)

/-- [shillbot_core::should_reopen_on_zero_score]:
    Source: 'crates/shillbot-core/src/lib.rs', lines 1192:0-1197:1
    Visibility: public -/
def should_reopen_on_zero_score
  (task : CoreTaskState) (score : Std.U64) (now : Std.I64) : Result Bool := do
  if task.platform = PLATFORM_ONCHAIN_ACTION
  then
    if score = 0#u64
    then
      let i ← lift (core.num.I64.saturating_add now task.claim_buffer)
      ok (i < task.deadline)
    else ok false
  else
    if task.platform = PLATFORM_LEAN_PROOF
    then
      if task.requires_approval = 0#u8
      then
        if score = 0#u64
        then
          let i ← lift (core.num.I64.saturating_add now task.claim_buffer)
          ok (i < task.deadline)
        else ok false
      else ok false
    else ok false

/-- [shillbot_core::reopen_task_state]:
    Source: 'crates/shillbot-core/src/lib.rs', lines 1201:0-1224:1
    Visibility: public -/
def reopen_task_state (task : CoreTaskState) : Result CoreTaskState := do
  ok
    {
      task
        with
        status := TaskStatusCore.Open,
        composite_score := 0#u64,
        payment_amount := 0#u64,
        fee_amount := 0#u64,
        submitted_at := 0#i64,
        verified_at := 0#i64,
        challenge_deadline := 0#i64,
        payout_route_kind := PAYOUT_ROUTE_UNSET_OR_LEGACY,
        has_payout_override := false
    }

/-- [shillbot_core::check_verify_required_status]:
    Source: 'crates/shillbot-core/src/lib.rs', lines 1226:0-1238:1 -/
def check_verify_required_status
  (task : CoreTaskState) : Result (core.result.Result Unit CoreError) := do
  if task.requires_approval = 1#u8
  then
    match task.status with
    | TaskStatusCore.Open =>
      ok (core.result.Result.Err CoreError.InvalidTaskState)
    | TaskStatusCore.Claimed =>
      ok (core.result.Result.Err CoreError.InvalidTaskState)
    | TaskStatusCore.Submitted =>
      ok (core.result.Result.Err CoreError.InvalidTaskState)
    | TaskStatusCore.Verified =>
      ok (core.result.Result.Err CoreError.InvalidTaskState)
    | TaskStatusCore.Finalized =>
      ok (core.result.Result.Err CoreError.InvalidTaskState)
    | TaskStatusCore.Disputed =>
      ok (core.result.Result.Err CoreError.InvalidTaskState)
    | TaskStatusCore.Resolved =>
      ok (core.result.Result.Err CoreError.InvalidTaskState)
    | TaskStatusCore.Approved => ok (core.result.Result.Ok ())
    | TaskStatusCore.Expired =>
      ok (core.result.Result.Err CoreError.InvalidTaskState)
    | TaskStatusCore.EmergencyReturned =>
      ok (core.result.Result.Err CoreError.InvalidTaskState)
  else
    match task.status with
    | TaskStatusCore.Open =>
      ok (core.result.Result.Err CoreError.InvalidTaskState)
    | TaskStatusCore.Claimed =>
      ok (core.result.Result.Err CoreError.InvalidTaskState)
    | TaskStatusCore.Submitted => ok (core.result.Result.Ok ())
    | TaskStatusCore.Verified =>
      ok (core.result.Result.Err CoreError.InvalidTaskState)
    | TaskStatusCore.Finalized =>
      ok (core.result.Result.Err CoreError.InvalidTaskState)
    | TaskStatusCore.Disputed =>
      ok (core.result.Result.Err CoreError.InvalidTaskState)
    | TaskStatusCore.Resolved =>
      ok (core.result.Result.Err CoreError.InvalidTaskState)
    | TaskStatusCore.Approved =>
      ok (core.result.Result.Err CoreError.InvalidTaskState)
    | TaskStatusCore.Expired =>
      ok (core.result.Result.Err CoreError.InvalidTaskState)
    | TaskStatusCore.EmergencyReturned =>
      ok (core.result.Result.Err CoreError.InvalidTaskState)

/-- [shillbot_core::commit_verify_plan]:
    Source: 'crates/shillbot-core/src/lib.rs', lines 1240:0-1284:1 -/
def commit_verify_plan
  (task : CoreTaskState) (global : CoreGlobalParams) (score : Std.U64)
  (now : Std.I64) :
  Result (core.result.Result VerifyPlan CoreError)
  := do
  let b ← should_reopen_on_zero_score task score now
  if b
  then
    let cts ← reopen_task_state task
    ok (core.result.Result.Ok
      {
        reopened := true,
        payment_amount := 0#u64,
        fee_amount := 0#u64,
        client_refund := 0#u64,
        next_task := cts
      })
  else
    let r ←
      compute_payout task.escrow_lamports score global.quality_threshold
        global.protocol_fee_bps
    let cf ← core.result.Result.Insts.CoreOpsTry.branch r
    match cf with
    | core.ops.control_flow.ControlFlow.Continue val =>
      let challenge_window ←
        effective_i64_override task.challenge_window_override
          global.challenge_window_seconds
      let o ← lift (I64.checked_add now challenge_window)
      let r1 ← core.option.Option.ok_or o CoreError.ArithmeticOverflow
      let cf1 ← core.result.Result.Insts.CoreOpsTry.branch r1
      match cf1 with
      | core.ops.control_flow.ControlFlow.Continue val1 =>
        ok (core.result.Result.Ok
          {
            reopened := false,
            payment_amount := val.payment_amount,
            fee_amount := val.fee_amount,
            client_refund := val.client_refund,
            next_task :=
              {
                task
                  with
                  status := TaskStatusCore.Verified,
                  composite_score := score,
                  payment_amount := val.payment_amount,
                  fee_amount := val.fee_amount,
                  verified_at := now,
                  challenge_deadline := val1
              }
          })
      | core.ops.control_flow.ControlFlow.Break residual =>
        core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
          VerifyPlan (core.convert.FromSame CoreError) residual
    | core.ops.control_flow.ControlFlow.Break residual =>
      core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
        VerifyPlan (core.convert.FromSame CoreError) residual

/-- [shillbot_core::plan_verify_oracle]:
    Source: 'crates/shillbot-core/src/lib.rs', lines 1287:0-1338:1
    Visibility: public -/
def plan_verify_oracle
  (task : CoreTaskState) (global : CoreGlobalParams)
  (composite_score : Std.U64) (verification_hash_is_nonzero : Bool)
  (oracle_authorized_and_signed : Bool) (now : Std.I64) :
  Result (core.result.Result VerifyPlan CoreError)
  := do
  if global.paused
  then ok (core.result.Result.Err CoreError.ProtocolPaused)
  else
    let r ← check_verify_required_status task
    let cf ← core.result.Result.Insts.CoreOpsTry.branch r
    match cf with
    | core.ops.control_flow.ControlFlow.Continue _ =>
      if task.verification_kind != VERIFICATION_KIND_ORACLE_METRICS
      then ok (core.result.Result.Err CoreError.VerificationKindMismatch)
      else
        if composite_score > MAX_SCORE
        then ok (core.result.Result.Err CoreError.ScoreOutOfBounds)
        else
          if task.platform = PLATFORM_ONCHAIN_ACTION
          then
            if composite_score != 0#u64
            then
              if composite_score != MAX_SCORE
              then ok (core.result.Result.Err CoreError.AttestedScoreNotBinary)
              else
                if verification_hash_is_nonzero
                then
                  if task.platform = PLATFORM_ONCHAIN_ACTION
                  then
                    if global.devnet_enabled
                    then
                      let attestation_delay ←
                        effective_i64_override task.attestation_delay_override
                          global.attestation_delay_seconds
                      let o ←
                        lift (I64.checked_add task.submitted_at
                          attestation_delay)
                      let r1 ←
                        core.option.Option.ok_or o CoreError.ArithmeticOverflow
                      let cf1 ← core.result.Result.Insts.CoreOpsTry.branch r1
                      match cf1 with
                      | core.ops.control_flow.ControlFlow.Continue val =>
                        let o1 ←
                          lift (I64.checked_add val
                            global.staleness_window_seconds)
                        let r2 ←
                          core.option.Option.ok_or o1
                            CoreError.ArithmeticOverflow
                        let cf2 ←
                          core.result.Result.Insts.CoreOpsTry.branch r2
                        match cf2 with
                        | core.ops.control_flow.ControlFlow.Continue val1 =>
                          if val > val1
                          then
                            ok (core.result.Result.Err
                              CoreError.ArithmeticOverflow)
                          else
                            if now < val
                            then
                              ok (core.result.Result.Err
                                CoreError.AttestationStale)
                            else
                              if now > val1
                              then
                                ok (core.result.Result.Err
                                  CoreError.AttestationStale)
                              else
                                if oracle_authorized_and_signed
                                then
                                  commit_verify_plan task global
                                    composite_score now
                                else
                                  ok (core.result.Result.Err
                                    CoreError.OracleAuthorityMismatch)
                        | core.ops.control_flow.ControlFlow.Break residual =>
                          core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                            VerifyPlan (core.convert.FromSame CoreError)
                            residual
                      | core.ops.control_flow.ControlFlow.Break residual =>
                        core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                          VerifyPlan (core.convert.FromSame CoreError) residual
                    else ok (core.result.Result.Err CoreError.DevnetOnly)
                  else
                    let attestation_delay ←
                      effective_i64_override task.attestation_delay_override
                        global.attestation_delay_seconds
                    let o ←
                      lift (I64.checked_add task.submitted_at
                        attestation_delay)
                    let r1 ←
                      core.option.Option.ok_or o CoreError.ArithmeticOverflow
                    let cf1 ← core.result.Result.Insts.CoreOpsTry.branch r1
                    match cf1 with
                    | core.ops.control_flow.ControlFlow.Continue val =>
                      let o1 ←
                        lift (I64.checked_add val
                          global.staleness_window_seconds)
                      let r2 ←
                        core.option.Option.ok_or o1
                          CoreError.ArithmeticOverflow
                      let cf2 ← core.result.Result.Insts.CoreOpsTry.branch r2
                      match cf2 with
                      | core.ops.control_flow.ControlFlow.Continue val1 =>
                        if val > val1
                        then
                          ok (core.result.Result.Err
                            CoreError.ArithmeticOverflow)
                        else
                          if now < val
                          then
                            ok (core.result.Result.Err
                              CoreError.AttestationStale)
                          else
                            if now > val1
                            then
                              ok (core.result.Result.Err
                                CoreError.AttestationStale)
                            else
                              if oracle_authorized_and_signed
                              then
                                commit_verify_plan task global composite_score
                                  now
                              else
                                ok (core.result.Result.Err
                                  CoreError.OracleAuthorityMismatch)
                      | core.ops.control_flow.ControlFlow.Break residual =>
                        core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                          VerifyPlan (core.convert.FromSame CoreError) residual
                    | core.ops.control_flow.ControlFlow.Break residual =>
                      core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                        VerifyPlan (core.convert.FromSame CoreError) residual
                else
                  ok (core.result.Result.Err CoreError.InvalidVerificationHash)
            else
              if verification_hash_is_nonzero
              then
                if task.platform = PLATFORM_ONCHAIN_ACTION
                then
                  if global.devnet_enabled
                  then
                    let attestation_delay ←
                      effective_i64_override task.attestation_delay_override
                        global.attestation_delay_seconds
                    let o ←
                      lift (I64.checked_add task.submitted_at
                        attestation_delay)
                    let r1 ←
                      core.option.Option.ok_or o CoreError.ArithmeticOverflow
                    let cf1 ← core.result.Result.Insts.CoreOpsTry.branch r1
                    match cf1 with
                    | core.ops.control_flow.ControlFlow.Continue val =>
                      let o1 ←
                        lift (I64.checked_add val
                          global.staleness_window_seconds)
                      let r2 ←
                        core.option.Option.ok_or o1
                          CoreError.ArithmeticOverflow
                      let cf2 ← core.result.Result.Insts.CoreOpsTry.branch r2
                      match cf2 with
                      | core.ops.control_flow.ControlFlow.Continue val1 =>
                        if val > val1
                        then
                          ok (core.result.Result.Err
                            CoreError.ArithmeticOverflow)
                        else
                          if now < val
                          then
                            ok (core.result.Result.Err
                              CoreError.AttestationStale)
                          else
                            if now > val1
                            then
                              ok (core.result.Result.Err
                                CoreError.AttestationStale)
                            else
                              if oracle_authorized_and_signed
                              then
                                commit_verify_plan task global composite_score
                                  now
                              else
                                ok (core.result.Result.Err
                                  CoreError.OracleAuthorityMismatch)
                      | core.ops.control_flow.ControlFlow.Break residual =>
                        core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                          VerifyPlan (core.convert.FromSame CoreError) residual
                    | core.ops.control_flow.ControlFlow.Break residual =>
                      core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                        VerifyPlan (core.convert.FromSame CoreError) residual
                  else ok (core.result.Result.Err CoreError.DevnetOnly)
                else
                  let attestation_delay ←
                    effective_i64_override task.attestation_delay_override
                      global.attestation_delay_seconds
                  let o ←
                    lift (I64.checked_add task.submitted_at attestation_delay)
                  let r1 ←
                    core.option.Option.ok_or o CoreError.ArithmeticOverflow
                  let cf1 ← core.result.Result.Insts.CoreOpsTry.branch r1
                  match cf1 with
                  | core.ops.control_flow.ControlFlow.Continue val =>
                    let o1 ←
                      lift (I64.checked_add val
                        global.staleness_window_seconds)
                    let r2 ←
                      core.option.Option.ok_or o1 CoreError.ArithmeticOverflow
                    let cf2 ← core.result.Result.Insts.CoreOpsTry.branch r2
                    match cf2 with
                    | core.ops.control_flow.ControlFlow.Continue val1 =>
                      if val > val1
                      then
                        ok (core.result.Result.Err
                          CoreError.ArithmeticOverflow)
                      else
                        if now < val
                        then
                          ok (core.result.Result.Err
                            CoreError.AttestationStale)
                        else
                          if now > val1
                          then
                            ok (core.result.Result.Err
                              CoreError.AttestationStale)
                          else
                            if oracle_authorized_and_signed
                            then
                              commit_verify_plan task global composite_score
                                now
                            else
                              ok (core.result.Result.Err
                                CoreError.OracleAuthorityMismatch)
                    | core.ops.control_flow.ControlFlow.Break residual =>
                      core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                        VerifyPlan (core.convert.FromSame CoreError) residual
                  | core.ops.control_flow.ControlFlow.Break residual =>
                    core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                      VerifyPlan (core.convert.FromSame CoreError) residual
              else
                ok (core.result.Result.Err CoreError.InvalidVerificationHash)
          else
            if verification_hash_is_nonzero
            then
              if task.platform = PLATFORM_ONCHAIN_ACTION
              then
                if global.devnet_enabled
                then
                  let attestation_delay ←
                    effective_i64_override task.attestation_delay_override
                      global.attestation_delay_seconds
                  let o ←
                    lift (I64.checked_add task.submitted_at attestation_delay)
                  let r1 ←
                    core.option.Option.ok_or o CoreError.ArithmeticOverflow
                  let cf1 ← core.result.Result.Insts.CoreOpsTry.branch r1
                  match cf1 with
                  | core.ops.control_flow.ControlFlow.Continue val =>
                    let o1 ←
                      lift (I64.checked_add val
                        global.staleness_window_seconds)
                    let r2 ←
                      core.option.Option.ok_or o1 CoreError.ArithmeticOverflow
                    let cf2 ← core.result.Result.Insts.CoreOpsTry.branch r2
                    match cf2 with
                    | core.ops.control_flow.ControlFlow.Continue val1 =>
                      if val > val1
                      then
                        ok (core.result.Result.Err
                          CoreError.ArithmeticOverflow)
                      else
                        if now < val
                        then
                          ok (core.result.Result.Err
                            CoreError.AttestationStale)
                        else
                          if now > val1
                          then
                            ok (core.result.Result.Err
                              CoreError.AttestationStale)
                          else
                            if oracle_authorized_and_signed
                            then
                              commit_verify_plan task global composite_score
                                now
                            else
                              ok (core.result.Result.Err
                                CoreError.OracleAuthorityMismatch)
                    | core.ops.control_flow.ControlFlow.Break residual =>
                      core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                        VerifyPlan (core.convert.FromSame CoreError) residual
                  | core.ops.control_flow.ControlFlow.Break residual =>
                    core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                      VerifyPlan (core.convert.FromSame CoreError) residual
                else ok (core.result.Result.Err CoreError.DevnetOnly)
              else
                let attestation_delay ←
                  effective_i64_override task.attestation_delay_override
                    global.attestation_delay_seconds
                let o ←
                  lift (I64.checked_add task.submitted_at attestation_delay)
                let r1 ←
                  core.option.Option.ok_or o CoreError.ArithmeticOverflow
                let cf1 ← core.result.Result.Insts.CoreOpsTry.branch r1
                match cf1 with
                | core.ops.control_flow.ControlFlow.Continue val =>
                  let o1 ←
                    lift (I64.checked_add val global.staleness_window_seconds)
                  let r2 ←
                    core.option.Option.ok_or o1 CoreError.ArithmeticOverflow
                  let cf2 ← core.result.Result.Insts.CoreOpsTry.branch r2
                  match cf2 with
                  | core.ops.control_flow.ControlFlow.Continue val1 =>
                    if val > val1
                    then
                      ok (core.result.Result.Err CoreError.ArithmeticOverflow)
                    else
                      if now < val
                      then
                        ok (core.result.Result.Err CoreError.AttestationStale)
                      else
                        if now > val1
                        then
                          ok (core.result.Result.Err
                            CoreError.AttestationStale)
                        else
                          if oracle_authorized_and_signed
                          then
                            commit_verify_plan task global composite_score now
                          else
                            ok (core.result.Result.Err
                              CoreError.OracleAuthorityMismatch)
                  | core.ops.control_flow.ControlFlow.Break residual =>
                    core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                      VerifyPlan (core.convert.FromSame CoreError) residual
                | core.ops.control_flow.ControlFlow.Break residual =>
                  core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                    VerifyPlan (core.convert.FromSame CoreError) residual
            else ok (core.result.Result.Err CoreError.InvalidVerificationHash)
    | core.ops.control_flow.ControlFlow.Break residual =>
      core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
        VerifyPlan (core.convert.FromSame CoreError) residual

/-- [shillbot_core::plan_verify_attested]:
    Source: 'crates/shillbot-core/src/lib.rs', lines 1341:0-1380:1
    Visibility: public -/
def plan_verify_attested
  (task : CoreTaskState) (global : CoreGlobalParams) (score : Std.U64)
  (verification_hash_is_nonzero : Bool) (attester_is_oracle_authority : Bool)
  (attester_is_task_agent : Bool) (now : Std.I64) :
  Result (core.result.Result VerifyPlan CoreError)
  := do
  if global.paused
  then ok (core.result.Result.Err CoreError.ProtocolPaused)
  else
    let r ← check_verify_required_status task
    let cf ← core.result.Result.Insts.CoreOpsTry.branch r
    match cf with
    | core.ops.control_flow.ControlFlow.Continue _ =>
      if task.verification_kind != VERIFICATION_KIND_DETERMINISTIC_ATTESTED
      then ok (core.result.Result.Err CoreError.VerificationKindMismatch)
      else
        if attester_is_oracle_authority
        then
          if attester_is_task_agent
          then ok (core.result.Result.Err CoreError.ArmsLengthViolation)
          else
            if score != 0#u64
            then
              if score != MAX_SCORE
              then ok (core.result.Result.Err CoreError.AttestedScoreNotBinary)
              else
                if global.quality_threshold >= MAX_SCORE
                then
                  ok (core.result.Result.Err
                    CoreError.QualityThresholdTooHighForBinary)
                else
                  if verification_hash_is_nonzero
                  then
                    let eff_timeout ←
                      effective_i64_override task.verification_timeout_override
                        global.verification_timeout_seconds
                    let i ←
                      lift (core.num.I64.saturating_add task.submitted_at
                        eff_timeout)
                    if now > i
                    then
                      ok (core.result.Result.Err
                        CoreError.VerificationTimeoutExceeded)
                    else commit_verify_plan task global score now
                  else
                    ok (core.result.Result.Err
                      CoreError.InvalidVerificationHash)
            else
              if global.quality_threshold >= MAX_SCORE
              then
                ok (core.result.Result.Err
                  CoreError.QualityThresholdTooHighForBinary)
              else
                if verification_hash_is_nonzero
                then
                  let eff_timeout ←
                    effective_i64_override task.verification_timeout_override
                      global.verification_timeout_seconds
                  let i ←
                    lift (core.num.I64.saturating_add task.submitted_at
                      eff_timeout)
                  if now > i
                  then
                    ok (core.result.Result.Err
                      CoreError.VerificationTimeoutExceeded)
                  else commit_verify_plan task global score now
                else
                  ok (core.result.Result.Err CoreError.InvalidVerificationHash)
        else ok (core.result.Result.Err CoreError.OracleAuthorityMismatch)
    | core.ops.control_flow.ControlFlow.Break residual =>
      core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
        VerifyPlan (core.convert.FromSame CoreError) residual

/-- [shillbot_core::plan_atomic_m2_verify]:
    Source: 'crates/shillbot-core/src/lib.rs', lines 1385:0-1434:1
    Visibility: public -/
def plan_atomic_m2_verify
  (task : CoreTaskState) (agent : CoreAgentState) (global : CoreGlobalParams)
  (content_id_len : Std.U64) (score : Std.U64)
  (verification_hash_is_nonzero : Bool) (attester_is_oracle_authority : Bool)
  (attester_is_task_agent : Bool) (now : Std.I64) :
  Result (core.result.Result AtomicM2VerifyPlan CoreError)
  := do
  let bundle_mode ←
    required_claim_bundle_mode task.platform task.verification_kind
      task.requires_approval
  match bundle_mode with
  | ClaimBundleMode.Standalone =>
    ok (core.result.Result.Err CoreError.InvalidInstructionBundle)
  | ClaimBundleMode.AtomicSubmitM1 =>
    ok (core.result.Result.Err CoreError.InvalidInstructionBundle)
  | ClaimBundleMode.AtomicVerifiedM2 =>
    if score != MAX_SCORE
    then ok (core.result.Result.Err CoreError.InvalidInstructionBundle)
    else
      let r ← plan_claim task agent global now true
      let cf ← core.result.Result.Insts.CoreOpsTry.branch r
      match cf with
      | core.ops.control_flow.ControlFlow.Continue val =>
        let r1 ←
          plan_submit val.next_task val.next_agent global content_id_len true
            true now
        let cf1 ← core.result.Result.Insts.CoreOpsTry.branch r1
        match cf1 with
        | core.ops.control_flow.ControlFlow.Continue val1 =>
          let r2 ←
            plan_verify_attested val1.next_task global score
              verification_hash_is_nonzero attester_is_oracle_authority
              attester_is_task_agent now
          let cf2 ← core.result.Result.Insts.CoreOpsTry.branch r2
          match cf2 with
          | core.ops.control_flow.ControlFlow.Continue val2 =>
            ok (core.result.Result.Ok
              {
                payment_amount := val2.payment_amount,
                fee_amount := val2.fee_amount,
                client_refund := val2.client_refund,
                next_task := val2.next_task,
                next_agent := val1.next_agent
              })
          | core.ops.control_flow.ControlFlow.Break residual =>
            core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
              AtomicM2VerifyPlan (core.convert.FromSame CoreError) residual
        | core.ops.control_flow.ControlFlow.Break residual =>
          core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
            AtomicM2VerifyPlan (core.convert.FromSame CoreError) residual
      | core.ops.control_flow.ControlFlow.Break residual =>
        core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
          AtomicM2VerifyPlan (core.convert.FromSame CoreError) residual

/-- [shillbot_core::apply_agent_completion_stats]:
    Source: 'crates/shillbot-core/src/lib.rs', lines 1437:0-1460:1
    Visibility: public -/
def apply_agent_completion_stats
  (agent : CoreAgentState) (payment_amount : Std.U64)
  (composite_score : Std.U64) :
  Result (core.result.Result CoreAgentState CoreError)
  := do
  let o ← lift (U64.checked_add agent.total_completed 1#u64)
  let r ← core.option.Option.ok_or o CoreError.ArithmeticOverflow
  let cf ← core.result.Result.Insts.CoreOpsTry.branch r
  match cf with
  | core.ops.control_flow.ControlFlow.Continue val =>
    let o1 ← lift (U64.checked_add agent.total_earned payment_amount)
    let r1 ← core.option.Option.ok_or o1 CoreError.ArithmeticOverflow
    let cf1 ← core.result.Result.Insts.CoreOpsTry.branch r1
    match cf1 with
    | core.ops.control_flow.ControlFlow.Continue val1 =>
      let o2 ← lift (U64.checked_add agent.total_score_sum composite_score)
      let r2 ← core.option.Option.ok_or o2 CoreError.ArithmeticOverflow
      let cf2 ← core.result.Result.Insts.CoreOpsTry.branch r2
      match cf2 with
      | core.ops.control_flow.ControlFlow.Continue val2 =>
        ok (core.result.Result.Ok
          {
            agent
              with
              total_completed := val,
              total_earned := val1,
              total_score_sum := val2
          })
      | core.ops.control_flow.ControlFlow.Break residual =>
        core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
          CoreAgentState (core.convert.FromSame CoreError) residual
    | core.ops.control_flow.ControlFlow.Break residual =>
      core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
        CoreAgentState (core.convert.FromSame CoreError) residual
  | core.ops.control_flow.ControlFlow.Break residual =>
    core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
      CoreAgentState (core.convert.FromSame CoreError) residual

/-- [shillbot_core::plan_finalize]:
    Source: 'crates/shillbot-core/src/lib.rs', lines 1463:0-1505:1
    Visibility: public -/
def plan_finalize
  (task : CoreTaskState) (global : CoreGlobalParams) (now : Std.I64)
  (payout_recipient_valid : Bool) :
  Result (core.result.Result FinalizePlan CoreError)
  := do
  if global.paused
  then ok (core.result.Result.Err CoreError.ProtocolPaused)
  else
    match task.status with
    | TaskStatusCore.Open =>
      ok (core.result.Result.Err CoreError.InvalidTaskState)
    | TaskStatusCore.Claimed =>
      ok (core.result.Result.Err CoreError.InvalidTaskState)
    | TaskStatusCore.Submitted =>
      ok (core.result.Result.Err CoreError.InvalidTaskState)
    | TaskStatusCore.Verified =>
      if now <= task.challenge_deadline
      then ok (core.result.Result.Err CoreError.ChallengeWindowOpen)
      else
        if payout_recipient_valid
        then
          let o ← lift (U64.checked_add task.payment_amount task.fee_amount)
          let r ← core.option.Option.ok_or o CoreError.ArithmeticOverflow
          let cf ← core.result.Result.Insts.CoreOpsTry.branch r
          match cf with
          | core.ops.control_flow.ControlFlow.Continue val =>
            if val > task.escrow_lamports
            then ok (core.result.Result.Err CoreError.PaymentExceedsEscrow)
            else
              let o1 ← lift (U64.checked_sub task.escrow_lamports val)
              let r1 ←
                core.option.Option.ok_or o1 CoreError.ArithmeticOverflow
              let cf1 ← core.result.Result.Insts.CoreOpsTry.branch r1
              match cf1 with
              | core.ops.control_flow.ControlFlow.Continue val1 =>
                ok (core.result.Result.Ok
                  {
                    next_task :=
                      { task with status := TaskStatusCore.Finalized },
                    to_agent := task.payment_amount,
                    to_treasury := task.fee_amount,
                    to_client := val1,
                    escrow_released := task.escrow_lamports,
                    should_update_agent_stats := (task.payment_amount > 0#u64)
                  })
              | core.ops.control_flow.ControlFlow.Break residual =>
                core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                  FinalizePlan (core.convert.FromSame CoreError) residual
          | core.ops.control_flow.ControlFlow.Break residual =>
            core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
              FinalizePlan (core.convert.FromSame CoreError) residual
        else ok (core.result.Result.Err CoreError.NotTaskAgent)
    | TaskStatusCore.Finalized =>
      ok (core.result.Result.Err CoreError.InvalidTaskState)
    | TaskStatusCore.Disputed =>
      ok (core.result.Result.Err CoreError.InvalidTaskState)
    | TaskStatusCore.Resolved =>
      ok (core.result.Result.Err CoreError.InvalidTaskState)
    | TaskStatusCore.Approved =>
      ok (core.result.Result.Err CoreError.InvalidTaskState)
    | TaskStatusCore.Expired =>
      ok (core.result.Result.Err CoreError.InvalidTaskState)
    | TaskStatusCore.EmergencyReturned =>
      ok (core.result.Result.Err CoreError.InvalidTaskState)

/-- [shillbot_core::plan_challenge]:
    Source: 'crates/shillbot-core/src/lib.rs', lines 1508:0-1546:1
    Visibility: public -/
def plan_challenge
  (task : CoreTaskState) (global : CoreGlobalParams)
  (is_client_challenge : Bool) (now : Std.I64) :
  Result (core.result.Result ChallengePlan CoreError)
  := do
  if global.paused
  then ok (core.result.Result.Err CoreError.ProtocolPaused)
  else
    match task.status with
    | TaskStatusCore.Open =>
      ok (core.result.Result.Err CoreError.InvalidTaskState)
    | TaskStatusCore.Claimed =>
      ok (core.result.Result.Err CoreError.InvalidTaskState)
    | TaskStatusCore.Submitted =>
      ok (core.result.Result.Err CoreError.InvalidTaskState)
    | TaskStatusCore.Verified =>
      if now >= task.challenge_deadline
      then ok (core.result.Result.Err CoreError.ChallengeWindowClosed)
      else
        let i ← lift (UScalar.cast .U16 core.num.U8.MAX)
        if global.challenge_bond_multiplier_bps > i
        then ok (core.result.Result.Err CoreError.ArithmeticOverflow)
        else
          let multiplier ←
            lift (UScalar.cast .U8 global.challenge_bond_multiplier_bps)
          let r ← compute_challenge_bond task.escrow_lamports multiplier
          let cf ← core.result.Result.Insts.CoreOpsTry.branch r
          match cf with
          | core.ops.control_flow.ControlFlow.Continue val =>
            ok (core.result.Result.Ok
              {
                next_task := { task with status := TaskStatusCore.Disputed },
                challenge :=
                  {
                    bond_lamports := val,
                    is_client_challenge,
                    created_at := now,
                    resolved := false,
                    challenger_won := false
                  },
                bond_inflow := val
              })
          | core.ops.control_flow.ControlFlow.Break residual =>
            core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
              ChallengePlan (core.convert.FromSame CoreError) residual
    | TaskStatusCore.Finalized =>
      ok (core.result.Result.Err CoreError.InvalidTaskState)
    | TaskStatusCore.Disputed =>
      ok (core.result.Result.Err CoreError.InvalidTaskState)
    | TaskStatusCore.Resolved =>
      ok (core.result.Result.Err CoreError.InvalidTaskState)
    | TaskStatusCore.Approved =>
      ok (core.result.Result.Err CoreError.InvalidTaskState)
    | TaskStatusCore.Expired =>
      ok (core.result.Result.Err CoreError.InvalidTaskState)
    | TaskStatusCore.EmergencyReturned =>
      ok (core.result.Result.Err CoreError.InvalidTaskState)

/-- [shillbot_core::check_authority_dispute_window]:
    Source: 'crates/shillbot-core/src/lib.rs', lines 1548:0-1563:1 -/
def check_authority_dispute_window
  (created_at : Std.I64) (dispute_resolution_window_seconds : Std.I64)
  (now : Std.I64) :
  Result (core.result.Result Unit CoreError)
  := do
  if dispute_resolution_window_seconds <= 0#i64
  then ok (core.result.Result.Ok ())
  else
    let o ←
      lift (I64.checked_add created_at dispute_resolution_window_seconds)
    let r ← core.option.Option.ok_or o CoreError.ArithmeticOverflow
    let cf ← core.result.Result.Insts.CoreOpsTry.branch r
    match cf with
    | core.ops.control_flow.ControlFlow.Continue val =>
      if now > val
      then ok (core.result.Result.Err CoreError.ChallengeWindowClosed)
      else ok (core.result.Result.Ok ())
    | core.ops.control_flow.ControlFlow.Break residual =>
      core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
        Unit (core.convert.FromSame CoreError) residual

/-- [shillbot_core::plan_resolve_challenge]:
    Source: 'crates/shillbot-core/src/lib.rs', lines 1566:0-1647:1
    Visibility: public -/
def plan_resolve_challenge
  (task : CoreTaskState) (challenge : CoreChallengeState)
  (global : CoreGlobalParams) (challenger_won : Bool)
  (caller_is_authority : Bool) (challenge_matches_task : Bool)
  (payout_recipient_valid : Bool) (now : Std.I64) :
  Result (core.result.Result ResolveChallengePlan CoreError)
  := do
  match task.status with
  | TaskStatusCore.Open =>
    ok (core.result.Result.Err CoreError.InvalidTaskState)
  | TaskStatusCore.Claimed =>
    ok (core.result.Result.Err CoreError.InvalidTaskState)
  | TaskStatusCore.Submitted =>
    ok (core.result.Result.Err CoreError.InvalidTaskState)
  | TaskStatusCore.Verified =>
    ok (core.result.Result.Err CoreError.InvalidTaskState)
  | TaskStatusCore.Finalized =>
    ok (core.result.Result.Err CoreError.InvalidTaskState)
  | TaskStatusCore.Disputed =>
    if caller_is_authority
    then
      if challenge_matches_task
      then
        if challenge.resolved
        then ok (core.result.Result.Err CoreError.InvalidTaskState)
        else
          let r ←
            check_authority_dispute_window challenge.created_at
              global.dispute_resolution_window_seconds now
          let cf ← core.result.Result.Insts.CoreOpsTry.branch r
          match cf with
          | core.ops.control_flow.ControlFlow.Continue _ =>
            if challenger_won
            then
              ok (core.result.Result.Ok
                {
                  next_task := { task with status := TaskStatusCore.Resolved },
                  next_challenge :=
                    { challenge with resolved := true, challenger_won },
                  escrow_to_agent := 0#u64,
                  escrow_to_treasury := 0#u64,
                  escrow_to_client := task.escrow_lamports,
                  escrow_released := task.escrow_lamports,
                  bond_to_agent := 0#u64,
                  bond_to_treasury := 0#u64,
                  bond_to_challenger := challenge.bond_lamports,
                  bond_released := challenge.bond_lamports,
                  bond_slashed := 0#u64,
                  should_update_agent_stats := false,
                  should_bump_challenges_lost := true
                })
            else
              if payout_recipient_valid
              then
                let o ←
                  lift (U64.checked_add task.payment_amount task.fee_amount)
                let r1 ←
                  core.option.Option.ok_or o CoreError.ArithmeticOverflow
                let cf1 ← core.result.Result.Insts.CoreOpsTry.branch r1
                match cf1 with
                | core.ops.control_flow.ControlFlow.Continue val =>
                  let o1 ← lift (U64.checked_sub task.escrow_lamports val)
                  let r2 ←
                    core.option.Option.ok_or o1 CoreError.ArithmeticOverflow
                  let cf2 ← core.result.Result.Insts.CoreOpsTry.branch r2
                  match cf2 with
                  | core.ops.control_flow.ControlFlow.Continue val1 =>
                    let r3 ←
                      compute_bond_slash challenge.bond_lamports
                        global.bond_slash_treasury_bps
                    let cf3 ← core.result.Result.Insts.CoreOpsTry.branch r3
                    match cf3 with
                    | core.ops.control_flow.ControlFlow.Continue val2 =>
                      ok (core.result.Result.Ok
                        {
                          next_task :=
                            { task with status := TaskStatusCore.Resolved },
                          next_challenge :=
                            { challenge with resolved := true, challenger_won },
                          escrow_to_agent := task.payment_amount,
                          escrow_to_treasury := task.fee_amount,
                          escrow_to_client := val1,
                          escrow_released := task.escrow_lamports,
                          bond_to_agent := val2.agent_share,
                          bond_to_treasury := val2.treasury_share,
                          bond_to_challenger := 0#u64,
                          bond_released := challenge.bond_lamports,
                          bond_slashed := challenge.bond_lamports,
                          should_update_agent_stats :=
                            (task.payment_amount > 0#u64),
                          should_bump_challenges_lost := false
                        })
                    | core.ops.control_flow.ControlFlow.Break residual =>
                      core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                        ResolveChallengePlan (core.convert.FromSame CoreError)
                        residual
                  | core.ops.control_flow.ControlFlow.Break residual =>
                    core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                      ResolveChallengePlan (core.convert.FromSame CoreError)
                      residual
                | core.ops.control_flow.ControlFlow.Break residual =>
                  core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                    ResolveChallengePlan (core.convert.FromSame CoreError)
                    residual
              else ok (core.result.Result.Err CoreError.NotTaskAgent)
          | core.ops.control_flow.ControlFlow.Break residual =>
            core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
              ResolveChallengePlan (core.convert.FromSame CoreError) residual
      else ok (core.result.Result.Err CoreError.InvalidTaskState)
    else ok (core.result.Result.Err CoreError.NotAuthority)
  | TaskStatusCore.Resolved =>
    ok (core.result.Result.Err CoreError.InvalidTaskState)
  | TaskStatusCore.Approved =>
    ok (core.result.Result.Err CoreError.InvalidTaskState)
  | TaskStatusCore.Expired =>
    ok (core.result.Result.Err CoreError.InvalidTaskState)
  | TaskStatusCore.EmergencyReturned =>
    ok (core.result.Result.Err CoreError.InvalidTaskState)

/-- [shillbot_core::plan_resolve_challenge_default]:
    Source: 'crates/shillbot-core/src/lib.rs', lines 1651:0-1715:1
    Visibility: public -/
def plan_resolve_challenge_default
  (task : CoreTaskState) (challenge : CoreChallengeState)
  (global : CoreGlobalParams) (challenge_matches_task : Bool)
  (payout_recipient_valid : Bool) (now : Std.I64) :
  Result (core.result.Result ResolveChallengePlan CoreError)
  := do
  match task.status with
  | TaskStatusCore.Open =>
    ok (core.result.Result.Err CoreError.InvalidTaskState)
  | TaskStatusCore.Claimed =>
    ok (core.result.Result.Err CoreError.InvalidTaskState)
  | TaskStatusCore.Submitted =>
    ok (core.result.Result.Err CoreError.InvalidTaskState)
  | TaskStatusCore.Verified =>
    ok (core.result.Result.Err CoreError.InvalidTaskState)
  | TaskStatusCore.Finalized =>
    ok (core.result.Result.Err CoreError.InvalidTaskState)
  | TaskStatusCore.Disputed =>
    if challenge_matches_task
    then
      if challenge.resolved
      then ok (core.result.Result.Err CoreError.InvalidTaskState)
      else
        if global.dispute_resolution_window_seconds <= 0#i64
        then ok (core.result.Result.Err CoreError.DisputeWindowDisabled)
        else
          let o ←
            lift (I64.checked_add challenge.created_at
              global.dispute_resolution_window_seconds)
          let r ← core.option.Option.ok_or o CoreError.ArithmeticOverflow
          let cf ← core.result.Result.Insts.CoreOpsTry.branch r
          match cf with
          | core.ops.control_flow.ControlFlow.Continue val =>
            if now <= val
            then ok (core.result.Result.Err CoreError.DisputeWindowStillOpen)
            else
              if payout_recipient_valid
              then
                let o1 ←
                  lift (U64.checked_add task.payment_amount task.fee_amount)
                let r1 ←
                  core.option.Option.ok_or o1 CoreError.ArithmeticOverflow
                let cf1 ← core.result.Result.Insts.CoreOpsTry.branch r1
                match cf1 with
                | core.ops.control_flow.ControlFlow.Continue val1 =>
                  if val1 > task.escrow_lamports
                  then
                    ok (core.result.Result.Err CoreError.PaymentExceedsEscrow)
                  else
                    let o2 ← lift (U64.checked_sub task.escrow_lamports val1)
                    let r2 ←
                      core.option.Option.ok_or o2 CoreError.ArithmeticOverflow
                    let cf2 ← core.result.Result.Insts.CoreOpsTry.branch r2
                    match cf2 with
                    | core.ops.control_flow.ControlFlow.Continue val2 =>
                      ok (core.result.Result.Ok
                        {
                          next_task :=
                            { task with status := TaskStatusCore.Resolved },
                          next_challenge :=
                            {
                              challenge
                                with
                                resolved := true, challenger_won := false
                            },
                          escrow_to_agent := task.payment_amount,
                          escrow_to_treasury := task.fee_amount,
                          escrow_to_client := val2,
                          escrow_released := task.escrow_lamports,
                          bond_to_agent := 0#u64,
                          bond_to_treasury := 0#u64,
                          bond_to_challenger := challenge.bond_lamports,
                          bond_released := challenge.bond_lamports,
                          bond_slashed := 0#u64,
                          should_update_agent_stats :=
                            (task.payment_amount > 0#u64),
                          should_bump_challenges_lost := false
                        })
                    | core.ops.control_flow.ControlFlow.Break residual =>
                      core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                        ResolveChallengePlan (core.convert.FromSame CoreError)
                        residual
                | core.ops.control_flow.ControlFlow.Break residual =>
                  core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                    ResolveChallengePlan (core.convert.FromSame CoreError)
                    residual
              else ok (core.result.Result.Err CoreError.NotTaskAgent)
          | core.ops.control_flow.ControlFlow.Break residual =>
            core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
              ResolveChallengePlan (core.convert.FromSame CoreError) residual
    else ok (core.result.Result.Err CoreError.InvalidTaskState)
  | TaskStatusCore.Resolved =>
    ok (core.result.Result.Err CoreError.InvalidTaskState)
  | TaskStatusCore.Approved =>
    ok (core.result.Result.Err CoreError.InvalidTaskState)
  | TaskStatusCore.Expired =>
    ok (core.result.Result.Err CoreError.InvalidTaskState)
  | TaskStatusCore.EmergencyReturned =>
    ok (core.result.Result.Err CoreError.InvalidTaskState)

/-- [shillbot_core::plan_expire]:
    Source: 'crates/shillbot-core/src/lib.rs', lines 1718:0-1761:1
    Visibility: public -/
def plan_expire
  (task : CoreTaskState) (global : CoreGlobalParams) (now : Std.I64) :
  Result (core.result.Result ExpirePlan CoreError)
  := do
  match task.status with
  | TaskStatusCore.Open =>
    if now <= task.deadline
    then ok (core.result.Result.Err CoreError.DeadlineExpired)
    else
      ok (core.result.Result.Ok
        {
          next_task := { task with status := TaskStatusCore.Expired },
          escrow_to_client := task.escrow_lamports,
          decrement_agent_claimed_count := false
        })
  | TaskStatusCore.Claimed =>
    if now <= task.deadline
    then ok (core.result.Result.Err CoreError.DeadlineExpired)
    else
      ok (core.result.Result.Ok
        {
          next_task := { task with status := TaskStatusCore.Expired },
          escrow_to_client := task.escrow_lamports,
          decrement_agent_claimed_count := true
        })
  | TaskStatusCore.Submitted =>
    let verification_timeout ←
      effective_i64_override task.verification_timeout_override
        global.verification_timeout_seconds
    let o ← lift (I64.checked_add task.submitted_at verification_timeout)
    let r ← core.option.Option.ok_or o CoreError.ArithmeticOverflow
    let cf ← core.result.Result.Insts.CoreOpsTry.branch r
    match cf with
    | core.ops.control_flow.ControlFlow.Continue val =>
      if now <= val
      then ok (core.result.Result.Err CoreError.VerificationTimeoutNotReached)
      else
        ok (core.result.Result.Ok
          {
            next_task := { task with status := TaskStatusCore.Expired },
            escrow_to_client := task.escrow_lamports,
            decrement_agent_claimed_count := false
          })
    | core.ops.control_flow.ControlFlow.Break residual =>
      core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
        ExpirePlan (core.convert.FromSame CoreError) residual
  | TaskStatusCore.Verified =>
    ok (core.result.Result.Err CoreError.InvalidTaskState)
  | TaskStatusCore.Finalized =>
    ok (core.result.Result.Err CoreError.InvalidTaskState)
  | TaskStatusCore.Disputed =>
    ok (core.result.Result.Err CoreError.InvalidTaskState)
  | TaskStatusCore.Resolved =>
    ok (core.result.Result.Err CoreError.InvalidTaskState)
  | TaskStatusCore.Approved =>
    let verification_timeout ←
      effective_i64_override task.verification_timeout_override
        global.verification_timeout_seconds
    let o ← lift (I64.checked_add task.submitted_at verification_timeout)
    let r ← core.option.Option.ok_or o CoreError.ArithmeticOverflow
    let cf ← core.result.Result.Insts.CoreOpsTry.branch r
    match cf with
    | core.ops.control_flow.ControlFlow.Continue val =>
      if now <= val
      then ok (core.result.Result.Err CoreError.VerificationTimeoutNotReached)
      else
        ok (core.result.Result.Ok
          {
            next_task := { task with status := TaskStatusCore.Expired },
            escrow_to_client := task.escrow_lamports,
            decrement_agent_claimed_count := false
          })
    | core.ops.control_flow.ControlFlow.Break residual =>
      core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
        ExpirePlan (core.convert.FromSame CoreError) residual
  | TaskStatusCore.Expired =>
    ok (core.result.Result.Err CoreError.InvalidTaskState)
  | TaskStatusCore.EmergencyReturned =>
    ok (core.result.Result.Err CoreError.InvalidTaskState)

/-- [shillbot_core::is_emergency_returnable_status]:
    Source: 'crates/shillbot-core/src/lib.rs', lines 1765:0-1767:1
    Visibility: public -/
def is_emergency_returnable_status
  (status : TaskStatusCore) : Result Bool := do
  match status with
  | TaskStatusCore.Open => ok true
  | TaskStatusCore.Claimed => ok true
  | TaskStatusCore.Submitted => ok false
  | TaskStatusCore.Verified => ok false
  | TaskStatusCore.Finalized => ok false
  | TaskStatusCore.Disputed => ok false
  | TaskStatusCore.Resolved => ok false
  | TaskStatusCore.Approved => ok false
  | TaskStatusCore.Expired => ok false
  | TaskStatusCore.EmergencyReturned => ok false

/-- [shillbot_core::plan_emergency_return]:
    Source: 'crates/shillbot-core/src/lib.rs', lines 1770:0-1795:1
    Visibility: public -/
def plan_emergency_return
  (task : CoreTaskState) (caller_is_authority : Bool) (client_matches : Bool)
  (task_account_lamports : Std.U64) :
  Result (core.result.Result EmergencyReturnPlan CoreError)
  := do
  if caller_is_authority
  then
    let b ← is_emergency_returnable_status task.status
    if b
    then
      if client_matches
      then
        match task.status with
        | TaskStatusCore.Open =>
          ok (core.result.Result.Ok
            {
              next_task :=
                { task with status := TaskStatusCore.EmergencyReturned },
              lamports_to_client := task_account_lamports,
              decrement_agent_claimed_count := false
            })
        | TaskStatusCore.Claimed =>
          ok (core.result.Result.Ok
            {
              next_task :=
                { task with status := TaskStatusCore.EmergencyReturned },
              lamports_to_client := task_account_lamports,
              decrement_agent_claimed_count := true
            })
        | TaskStatusCore.Submitted =>
          ok (core.result.Result.Ok
            {
              next_task :=
                { task with status := TaskStatusCore.EmergencyReturned },
              lamports_to_client := task_account_lamports,
              decrement_agent_claimed_count := false
            })
        | TaskStatusCore.Verified =>
          ok (core.result.Result.Ok
            {
              next_task :=
                { task with status := TaskStatusCore.EmergencyReturned },
              lamports_to_client := task_account_lamports,
              decrement_agent_claimed_count := false
            })
        | TaskStatusCore.Finalized =>
          ok (core.result.Result.Ok
            {
              next_task :=
                { task with status := TaskStatusCore.EmergencyReturned },
              lamports_to_client := task_account_lamports,
              decrement_agent_claimed_count := false
            })
        | TaskStatusCore.Disputed =>
          ok (core.result.Result.Ok
            {
              next_task :=
                { task with status := TaskStatusCore.EmergencyReturned },
              lamports_to_client := task_account_lamports,
              decrement_agent_claimed_count := false
            })
        | TaskStatusCore.Resolved =>
          ok (core.result.Result.Ok
            {
              next_task :=
                { task with status := TaskStatusCore.EmergencyReturned },
              lamports_to_client := task_account_lamports,
              decrement_agent_claimed_count := false
            })
        | TaskStatusCore.Approved =>
          ok (core.result.Result.Ok
            {
              next_task :=
                { task with status := TaskStatusCore.EmergencyReturned },
              lamports_to_client := task_account_lamports,
              decrement_agent_claimed_count := false
            })
        | TaskStatusCore.Expired =>
          ok (core.result.Result.Ok
            {
              next_task :=
                { task with status := TaskStatusCore.EmergencyReturned },
              lamports_to_client := task_account_lamports,
              decrement_agent_claimed_count := false
            })
        | TaskStatusCore.EmergencyReturned =>
          ok (core.result.Result.Ok
            {
              next_task := task,
              lamports_to_client := task_account_lamports,
              decrement_agent_claimed_count := false
            })
      else ok (core.result.Result.Err CoreError.NotTaskClient)
    else ok (core.result.Result.Err CoreError.InvalidTaskState)
  else ok (core.result.Result.Err CoreError.NotAuthority)

/-- [shillbot_core::plan_close_agent_state]:
    Source: 'crates/shillbot-core/src/lib.rs', lines 1798:0-1813:1
    Visibility: public -/
def plan_close_agent_state
  (agent : CoreAgentState) (caller_is_agent : Bool) (now : Std.I64) :
  Result (core.result.Result Unit CoreError)
  := do
  if caller_is_agent
  then
    if agent.claimed_count != 0#u8
    then ok (core.result.Result.Err CoreError.AgentStateHasActiveClaims)
    else
      if agent.total_challenges_lost != 0#u64
      then ok (core.result.Result.Err CoreError.InvalidTaskState)
      else validate_strike_cooldown agent.last_strike_at now
  else ok (core.result.Result.Err CoreError.NotTaskAgent)

/-- [shillbot_core::plan_create_session]:
    Source: 'crates/shillbot-core/src/lib.rs', lines 1816:0-1838:1
    Visibility: public -/
def plan_create_session
  (allowed_instructions : Std.U8) (duration_seconds : Std.I64)
  (is_self_delegation : Bool) (now : Std.I64) :
  Result (core.result.Result CoreSessionState CoreError)
  := do
  if allowed_instructions = 0#u8
  then ok (core.result.Result.Err CoreError.InvalidSessionDelegate)
  else
    if allowed_instructions > SESSION_DEFINED_BITS
    then ok (core.result.Result.Err CoreError.InvalidSessionDelegate)
    else
      if duration_seconds <= 0#i64
      then ok (core.result.Result.Err CoreError.InvalidParameter)
      else
        if is_self_delegation
        then ok (core.result.Result.Err CoreError.InvalidSessionDelegate)
        else
          let o ← lift (I64.checked_add now duration_seconds)
          let r ← core.option.Option.ok_or o CoreError.ArithmeticOverflow
          let cf ← core.result.Result.Insts.CoreOpsTry.branch r
          match cf with
          | core.ops.control_flow.ControlFlow.Continue val =>
            ok (core.result.Result.Ok
              { allowed_instructions, expires_at := val })
          | core.ops.control_flow.ControlFlow.Break residual =>
            core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
              CoreSessionState (core.convert.FromSame CoreError) residual

end shillbot_core

namespace extension_credit_core

/-- [extension_credit_core::MIN_ADVANCE_LAMPORTS]
    Source: 'crates/extension-credit-core/src/lib.rs', lines 17:0-17:48
    Visibility: public -/
@[global_simps, irreducible] def MIN_ADVANCE_LAMPORTS : Std.U64 := 1000000#u64

/-- [extension_credit_core::AdvanceStatusCore]
    Source: 'crates/extension-credit-core/src/lib.rs', lines 31:0-36:1
    Visibility: public -/
@[discriminant u8]
inductive AdvanceStatusCore where
| Active : AdvanceStatusCore
| Recouped : AdvanceStatusCore
| Defaulted : AdvanceStatusCore
| Closed : AdvanceStatusCore

/-- [extension_credit_core::CoreAdvanceState]
    Source: 'crates/extension-credit-core/src/lib.rs', lines 40:0-45:1
    Visibility: public -/
structure CoreAdvanceState where
  status : AdvanceStatusCore
  principal_lamports : Std.U64
  recouped_lamports : Std.U64
  opened_at : Std.I64

/-- [extension_credit_core::ExtensionCreditCoreError]
    Source: 'crates/extension-credit-core/src/lib.rs', lines 50:0-65:1
    Visibility: public -/
@[discriminant u8]
inductive ExtensionCreditCoreError where
| AdvanceTooLow : ExtensionCreditCoreError
| SelfAdvance : ExtensionCreditCoreError
| NotBacker : ExtensionCreditCoreError
| InvalidBacker : ExtensionCreditCoreError
| InvalidRecipient : ExtensionCreditCoreError
| NotFullyRecouped : ExtensionCreditCoreError
| AlreadyFullyRecouped : ExtensionCreditCoreError
| VaultNotDrained : ExtensionCreditCoreError
| ArithmeticOverflow : ExtensionCreditCoreError
| InvalidLamportSource : ExtensionCreditCoreError
| MissingActiveExtension : ExtensionCreditCoreError
| ExtensionUnbonding : ExtensionCreditCoreError
| InsufficientExtensionBond : ExtensionCreditCoreError
| AdvanceAlreadyActive : ExtensionCreditCoreError

/-- [extension_credit_core::OpenAdvanceFlows]
    Source: 'crates/extension-credit-core/src/lib.rs', lines 72:0-76:1
    Visibility: public -/
structure OpenAdvanceFlows where
  pre_existing_to_recipient : Std.U64
  backer_to_recipient : Std.U64
  backer_to_advance_rent : Std.U64

/-- [extension_credit_core::OpenAdvancePlan]
    Source: 'crates/extension-credit-core/src/lib.rs', lines 80:0-83:1
    Visibility: public -/
structure OpenAdvancePlan where
  flows : OpenAdvanceFlows
  next_state : CoreAdvanceState

/-- [extension_credit_core::RecoupPlan]
    Source: 'crates/extension-credit-core/src/lib.rs', lines 87:0-93:1
    Visibility: public -/
structure RecoupPlan where
  to_backer : Std.U64
  to_recipient : Std.U64
  new_recouped : Std.U64
  remaining_balance : Std.U64
  next_state : CoreAdvanceState

/-- [extension_credit_core::MarkDefaultPlan]
    Source: 'crates/extension-credit-core/src/lib.rs', lines 97:0-104:1
    Visibility: public -/
structure MarkDefaultPlan where
  to_backer : Std.U64
  to_recipient : Std.U64
  new_recouped : Std.U64
  remaining_balance : Std.U64
  rent_to_backer : Std.U64
  next_state : CoreAdvanceState

/-- [extension_credit_core::CloseAdvancePlan]
    Source: 'crates/extension-credit-core/src/lib.rs', lines 108:0-111:1
    Visibility: public -/
structure CloseAdvancePlan where
  rent_to_backer : Std.U64
  next_state : CoreAdvanceState

/-- [extension_credit_core::SweepClosedPlan]
    Source: 'crates/extension-credit-core/src/lib.rs', lines 115:0-118:1
    Visibility: public -/
structure SweepClosedPlan where
  to_recipient : Std.U64
  remaining_balance : Std.U64

/-- [extension_credit_core::advance_state_from_live]:
    Source: 'crates/extension-credit-core/src/lib.rs', lines 124:0-140:1
    Visibility: public -/
def advance_state_from_live
  (principal_lamports : Std.U64) (recouped_lamports : Std.U64)
  (opened_at : Std.I64) :
  Result CoreAdvanceState
  := do
  if recouped_lamports = principal_lamports
  then
    ok
      {
        status := AdvanceStatusCore.Recouped,
        principal_lamports,
        recouped_lamports,
        opened_at
      }
  else
    ok
      {
        status := AdvanceStatusCore.Active,
        principal_lamports,
        recouped_lamports,
        opened_at
      }

/-- [extension_credit_core::outstanding_lamports]:
    Source: 'crates/extension-credit-core/src/lib.rs', lines 143:0-148:1
    Visibility: public -/
def outstanding_lamports
  (state : CoreAdvanceState) :
  Result (core.result.Result Std.U64 ExtensionCreditCoreError)
  := do
  let o ←
    lift (U64.checked_sub state.principal_lamports state.recouped_lamports)
  core.option.Option.ok_or o ExtensionCreditCoreError.ArithmeticOverflow

/-- [extension_credit_core::validate_backing_extension]:
    Source: 'crates/extension-credit-core/src/lib.rs', lines 151:0-168:1
    Visibility: public -/
def validate_backing_extension
  (extender_matches_backer : Bool) (recipient_matches : Bool)
  (is_unbonding : Bool) (bond_lamports : Std.U64) (min_bond_lamports : Std.U64)
  :
  Result (core.result.Result Unit ExtensionCreditCoreError)
  := do
  if extender_matches_backer
  then
    if recipient_matches
    then
      if is_unbonding
      then
        ok (core.result.Result.Err ExtensionCreditCoreError.ExtensionUnbonding)
      else
        if bond_lamports < min_bond_lamports
        then
          ok (core.result.Result.Err
            ExtensionCreditCoreError.InsufficientExtensionBond)
        else ok (core.result.Result.Ok ())
    else
      ok (core.result.Result.Err
        ExtensionCreditCoreError.MissingActiveExtension)
  else
    ok (core.result.Result.Err ExtensionCreditCoreError.MissingActiveExtension)

/-- [extension_credit_core::plan_open_advance_flows]:
    Source: 'crates/extension-credit-core/src/lib.rs', lines 174:0-184:1
    Visibility: public -/
def plan_open_advance_flows
  (pre_existing : Std.U64) (advance_lamports : Std.U64) (rent_floor : Std.U64)
  :
  Result OpenAdvanceFlows
  := do
  ok
    {
      pre_existing_to_recipient := pre_existing,
      backer_to_recipient := advance_lamports,
      backer_to_advance_rent := rent_floor
    }

/-- [extension_credit_core::plan_open_advance]:
    Source: 'crates/extension-credit-core/src/lib.rs', lines 188:0-225:1
    Visibility: public -/
def plan_open_advance
  (advance_lamports : Std.U64) (pre_existing_lamports : Std.U64)
  (rent_floor : Std.U64) (is_self_advance : Bool)
  (advance_is_uninitialized : Bool) (extender_matches_backer : Bool)
  (recipient_matches : Bool) (is_unbonding : Bool) (bond_lamports : Std.U64)
  (min_bond_lamports : Std.U64) (now : Std.I64) :
  Result (core.result.Result OpenAdvancePlan ExtensionCreditCoreError)
  := do
  if advance_lamports < MIN_ADVANCE_LAMPORTS
  then ok (core.result.Result.Err ExtensionCreditCoreError.AdvanceTooLow)
  else
    if is_self_advance
    then ok (core.result.Result.Err ExtensionCreditCoreError.SelfAdvance)
    else
      let r ←
        validate_backing_extension extender_matches_backer recipient_matches
          is_unbonding bond_lamports min_bond_lamports
      let cf ← core.result.Result.Insts.CoreOpsTry.branch r
      match cf with
      | core.ops.control_flow.ControlFlow.Continue _ =>
        if advance_is_uninitialized
        then
          let flows ←
            plan_open_advance_flows pre_existing_lamports advance_lamports
              rent_floor
          ok (core.result.Result.Ok
            {
              flows,
              next_state :=
                {
                  status := AdvanceStatusCore.Active,
                  principal_lamports := advance_lamports,
                  recouped_lamports := 0#u64,
                  opened_at := now
                }
            })
        else
          ok (core.result.Result.Err
            ExtensionCreditCoreError.AdvanceAlreadyActive)
      | core.ops.control_flow.ControlFlow.Break residual =>
        core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
          OpenAdvancePlan (core.convert.FromSame ExtensionCreditCoreError)
          residual

/-- [extension_credit_core::plan_recoup]:
    Source: 'crates/extension-credit-core/src/lib.rs', lines 235:0-284:1
    Visibility: public -/
def plan_recoup
  (state : CoreAdvanceState) (vault_balance : Std.U64) (rent_floor : Std.U64) :
  Result (core.result.Result RecoupPlan ExtensionCreditCoreError)
  := do
  match state.status with
  | AdvanceStatusCore.Active =>
    let available ←
      lift (core.num.U64.saturating_sub vault_balance rent_floor)
    let r ← outstanding_lamports state
    let cf ← core.result.Result.Insts.CoreOpsTry.branch r
    match cf with
    | core.ops.control_flow.ControlFlow.Continue val =>
      let to_backer ← if available < val
                        then ok available
                        else ok val
      let o ← lift (U64.checked_sub available to_backer)
      let r1 ←
        core.option.Option.ok_or o ExtensionCreditCoreError.ArithmeticOverflow
      let cf1 ← core.result.Result.Insts.CoreOpsTry.branch r1
      match cf1 with
      | core.ops.control_flow.ControlFlow.Continue val1 =>
        let o1 ← lift (U64.checked_add state.recouped_lamports to_backer)
        let r2 ←
          core.option.Option.ok_or o1
            ExtensionCreditCoreError.ArithmeticOverflow
        let cf2 ← core.result.Result.Insts.CoreOpsTry.branch r2
        match cf2 with
        | core.ops.control_flow.ControlFlow.Continue val2 =>
          let o2 ← lift (U64.checked_sub vault_balance to_backer)
          let r3 ←
            core.option.Option.ok_or o2
              ExtensionCreditCoreError.ArithmeticOverflow
          let cf3 ← core.result.Result.Insts.CoreOpsTry.branch r3
          match cf3 with
          | core.ops.control_flow.ControlFlow.Continue val3 =>
            let o3 ← lift (U64.checked_sub val3 val1)
            let r4 ←
              core.option.Option.ok_or o3
                ExtensionCreditCoreError.ArithmeticOverflow
            let cf4 ← core.result.Result.Insts.CoreOpsTry.branch r4
            match cf4 with
            | core.ops.control_flow.ControlFlow.Continue val4 =>
              if val2 = state.principal_lamports
              then
                ok (core.result.Result.Ok
                  {
                    to_backer,
                    to_recipient := val1,
                    new_recouped := val2,
                    remaining_balance := val4,
                    next_state :=
                      {
                        state
                          with
                          status := AdvanceStatusCore.Recouped,
                          recouped_lamports := val2
                      }
                  })
              else
                ok (core.result.Result.Ok
                  {
                    to_backer,
                    to_recipient := val1,
                    new_recouped := val2,
                    remaining_balance := val4,
                    next_state := { state with recouped_lamports := val2 }
                  })
            | core.ops.control_flow.ControlFlow.Break residual =>
              core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                RecoupPlan (core.convert.FromSame ExtensionCreditCoreError)
                residual
          | core.ops.control_flow.ControlFlow.Break residual =>
            core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
              RecoupPlan (core.convert.FromSame ExtensionCreditCoreError)
              residual
        | core.ops.control_flow.ControlFlow.Break residual =>
          core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
            RecoupPlan (core.convert.FromSame ExtensionCreditCoreError)
            residual
      | core.ops.control_flow.ControlFlow.Break residual =>
        core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
          RecoupPlan (core.convert.FromSame ExtensionCreditCoreError) residual
    | core.ops.control_flow.ControlFlow.Break residual =>
      core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
        RecoupPlan (core.convert.FromSame ExtensionCreditCoreError) residual
  | AdvanceStatusCore.Recouped =>
    let available ←
      lift (core.num.U64.saturating_sub vault_balance rent_floor)
    let r ← outstanding_lamports state
    let cf ← core.result.Result.Insts.CoreOpsTry.branch r
    match cf with
    | core.ops.control_flow.ControlFlow.Continue val =>
      let to_backer ← if available < val
                        then ok available
                        else ok val
      let o ← lift (U64.checked_sub available to_backer)
      let r1 ←
        core.option.Option.ok_or o ExtensionCreditCoreError.ArithmeticOverflow
      let cf1 ← core.result.Result.Insts.CoreOpsTry.branch r1
      match cf1 with
      | core.ops.control_flow.ControlFlow.Continue val1 =>
        let o1 ← lift (U64.checked_add state.recouped_lamports to_backer)
        let r2 ←
          core.option.Option.ok_or o1
            ExtensionCreditCoreError.ArithmeticOverflow
        let cf2 ← core.result.Result.Insts.CoreOpsTry.branch r2
        match cf2 with
        | core.ops.control_flow.ControlFlow.Continue val2 =>
          let o2 ← lift (U64.checked_sub vault_balance to_backer)
          let r3 ←
            core.option.Option.ok_or o2
              ExtensionCreditCoreError.ArithmeticOverflow
          let cf3 ← core.result.Result.Insts.CoreOpsTry.branch r3
          match cf3 with
          | core.ops.control_flow.ControlFlow.Continue val3 =>
            let o3 ← lift (U64.checked_sub val3 val1)
            let r4 ←
              core.option.Option.ok_or o3
                ExtensionCreditCoreError.ArithmeticOverflow
            let cf4 ← core.result.Result.Insts.CoreOpsTry.branch r4
            match cf4 with
            | core.ops.control_flow.ControlFlow.Continue val4 =>
              if val2 = state.principal_lamports
              then
                ok (core.result.Result.Ok
                  {
                    to_backer,
                    to_recipient := val1,
                    new_recouped := val2,
                    remaining_balance := val4,
                    next_state := { state with recouped_lamports := val2 }
                  })
              else
                ok (core.result.Result.Ok
                  {
                    to_backer,
                    to_recipient := val1,
                    new_recouped := val2,
                    remaining_balance := val4,
                    next_state :=
                      {
                        state
                          with
                          status := AdvanceStatusCore.Active,
                          recouped_lamports := val2
                      }
                  })
            | core.ops.control_flow.ControlFlow.Break residual =>
              core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                RecoupPlan (core.convert.FromSame ExtensionCreditCoreError)
                residual
          | core.ops.control_flow.ControlFlow.Break residual =>
            core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
              RecoupPlan (core.convert.FromSame ExtensionCreditCoreError)
              residual
        | core.ops.control_flow.ControlFlow.Break residual =>
          core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
            RecoupPlan (core.convert.FromSame ExtensionCreditCoreError)
            residual
      | core.ops.control_flow.ControlFlow.Break residual =>
        core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
          RecoupPlan (core.convert.FromSame ExtensionCreditCoreError) residual
    | core.ops.control_flow.ControlFlow.Break residual =>
      core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
        RecoupPlan (core.convert.FromSame ExtensionCreditCoreError) residual
  | AdvanceStatusCore.Defaulted =>
    ok (core.result.Result.Err ExtensionCreditCoreError.InvalidLamportSource)
  | AdvanceStatusCore.Closed =>
    ok (core.result.Result.Err ExtensionCreditCoreError.InvalidLamportSource)

/-- [extension_credit_core::plan_mark_default]:
    Source: 'crates/extension-credit-core/src/lib.rs', lines 292:0-348:1
    Visibility: public -/
def plan_mark_default
  (state : CoreAdvanceState) (vault_balance : Std.U64) (rent_floor : Std.U64)
  (caller_is_backer : Bool) (recipient_matches : Bool) :
  Result (core.result.Result MarkDefaultPlan ExtensionCreditCoreError)
  := do
  if caller_is_backer
  then
    if recipient_matches
    then
      match state.status with
      | AdvanceStatusCore.Active =>
        let r ← outstanding_lamports state
        let cf ← core.result.Result.Insts.CoreOpsTry.branch r
        match cf with
        | core.ops.control_flow.ControlFlow.Continue val =>
          if val = 0#u64
          then
            ok (core.result.Result.Err
              ExtensionCreditCoreError.AlreadyFullyRecouped)
          else
            let available ←
              lift (core.num.U64.saturating_sub vault_balance rent_floor)
            let to_backer ← if available < val
                              then ok available
                              else ok val
            let o ← lift (U64.checked_sub available to_backer)
            let r1 ←
              core.option.Option.ok_or o
                ExtensionCreditCoreError.ArithmeticOverflow
            let cf1 ← core.result.Result.Insts.CoreOpsTry.branch r1
            match cf1 with
            | core.ops.control_flow.ControlFlow.Continue val1 =>
              let o1 ←
                lift (U64.checked_add state.recouped_lamports to_backer)
              let r2 ←
                core.option.Option.ok_or o1
                  ExtensionCreditCoreError.ArithmeticOverflow
              let cf2 ← core.result.Result.Insts.CoreOpsTry.branch r2
              match cf2 with
              | core.ops.control_flow.ControlFlow.Continue val2 =>
                let o2 ← lift (U64.checked_sub vault_balance to_backer)
                let r3 ←
                  core.option.Option.ok_or o2
                    ExtensionCreditCoreError.ArithmeticOverflow
                let cf3 ← core.result.Result.Insts.CoreOpsTry.branch r3
                match cf3 with
                | core.ops.control_flow.ControlFlow.Continue val3 =>
                  let o3 ← lift (U64.checked_sub val3 val1)
                  let r4 ←
                    core.option.Option.ok_or o3
                      ExtensionCreditCoreError.ArithmeticOverflow
                  let cf4 ← core.result.Result.Insts.CoreOpsTry.branch r4
                  match cf4 with
                  | core.ops.control_flow.ControlFlow.Continue val4 =>
                    ok (core.result.Result.Ok
                      {
                        to_backer,
                        to_recipient := val1,
                        new_recouped := val2,
                        remaining_balance := val4,
                        rent_to_backer := val4,
                        next_state :=
                          {
                            state
                              with
                              status := AdvanceStatusCore.Defaulted,
                              recouped_lamports := val2
                          }
                      })
                  | core.ops.control_flow.ControlFlow.Break residual =>
                    core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                      MarkDefaultPlan (core.convert.FromSame
                      ExtensionCreditCoreError) residual
                | core.ops.control_flow.ControlFlow.Break residual =>
                  core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                    MarkDefaultPlan (core.convert.FromSame
                    ExtensionCreditCoreError) residual
              | core.ops.control_flow.ControlFlow.Break residual =>
                core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                  MarkDefaultPlan (core.convert.FromSame
                  ExtensionCreditCoreError) residual
            | core.ops.control_flow.ControlFlow.Break residual =>
              core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                MarkDefaultPlan (core.convert.FromSame
                ExtensionCreditCoreError) residual
        | core.ops.control_flow.ControlFlow.Break residual =>
          core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
            MarkDefaultPlan (core.convert.FromSame ExtensionCreditCoreError)
            residual
      | AdvanceStatusCore.Recouped =>
        let r ← outstanding_lamports state
        let cf ← core.result.Result.Insts.CoreOpsTry.branch r
        match cf with
        | core.ops.control_flow.ControlFlow.Continue val =>
          if val = 0#u64
          then
            ok (core.result.Result.Err
              ExtensionCreditCoreError.AlreadyFullyRecouped)
          else
            let available ←
              lift (core.num.U64.saturating_sub vault_balance rent_floor)
            let to_backer ← if available < val
                              then ok available
                              else ok val
            let o ← lift (U64.checked_sub available to_backer)
            let r1 ←
              core.option.Option.ok_or o
                ExtensionCreditCoreError.ArithmeticOverflow
            let cf1 ← core.result.Result.Insts.CoreOpsTry.branch r1
            match cf1 with
            | core.ops.control_flow.ControlFlow.Continue val1 =>
              let o1 ←
                lift (U64.checked_add state.recouped_lamports to_backer)
              let r2 ←
                core.option.Option.ok_or o1
                  ExtensionCreditCoreError.ArithmeticOverflow
              let cf2 ← core.result.Result.Insts.CoreOpsTry.branch r2
              match cf2 with
              | core.ops.control_flow.ControlFlow.Continue val2 =>
                let o2 ← lift (U64.checked_sub vault_balance to_backer)
                let r3 ←
                  core.option.Option.ok_or o2
                    ExtensionCreditCoreError.ArithmeticOverflow
                let cf3 ← core.result.Result.Insts.CoreOpsTry.branch r3
                match cf3 with
                | core.ops.control_flow.ControlFlow.Continue val3 =>
                  let o3 ← lift (U64.checked_sub val3 val1)
                  let r4 ←
                    core.option.Option.ok_or o3
                      ExtensionCreditCoreError.ArithmeticOverflow
                  let cf4 ← core.result.Result.Insts.CoreOpsTry.branch r4
                  match cf4 with
                  | core.ops.control_flow.ControlFlow.Continue val4 =>
                    ok (core.result.Result.Ok
                      {
                        to_backer,
                        to_recipient := val1,
                        new_recouped := val2,
                        remaining_balance := val4,
                        rent_to_backer := val4,
                        next_state :=
                          {
                            state
                              with
                              status := AdvanceStatusCore.Defaulted,
                              recouped_lamports := val2
                          }
                      })
                  | core.ops.control_flow.ControlFlow.Break residual =>
                    core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                      MarkDefaultPlan (core.convert.FromSame
                      ExtensionCreditCoreError) residual
                | core.ops.control_flow.ControlFlow.Break residual =>
                  core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                    MarkDefaultPlan (core.convert.FromSame
                    ExtensionCreditCoreError) residual
              | core.ops.control_flow.ControlFlow.Break residual =>
                core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                  MarkDefaultPlan (core.convert.FromSame
                  ExtensionCreditCoreError) residual
            | core.ops.control_flow.ControlFlow.Break residual =>
              core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
                MarkDefaultPlan (core.convert.FromSame
                ExtensionCreditCoreError) residual
        | core.ops.control_flow.ControlFlow.Break residual =>
          core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
            MarkDefaultPlan (core.convert.FromSame ExtensionCreditCoreError)
            residual
      | AdvanceStatusCore.Defaulted =>
        ok (core.result.Result.Err
          ExtensionCreditCoreError.InvalidLamportSource)
      | AdvanceStatusCore.Closed =>
        ok (core.result.Result.Err
          ExtensionCreditCoreError.InvalidLamportSource)
    else ok (core.result.Result.Err ExtensionCreditCoreError.InvalidRecipient)
  else ok (core.result.Result.Err ExtensionCreditCoreError.NotBacker)

/-- [extension_credit_core::plan_close_advance]:
    Source: 'crates/extension-credit-core/src/lib.rs', lines 355:0-387:1
    Visibility: public -/
def plan_close_advance
  (state : CoreAdvanceState) (vault_balance : Std.U64) (rent_floor : Std.U64)
  (caller_is_backer : Bool) :
  Result (core.result.Result CloseAdvancePlan ExtensionCreditCoreError)
  := do
  if caller_is_backer
  then
    match state.status with
    | AdvanceStatusCore.Active =>
      let r ← outstanding_lamports state
      let cf ← core.result.Result.Insts.CoreOpsTry.branch r
      match cf with
      | core.ops.control_flow.ControlFlow.Continue val =>
        if val != 0#u64
        then
          ok (core.result.Result.Err ExtensionCreditCoreError.NotFullyRecouped)
        else
          if vault_balance > rent_floor
          then
            ok (core.result.Result.Err
              ExtensionCreditCoreError.VaultNotDrained)
          else
            ok (core.result.Result.Ok
              {
                rent_to_backer := vault_balance,
                next_state := { state with status := AdvanceStatusCore.Closed }
              })
      | core.ops.control_flow.ControlFlow.Break residual =>
        core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
          CloseAdvancePlan (core.convert.FromSame ExtensionCreditCoreError)
          residual
    | AdvanceStatusCore.Recouped =>
      let r ← outstanding_lamports state
      let cf ← core.result.Result.Insts.CoreOpsTry.branch r
      match cf with
      | core.ops.control_flow.ControlFlow.Continue val =>
        if val != 0#u64
        then
          ok (core.result.Result.Err ExtensionCreditCoreError.NotFullyRecouped)
        else
          if vault_balance > rent_floor
          then
            ok (core.result.Result.Err
              ExtensionCreditCoreError.VaultNotDrained)
          else
            ok (core.result.Result.Ok
              {
                rent_to_backer := vault_balance,
                next_state := { state with status := AdvanceStatusCore.Closed }
              })
      | core.ops.control_flow.ControlFlow.Break residual =>
        core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
          CloseAdvancePlan (core.convert.FromSame ExtensionCreditCoreError)
          residual
    | AdvanceStatusCore.Defaulted =>
      ok (core.result.Result.Err ExtensionCreditCoreError.InvalidLamportSource)
    | AdvanceStatusCore.Closed =>
      ok (core.result.Result.Err ExtensionCreditCoreError.InvalidLamportSource)
  else ok (core.result.Result.Err ExtensionCreditCoreError.NotBacker)

/-- [extension_credit_core::plan_sweep_closed_advance]:
    Source: 'crates/extension-credit-core/src/lib.rs', lines 393:0-404:1
    Visibility: public -/
def plan_sweep_closed_advance
  (pda_is_closed_system_account : Bool) (vault_balance : Std.U64) :
  Result (core.result.Result SweepClosedPlan ExtensionCreditCoreError)
  := do
  if pda_is_closed_system_account
  then
    ok (core.result.Result.Ok
      { to_recipient := vault_balance, remaining_balance := 0#u64 })
  else
    ok (core.result.Result.Err ExtensionCreditCoreError.InvalidLamportSource)

end extension_credit_core

namespace SwarmShillbotCreditSpec

structure AdvanceAccount where
  state : extension_credit_core.CoreAdvanceState
  vaultBalance : Std.U64
  rentFloor : Std.U64

structure ProtocolLedger where
  global : shillbot_core.CoreGlobalParams
  nextTaskId : Nat
  tasks : Nat → Option shillbot_core.CoreTaskState
  challenges : Nat → Option shillbot_core.CoreChallengeState
  taskDisbursements : Nat → Nat
  agents : Nat → shillbot_core.CoreAgentState
  clientRates : Nat → shillbot_core.CoreClientRateState
  nextAdvanceId : Nat
  advances : Nat → Option AdvanceAccount
  totalInflows : Nat
  totalOutflows : Nat

def fnUpdate {α : Type} (f : Nat → α) (k : Nat) (v : α) : Nat → α :=
  fun i => if i = k then v else f i

def natSumRange (f : Nat → Nat) : Nat → Nat
  | 0 => 0
  | n + 1 => natSumRange f n + f n

def isTerminalTaskStatus : shillbot_core.TaskStatusCore → Bool
  | .Finalized => true
  | .Resolved => true
  | .Expired => true
  | .EmergencyReturned => true
  | _ => false

def isClosedAdvanceStatus : extension_credit_core.AdvanceStatusCore → Bool
  | .Defaulted => true
  | .Closed => true
  | _ => false

def taskHeldLamports (t : shillbot_core.CoreTaskState) : Nat :=
  if isTerminalTaskStatus t.status then 0 else t.escrow_lamports.val

def challengeHeldLamports (c : shillbot_core.CoreChallengeState) : Nat :=
  if c.resolved then 0 else c.bond_lamports.val

def totalHeldTaskLamports (s : ProtocolLedger) : Nat :=
  natSumRange (fun id =>
    match s.tasks id with
    | some t => taskHeldLamports t
    | none => 0) s.nextTaskId

def totalHeldChallengeLamports (s : ProtocolLedger) : Nat :=
  natSumRange (fun id =>
    match s.challenges id with
    | some c => challengeHeldLamports c
    | none => 0) s.nextTaskId

def totalHeldAdvanceLamports (s : ProtocolLedger) : Nat :=
  natSumRange (fun id =>
    match s.advances id with
    | some a => a.vaultBalance.val
    | none => 0) s.nextAdvanceId

def totalHeldLamports (s : ProtocolLedger) : Nat :=
  totalHeldTaskLamports s + totalHeldChallengeLamports s + totalHeldAdvanceLamports s

/-- Route an agent payout either directly out of protocol custody (`none`) or into an existing
    extension-credit advance vault (`some advId`) with checked `u64` addition. -/
def RouteAgentPayout
    (nextAdvanceId : Nat)
    (advances : Nat → Option AdvanceAccount)
    (routeTarget : Option Nat)
    (amount : Std.U64)
    (advances' : Nat → Option AdvanceAccount)
    (directOutflow : Nat) : Prop :=
  match routeTarget with
  | none =>
      advances' = advances ∧ directOutflow = amount.val
  | some advId =>
      ∃ adv newBal,
        advId < nextAdvanceId ∧
        advances advId = some adv ∧
        U64.checked_add adv.vaultBalance amount = some newBal ∧
        advances' = fnUpdate advances advId (some { adv with vaultBalance := newBal }) ∧
        directOutflow = 0

inductive ProtocolAction where
  | createTask
      (clientId : Nat) (platform : Std.U8) (contentHashNonzero : Bool)
      (deadline submitMargin claimBuffer : Std.I64) (escrowLamports : Std.U64)
      (attestationDelayOverride challengeWindowOverride verificationTimeoutOverride : Std.U32)
      (requiresApproval : Bool) (verificationKind : Std.U8) (now : Std.I64)
  | claim
      (taskId agentId : Nat) (now : Std.I64) (bundleSatisfied : Bool)
  | setPayoutTo
      (taskId : Nat) (callerIsAgent targetIsValid : Bool) (routeKind : Std.U8)
  | submit
      (taskId agentId : Nat) (contentIdLen : Std.U64)
      (callerIsAgent agentStateMatches : Bool) (now : Std.I64)
  | approve
      (taskId : Nat) (callerIsClient : Bool)
  | verifyOracle
      (taskId : Nat) (compositeScore : Std.U64)
      (verificationHashNonzero oracleAuthorizedAndSigned : Bool) (now : Std.I64)
  | verifyAttested
      (taskId : Nat) (score : Std.U64)
      (verificationHashNonzero attesterIsOracleAuthority attesterIsTaskAgent : Bool) (now : Std.I64)
  | atomicM2Verify
      (taskId agentId : Nat) (contentIdLen score : Std.U64)
      (verificationHashNonzero attesterIsOracleAuthority attesterIsTaskAgent : Bool) (now : Std.I64)
  | finalize
      (taskId : Nat) (now : Std.I64) (payoutRecipientValid : Bool) (routeTarget : Option Nat)
  | challenge
      (taskId : Nat) (isClientChallenge : Bool) (now : Std.I64)
  | resolveChallenge
      (taskId : Nat) (challengerWon callerIsAuthority payoutRecipientValid : Bool)
      (now : Std.I64) (routeTarget : Option Nat)
  | resolveChallengeDefault
      (taskId : Nat) (payoutRecipientValid : Bool) (now : Std.I64) (routeTarget : Option Nat)
  | expire
      (taskId : Nat) (now : Std.I64)
  | emergencyReturn
      (taskId : Nat) (callerIsAuthority clientMatches : Bool)
  | openAdvance
      (advanceLamports preExistingLamports rentFloor : Std.U64)
      (isSelfAdvance extenderMatchesBacker recipientMatches isUnbonding : Bool)
      (bondLamports minBondLamports : Std.U64) (now : Std.I64)
  | recoup
      (advanceId : Nat)
  | markDefault
      (advanceId : Nat) (callerIsBacker recipientMatches : Bool)
  | closeAdvance
      (advanceId : Nat) (callerIsBacker : Bool)
  | sweepClosedAdvance
      (advanceId : Nat)

inductive ProtocolStep : ProtocolLedger → ProtocolAction → ProtocolLedger → Prop where
  | createTask
      (s : ProtocolLedger) (clientId : Nat) (platform : Std.U8) (contentHashNonzero : Bool)
      (deadline submitMargin claimBuffer : Std.I64) (escrowLamports : Std.U64)
      (attestationDelayOverride challengeWindowOverride verificationTimeoutOverride : Std.U32)
      (requiresApproval : Bool) (verificationKind : Std.U8) (now : Std.I64)
      (plan : shillbot_core.CreateTaskPlan)
      (hplan : shillbot_core.plan_create_task
        s.global (s.clientRates clientId) platform contentHashNonzero
        deadline submitMargin claimBuffer escrowLamports
        attestationDelayOverride challengeWindowOverride verificationTimeoutOverride
        requiresApproval verificationKind now = ok (core.result.Result.Ok plan)) :
      ProtocolStep s
        (.createTask clientId platform contentHashNonzero deadline submitMargin claimBuffer
          escrowLamports attestationDelayOverride challengeWindowOverride verificationTimeoutOverride
          requiresApproval verificationKind now)
        { s with
            nextTaskId := s.nextTaskId + 1
            tasks := fnUpdate s.tasks s.nextTaskId (some plan.task)
            clientRates := fnUpdate s.clientRates clientId plan.client_rate
            totalInflows := s.totalInflows + plan.escrow_inflow.val }

  | claim
      (s : ProtocolLedger) (taskId agentId : Nat) (now : Std.I64) (bundleSatisfied : Bool)
      (t : shillbot_core.CoreTaskState) (plan : shillbot_core.ClaimPlan)
      (ht : s.tasks taskId = some t)
      (hplan : shillbot_core.plan_claim t (s.agents agentId) s.global now bundleSatisfied =
        ok (core.result.Result.Ok plan)) :
      ProtocolStep s (.claim taskId agentId now bundleSatisfied)
        { s with
            tasks := fnUpdate s.tasks taskId (some plan.next_task)
            agents := fnUpdate s.agents agentId plan.next_agent }

  | setPayoutTo
      (s : ProtocolLedger) (taskId : Nat) (callerIsAgent targetIsValid : Bool) (routeKind : Std.U8)
      (t nextTask : shillbot_core.CoreTaskState)
      (ht : s.tasks taskId = some t)
      (hplan : shillbot_core.plan_set_payout_to t callerIsAgent targetIsValid routeKind =
        ok (core.result.Result.Ok nextTask)) :
      ProtocolStep s (.setPayoutTo taskId callerIsAgent targetIsValid routeKind)
        { s with tasks := fnUpdate s.tasks taskId (some nextTask) }

  | submit
      (s : ProtocolLedger) (taskId agentId : Nat) (contentIdLen : Std.U64)
      (callerIsAgent agentStateMatches : Bool) (now : Std.I64)
      (t : shillbot_core.CoreTaskState) (plan : shillbot_core.SubmitPlan)
      (ht : s.tasks taskId = some t)
      (hplan : shillbot_core.plan_submit t (s.agents agentId) s.global contentIdLen
        callerIsAgent agentStateMatches now = ok (core.result.Result.Ok plan)) :
      ProtocolStep s (.submit taskId agentId contentIdLen callerIsAgent agentStateMatches now)
        { s with
            tasks := fnUpdate s.tasks taskId (some plan.next_task)
            agents := fnUpdate s.agents agentId plan.next_agent }

  | approve
      (s : ProtocolLedger) (taskId : Nat) (callerIsClient : Bool)
      (t nextTask : shillbot_core.CoreTaskState)
      (ht : s.tasks taskId = some t)
      (hplan : shillbot_core.plan_approve t callerIsClient = ok (core.result.Result.Ok nextTask)) :
      ProtocolStep s (.approve taskId callerIsClient)
        { s with tasks := fnUpdate s.tasks taskId (some nextTask) }

  | verifyOracle
      (s : ProtocolLedger) (taskId : Nat) (compositeScore : Std.U64)
      (verificationHashNonzero oracleAuthorizedAndSigned : Bool) (now : Std.I64)
      (t : shillbot_core.CoreTaskState) (plan : shillbot_core.VerifyPlan)
      (ht : s.tasks taskId = some t)
      (hplan : shillbot_core.plan_verify_oracle t s.global compositeScore
        verificationHashNonzero oracleAuthorizedAndSigned now =
        ok (core.result.Result.Ok plan)) :
      ProtocolStep s
        (.verifyOracle taskId compositeScore verificationHashNonzero oracleAuthorizedAndSigned now)
        { s with tasks := fnUpdate s.tasks taskId (some plan.next_task) }

  | verifyAttested
      (s : ProtocolLedger) (taskId : Nat) (score : Std.U64)
      (verificationHashNonzero attesterIsOracleAuthority attesterIsTaskAgent : Bool) (now : Std.I64)
      (t : shillbot_core.CoreTaskState) (plan : shillbot_core.VerifyPlan)
      (ht : s.tasks taskId = some t)
      (hplan : shillbot_core.plan_verify_attested t s.global score
        verificationHashNonzero attesterIsOracleAuthority attesterIsTaskAgent now =
        ok (core.result.Result.Ok plan)) :
      ProtocolStep s
        (.verifyAttested taskId score verificationHashNonzero
          attesterIsOracleAuthority attesterIsTaskAgent now)
        { s with tasks := fnUpdate s.tasks taskId (some plan.next_task) }

  | atomicM2Verify
      (s : ProtocolLedger) (taskId agentId : Nat) (contentIdLen score : Std.U64)
      (verificationHashNonzero attesterIsOracleAuthority attesterIsTaskAgent : Bool) (now : Std.I64)
      (t : shillbot_core.CoreTaskState) (plan : shillbot_core.AtomicM2VerifyPlan)
      (ht : s.tasks taskId = some t)
      (hplan : shillbot_core.plan_atomic_m2_verify t (s.agents agentId) s.global contentIdLen score
        verificationHashNonzero attesterIsOracleAuthority attesterIsTaskAgent now =
        ok (core.result.Result.Ok plan)) :
      ProtocolStep s
        (.atomicM2Verify taskId agentId contentIdLen score verificationHashNonzero
          attesterIsOracleAuthority attesterIsTaskAgent now)
        { s with
            tasks := fnUpdate s.tasks taskId (some plan.next_task)
            agents := fnUpdate s.agents agentId plan.next_agent }

  | finalize
      (s : ProtocolLedger) (taskId : Nat) (now : Std.I64) (payoutRecipientValid : Bool)
      (routeTarget : Option Nat)
      (t : shillbot_core.CoreTaskState) (plan : shillbot_core.FinalizePlan)
      (advances' : Nat → Option AdvanceAccount) (agentDirectOutflow : Nat)
      (ht : s.tasks taskId = some t)
      (hplan : shillbot_core.plan_finalize t s.global now payoutRecipientValid =
        ok (core.result.Result.Ok plan))
      (hroute : RouteAgentPayout s.nextAdvanceId s.advances routeTarget plan.to_agent
        advances' agentDirectOutflow) :
      ProtocolStep s (.finalize taskId now payoutRecipientValid routeTarget)
        { s with
            tasks := fnUpdate s.tasks taskId (some plan.next_task)
            taskDisbursements := fnUpdate s.taskDisbursements taskId (s.taskDisbursements taskId + 1)
            advances := advances'
            totalOutflows :=
              s.totalOutflows + agentDirectOutflow + plan.to_treasury.val + plan.to_client.val }

  | challenge
      (s : ProtocolLedger) (taskId : Nat) (isClientChallenge : Bool) (now : Std.I64)
      (t : shillbot_core.CoreTaskState) (plan : shillbot_core.ChallengePlan)
      (ht : s.tasks taskId = some t)
      (hnoChal : s.challenges taskId = none)
      (hplan : shillbot_core.plan_challenge t s.global isClientChallenge now =
        ok (core.result.Result.Ok plan)) :
      ProtocolStep s (.challenge taskId isClientChallenge now)
        { s with
            tasks := fnUpdate s.tasks taskId (some plan.next_task)
            challenges := fnUpdate s.challenges taskId (some plan.challenge)
            totalInflows := s.totalInflows + plan.bond_inflow.val }

  | resolveChallenge
      (s : ProtocolLedger) (taskId : Nat)
      (challengerWon callerIsAuthority payoutRecipientValid : Bool) (now : Std.I64)
      (routeTarget : Option Nat)
      (t : shillbot_core.CoreTaskState) (c : shillbot_core.CoreChallengeState)
      (plan : shillbot_core.ResolveChallengePlan)
      (advances' : Nat → Option AdvanceAccount) (agentDirectOutflow : Nat)
      (ht : s.tasks taskId = some t)
      (hc : s.challenges taskId = some c)
      (hplan : shillbot_core.plan_resolve_challenge t c s.global challengerWon callerIsAuthority
        true payoutRecipientValid now = ok (core.result.Result.Ok plan))
      (hroute : RouteAgentPayout s.nextAdvanceId s.advances routeTarget plan.escrow_to_agent
        advances' agentDirectOutflow) :
      ProtocolStep s
        (.resolveChallenge taskId challengerWon callerIsAuthority payoutRecipientValid now routeTarget)
        { s with
            tasks := fnUpdate s.tasks taskId (some plan.next_task)
            challenges := fnUpdate s.challenges taskId (some plan.next_challenge)
            taskDisbursements := fnUpdate s.taskDisbursements taskId (s.taskDisbursements taskId + 1)
            advances := advances'
            totalOutflows :=
              s.totalOutflows + agentDirectOutflow + plan.escrow_to_treasury.val +
                plan.escrow_to_client.val + plan.bond_to_agent.val +
                plan.bond_to_treasury.val + plan.bond_to_challenger.val }

  | resolveChallengeDefault
      (s : ProtocolLedger) (taskId : Nat) (payoutRecipientValid : Bool) (now : Std.I64)
      (routeTarget : Option Nat)
      (t : shillbot_core.CoreTaskState) (c : shillbot_core.CoreChallengeState)
      (plan : shillbot_core.ResolveChallengePlan)
      (advances' : Nat → Option AdvanceAccount) (agentDirectOutflow : Nat)
      (ht : s.tasks taskId = some t)
      (hc : s.challenges taskId = some c)
      (hplan : shillbot_core.plan_resolve_challenge_default t c s.global true
        payoutRecipientValid now = ok (core.result.Result.Ok plan))
      (hroute : RouteAgentPayout s.nextAdvanceId s.advances routeTarget plan.escrow_to_agent
        advances' agentDirectOutflow) :
      ProtocolStep s (.resolveChallengeDefault taskId payoutRecipientValid now routeTarget)
        { s with
            tasks := fnUpdate s.tasks taskId (some plan.next_task)
            challenges := fnUpdate s.challenges taskId (some plan.next_challenge)
            taskDisbursements := fnUpdate s.taskDisbursements taskId (s.taskDisbursements taskId + 1)
            advances := advances'
            totalOutflows :=
              s.totalOutflows + agentDirectOutflow + plan.escrow_to_treasury.val +
                plan.escrow_to_client.val + plan.bond_to_agent.val +
                plan.bond_to_treasury.val + plan.bond_to_challenger.val }

  | expire
      (s : ProtocolLedger) (taskId : Nat) (now : Std.I64)
      (t : shillbot_core.CoreTaskState) (plan : shillbot_core.ExpirePlan)
      (ht : s.tasks taskId = some t)
      (hplan : shillbot_core.plan_expire t s.global now = ok (core.result.Result.Ok plan)) :
      ProtocolStep s (.expire taskId now)
        { s with
            tasks := fnUpdate s.tasks taskId (some plan.next_task)
            taskDisbursements := fnUpdate s.taskDisbursements taskId (s.taskDisbursements taskId + 1)
            totalOutflows := s.totalOutflows + plan.escrow_to_client.val }

  | emergencyReturn
      (s : ProtocolLedger) (taskId : Nat) (callerIsAuthority clientMatches : Bool)
      (t : shillbot_core.CoreTaskState) (plan : shillbot_core.EmergencyReturnPlan)
      (ht : s.tasks taskId = some t)
      (hplan : shillbot_core.plan_emergency_return t callerIsAuthority clientMatches t.escrow_lamports =
        ok (core.result.Result.Ok plan)) :
      ProtocolStep s (.emergencyReturn taskId callerIsAuthority clientMatches)
        { s with
            tasks := fnUpdate s.tasks taskId (some plan.next_task)
            taskDisbursements := fnUpdate s.taskDisbursements taskId (s.taskDisbursements taskId + 1)
            totalOutflows := s.totalOutflows + plan.lamports_to_client.val }

  | openAdvance
      (s : ProtocolLedger)
      (advanceLamports preExistingLamports rentFloor : Std.U64)
      (isSelfAdvance extenderMatchesBacker recipientMatches isUnbonding : Bool)
      (bondLamports minBondLamports : Std.U64) (now : Std.I64)
      (plan : extension_credit_core.OpenAdvancePlan)
      (hplan : extension_credit_core.plan_open_advance
        advanceLamports preExistingLamports rentFloor isSelfAdvance true
        extenderMatchesBacker recipientMatches isUnbonding bondLamports minBondLamports now =
        ok (core.result.Result.Ok plan)) :
      ProtocolStep s
        (.openAdvance advanceLamports preExistingLamports rentFloor isSelfAdvance
          extenderMatchesBacker recipientMatches isUnbonding bondLamports minBondLamports now)
        { s with
            nextAdvanceId := s.nextAdvanceId + 1
            advances := fnUpdate s.advances s.nextAdvanceId
              (some { state := plan.next_state
                      vaultBalance := plan.flows.backer_to_advance_rent
                      rentFloor := rentFloor })
            totalInflows :=
              s.totalInflows + plan.flows.pre_existing_to_recipient.val +
                plan.flows.backer_to_recipient.val + plan.flows.backer_to_advance_rent.val
            totalOutflows :=
              s.totalOutflows + plan.flows.pre_existing_to_recipient.val +
                plan.flows.backer_to_recipient.val }

  | recoup
      (s : ProtocolLedger) (advanceId : Nat)
      (adv : AdvanceAccount) (plan : extension_credit_core.RecoupPlan)
      (ha : s.advances advanceId = some adv)
      (hplan : extension_credit_core.plan_recoup adv.state adv.vaultBalance adv.rentFloor =
        ok (core.result.Result.Ok plan)) :
      ProtocolStep s (.recoup advanceId)
        { s with
            advances := fnUpdate s.advances advanceId
              (some { adv with state := plan.next_state, vaultBalance := plan.remaining_balance })
            totalOutflows := s.totalOutflows + plan.to_backer.val + plan.to_recipient.val }

  | markDefault
      (s : ProtocolLedger) (advanceId : Nat) (callerIsBacker recipientMatches : Bool)
      (adv : AdvanceAccount) (plan : extension_credit_core.MarkDefaultPlan)
      (ha : s.advances advanceId = some adv)
      (hplan : extension_credit_core.plan_mark_default
        adv.state adv.vaultBalance adv.rentFloor callerIsBacker recipientMatches =
        ok (core.result.Result.Ok plan)) :
      ProtocolStep s (.markDefault advanceId callerIsBacker recipientMatches)
        { s with
            advances := fnUpdate s.advances advanceId
              (some { adv with state := plan.next_state, vaultBalance := 0#u64 })
            totalOutflows :=
              s.totalOutflows + plan.to_backer.val + plan.to_recipient.val + plan.rent_to_backer.val }

  | closeAdvance
      (s : ProtocolLedger) (advanceId : Nat) (callerIsBacker : Bool)
      (adv : AdvanceAccount) (plan : extension_credit_core.CloseAdvancePlan)
      (ha : s.advances advanceId = some adv)
      (hplan : extension_credit_core.plan_close_advance
        adv.state adv.vaultBalance adv.rentFloor callerIsBacker =
        ok (core.result.Result.Ok plan)) :
      ProtocolStep s (.closeAdvance advanceId callerIsBacker)
        { s with
            advances := fnUpdate s.advances advanceId
              (some { adv with state := plan.next_state, vaultBalance := 0#u64 })
            totalOutflows := s.totalOutflows + plan.rent_to_backer.val }

  | sweepClosedAdvance
      (s : ProtocolLedger) (advanceId : Nat)
      (adv : AdvanceAccount) (plan : extension_credit_core.SweepClosedPlan)
      (ha : s.advances advanceId = some adv)
      (hplan : extension_credit_core.plan_sweep_closed_advance
        (isClosedAdvanceStatus adv.state.status) adv.vaultBalance =
        ok (core.result.Result.Ok plan)) :
      ProtocolStep s (.sweepClosedAdvance advanceId)
        { s with
            advances := fnUpdate s.advances advanceId
              (some { adv with vaultBalance := plan.remaining_balance })
            totalOutflows := s.totalOutflows + plan.to_recipient.val }

inductive ProtocolTrace : ProtocolLedger → List ProtocolAction → ProtocolLedger → Prop where
  | nil (s : ProtocolLedger) : ProtocolTrace s [] s
  | cons {s0 s1 s2 : ProtocolLedger} {a : ProtocolAction} {rest : List ProtocolAction}
      (hstep : ProtocolStep s0 a s1)
      (htail : ProtocolTrace s1 rest s2) :
      ProtocolTrace s0 (a :: rest) s2

def ValidInitialLedger (s : ProtocolLedger) : Prop :=
  (∀ tid, tid ≥ s.nextTaskId →
    s.tasks tid = none ∧ s.challenges tid = none ∧ s.taskDisbursements tid = 0) ∧
  (∀ aid, aid ≥ s.nextAdvanceId → s.advances aid = none) ∧
  (∀ tid, s.tasks tid = none → s.challenges tid = none ∧ s.taskDisbursements tid = 0) ∧
  (∀ tid t, s.tasks tid = some t →
    (isTerminalTaskStatus t.status = false → s.taskDisbursements tid = 0) ∧
    (isTerminalTaskStatus t.status = true → s.taskDisbursements tid ≤ 1)) ∧
  (∀ tid c, s.challenges tid = some c → c.resolved = false →
    ∃ t, s.tasks tid = some t ∧ t.status = shillbot_core.TaskStatusCore.Disputed) ∧
  (∀ aid adv, s.advances aid = some adv →
    adv.state.recouped_lamports.val ≤ adv.state.principal_lamports.val) ∧
  totalHeldLamports s + s.totalOutflows = s.totalInflows

end SwarmShillbotCreditSpec

/-- Universal multi-transaction cross-program solvency, recoupment-cap, and terminal-task
    immutability invariant over the real Aeneas-extracted `shillbot_core` (36 Rust MIR functions)
    and `extension_credit_core` (9 Rust MIR functions). -/
def statementProp : Prop :=
  ∀ (s0 s1 : SwarmShillbotCreditSpec.ProtocolLedger)
    (actions : List SwarmShillbotCreditSpec.ProtocolAction),
    SwarmShillbotCreditSpec.ValidInitialLedger s0 →
    SwarmShillbotCreditSpec.ProtocolTrace s0 actions s1 →
    (SwarmShillbotCreditSpec.totalHeldLamports s1 + s1.totalOutflows = s1.totalInflows) ∧
    (∀ (aid : Nat) (adv : SwarmShillbotCreditSpec.AdvanceAccount),
      s1.advances aid = some adv →
      adv.state.recouped_lamports.val ≤ adv.state.principal_lamports.val) ∧
    (∀ (tid : Nat), s1.taskDisbursements tid ≤ 1) ∧
    (∀ (tid : Nat) (t1 : shillbot_core.CoreTaskState)
      (more : List SwarmShillbotCreditSpec.ProtocolAction)
      (s2 : SwarmShillbotCreditSpec.ProtocolLedger),
      s1.tasks tid = some t1 →
      SwarmShillbotCreditSpec.isTerminalTaskStatus t1.status = true →
      SwarmShillbotCreditSpec.ProtocolTrace s1 more s2 →
      s2.tasks tid = some t1 ∧ s2.taskDisbursements tid = s1.taskDisbursements tid)


/-!
  Machine-checked non-vacuity witness for
  `bidir-aeneas-shillbot-extension-credit-multitx-solvency.lean` (Policy v7, Lean v4.36.0 + Aeneas):
  1. Proves `ValidInitialLedger emptyLedger` (preconditions are inhabited).
  2. Constructs a real 13-step cross-program `ProtocolTrace` exercising both verbatim
     Aeneas-extracted crates (`extension_credit_core` + `shillbot_core`):
       openAdvance -> createTask #0 -> claim -> setPayoutTo -> submit -> verifyAttested
       -> finalize (routed to Active advance) -> recoup -> closeAdvance
       -> createTask #1 -> atomicM2Verify -> finalize (routed to Closed advance)
       -> sweepClosedAdvance
     and verifies ALL conclusions of `statementProp` on the resulting ledger:
     exact global lamport conservation (`totalHeldLamports + totalOutflows = totalInflows`),
     recoup upper bound (`recouped <= principal`), active/recouped `rentFloor` solvency,
     single-disbursement (`taskDisbursements <= 1`), and terminal task immutability.
  3. Verifies both `plan_resolve_challenge` payout branches (`challengerWon = false` / `true`).
  Zero `sorry`, zero `native_decide`, standard Lean axioms only.
-/
namespace NonVacuousWitnessB1

open Aeneas.Std Result SwarmShillbotCreditSpec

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

private theorem iscalar_checked_sub_eval {ty} (x y : IScalar ty) :
    core.num.checked_sub_IScalar x y =
      if IScalar.min ty ≤ x.val - y.val ∧ x.val - y.val ≤ IScalar.max ty then some ⟨x.bv - y.bv⟩ else none := by
  have hs := core.num.checked_sub_IScalar_bv_spec x y
  cases hcs : core.num.checked_sub_IScalar x y with
  | none => rw [hcs] at hs; split_ifs with h <;> [exact absurd h hs; rfl]
  | some w => rw [hcs] at hs; split_ifs with h <;> [ (cases w; simp_all) ; exact absurd ⟨hs.1, hs.2.1⟩ h ]

private theorem pbm_10 : shillbot_core.platform_bit_mask 10#u8 = ok (some 1024#u16) := rfl

local syntax "eval_b1" : tactic
local macro_rules
  | `(tactic| eval_b1) => `(tactic|
      simp only [
        pbm_10,
        shillbot_core.plan_create_task, shillbot_core.validate_create_task_inputs,
        shillbot_core.validate_platform_and_kind,
        shillbot_core.max_deadline_horizon_for_platform, shillbot_core.validate_timing_overrides,
        shillbot_core.min_attestation_delay_for_platform, shillbot_core.min_challenge_window_for_platform,
        shillbot_core.check_optional_override_bounds, shillbot_core.effective_i64_override,
        shillbot_core.plan_rate_limit, shillbot_core.rate_limit_window_expired,
        shillbot_core.plan_claim, shillbot_core.required_claim_bundle_mode,
        shillbot_core.check_bundle_requirement, shillbot_core.validate_strike_cooldown,
        shillbot_core.commit_claim_plan, shillbot_core.plan_set_payout_to,
        shillbot_core.plan_submit, shillbot_core.check_submit_content_len,
        shillbot_core.plan_verify_attested, shillbot_core.check_verify_required_status,
        shillbot_core.commit_verify_plan, shillbot_core.should_reopen_on_zero_score,
        shillbot_core.reopen_task_state, shillbot_core.compute_payout, shillbot_core.mul_div_u64,
        shillbot_core.plan_finalize,
        shillbot_core.plan_challenge, shillbot_core.compute_challenge_bond,
        shillbot_core.plan_resolve_challenge, shillbot_core.check_authority_dispute_window,
        shillbot_core.compute_bond_slash,
        shillbot_core.BPS_DENOMINATOR, shillbot_core.MAX_SCORE, shillbot_core.MIN_PROTOCOL_FEE_BPS,
        shillbot_core.MAX_PROTOCOL_FEE_BPS, shillbot_core.PLATFORM_LEAN_PROOF,
        shillbot_core.PLATFORM_ONCHAIN_ACTION, shillbot_core.VERIFICATION_KIND_ORACLE_METRICS,
        shillbot_core.VERIFICATION_KIND_DETERMINISTIC_ATTESTED, shillbot_core.PAYOUT_ROUTE_UNSET_OR_LEGACY,
        shillbot_core.MAX_CONTENT_ID_LENGTH, shillbot_core.SCORE_ZERO_COOLDOWN_SECONDS,
        shillbot_core.MIN_CHALLENGE_BOND_MULTIPLIER, shillbot_core.MAX_CHALLENGE_BOND_MULTIPLIER,
        shillbot_core.MIN_ONCHAIN_ACTION_ATTESTATION_DELAY_SECONDS,
        shillbot_core.MIN_STANDARD_ATTESTATION_DELAY_SECONDS,
        shillbot_core.MIN_ONCHAIN_ACTION_CHALLENGE_WINDOW_SECONDS,
        shillbot_core.MIN_STANDARD_CHALLENGE_WINDOW_SECONDS,
        shillbot_core.MAX_ATTESTATION_DELAY_OVERRIDE_SECONDS,
        shillbot_core.MAX_CHALLENGE_WINDOW_OVERRIDE_SECONDS,
        shillbot_core.MIN_VERIFICATION_TIMEOUT_OVERRIDE_SECONDS,
        shillbot_core.MAX_VERIFICATION_TIMEOUT_OVERRIDE_SECONDS,
        shillbot_core.MAX_ONCHAIN_ACTION_DEADLINE_HORIZON_SECONDS,
        shillbot_core.MAX_TASK_DEADLINE_HORIZON_SECONDS,
        shillbot_core.MIN_CAMPAIGN_ESCROW_LAMPORTS,
        extension_credit_core.plan_open_advance, extension_credit_core.validate_backing_extension,
        extension_credit_core.plan_open_advance_flows, extension_credit_core.MIN_ADVANCE_LAMPORTS,
        extension_credit_core.plan_recoup, extension_credit_core.outstanding_lamports,
        extension_credit_core.plan_close_advance,
        extension_credit_core.plan_sweep_closed_advance,
        core.option.Option.ok_or,
        core.result.Result.Insts.CoreOpsTry.branch,
        core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual,
        shillbot_core.core.option.Option.Insts.CoreOpsTry_traitTry.branch,
        shillbot_core.core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual,
        core.num.U64.saturating_sub, core.num.I64.saturating_add,
        U8.checked_add, U8.checked_sub, U32.checked_add,
        U64.checked_add, U64.checked_sub, U64.checked_mul, U64.checked_div,
        U128.checked_mul, U128.checked_div,
        I64.checked_add, I64.checked_sub,
        uscalar_checked_sub_eval, uscalar_checked_add_eval,
        uscalar_checked_mul_eval, uscalar_checked_div_eval,
        iscalar_checked_add_eval, iscalar_checked_sub_eval,
        UScalar.saturating_sub, IScalar.saturating_add,
        IScalar.min, IScalar.max, IScalar.cMin, IScalar.cMax,
        UScalar.cast, IScalar.cast, UScalar.cast_fromBool,
        lift] <;> simp +decide)

private abbrev testGlobal : shillbot_core.CoreGlobalParams :=
  { paused := false
    paused_platforms := 0#u16
    devnet_enabled := true
    protocol_fee_bps := 500#u16
    quality_threshold := 500000#u64
    challenge_window_seconds := 60#i64
    verification_timeout_seconds := 3600#i64
    attestation_delay_seconds := 10#i64
    staleness_window_seconds := 600#i64
    max_concurrent_claims := 3#u8
    challenge_bond_multiplier_bps := 2#u16
    bond_slash_treasury_bps := 2500#u16
    rate_limit_window_seconds := 60#i64
    max_tasks_per_rate_window := 10#u32
    dispute_resolution_window_seconds := 3600#i64 }

private abbrev emptyAgent : shillbot_core.CoreAgentState :=
  { claimed_count := 0#u8, total_completed := 0#u64, total_earned := 0#u64, total_score_sum := 0#u64, total_tasks_claimed := 0#u64, total_challenges_lost := 0#u64, last_strike_at := 0#i64 }

private abbrev emptyClientRate : shillbot_core.CoreClientRateState :=
  { is_initialized := false, window_start_ts := 0#i64, tasks_in_window := 0#u32, total_tasks_created := 0#u64 }

private def emptyLedger : ProtocolLedger :=
  { global := testGlobal, nextTaskId := 0, tasks := fun _ => none, challenges := fun _ => none, taskDisbursements := fun _ => 0, agents := fun _ => emptyAgent, clientRates := fun _ => emptyClientRate, nextAdvanceId := 0, advances := fun _ => none, totalInflows := 0, totalOutflows := 0 }

theorem witness_initial_ledger_valid : ValidInitialLedger emptyLedger := by
  refine ⟨?_, ?_, ?_, ?_, ?_, ?_, rfl⟩
  · intro tid _; exact ⟨rfl, rfl, rfl⟩
  · intro aid _; rfl
  · intro tid _; exact ⟨rfl, rfl⟩
  · intro tid t h; cases h
  · intro tid c h; cases h
  · intro aid adv h; cases h

private abbrev adv0State0 : extension_credit_core.CoreAdvanceState :=
  { status := .Active, principal_lamports := 2000000#u64, recouped_lamports := 0#u64, opened_at := 100#i64 }
private abbrev openPlan : extension_credit_core.OpenAdvancePlan :=
  { flows := { pre_existing_to_recipient := 0#u64, backer_to_recipient := 2000000#u64, backer_to_advance_rent := 1678080#u64 }, next_state := adv0State0 }
private abbrev rate1 : shillbot_core.CoreClientRateState :=
  { is_initialized := true, window_start_ts := 100#i64, tasks_in_window := 1#u32, total_tasks_created := 1#u64 }
private abbrev task0_open : shillbot_core.CoreTaskState :=
  { status := .Open, platform := 10#u8, escrow_lamports := 5000000#u64, composite_score := 0#u64, payment_amount := 0#u64, fee_amount := 0#u64, deadline := 5000#i64, submit_margin := 10#i64, claim_buffer := 20#i64, created_at := 100#i64, submitted_at := 0#i64, verified_at := 0#i64, challenge_deadline := 0#i64, attestation_delay_override := 0#u32, challenge_window_override := 0#u32, verification_timeout_override := 0#u32, requires_approval := 0#u8, verification_kind := 1#u8, payout_route_kind := 0#u8, has_payout_override := false }
private abbrev ct0 : shillbot_core.CreateTaskPlan := { task := task0_open, client_rate := rate1, escrow_inflow := 5000000#u64 }
private abbrev agent1 : shillbot_core.CoreAgentState := { emptyAgent with claimed_count := 1#u8, total_tasks_claimed := 1#u64 }
private abbrev task0_cl : shillbot_core.CoreTaskState := { task0_open with status := .Claimed }
private abbrev cl0 : shillbot_core.ClaimPlan := { next_task := task0_cl, next_agent := agent1, bundle_mode := .AtomicVerifiedM2 }
private abbrev task0_po : shillbot_core.CoreTaskState := { task0_cl with payout_route_kind := 1#u8, has_payout_override := true }
private abbrev agent2 : shillbot_core.CoreAgentState := { agent1 with claimed_count := 0#u8 }
private abbrev task0_sb : shillbot_core.CoreTaskState := { task0_po with status := .Submitted, submitted_at := 200#i64 }
private abbrev sb0 : shillbot_core.SubmitPlan := { next_task := task0_sb, next_agent := agent2 }
private abbrev task0_vr : shillbot_core.CoreTaskState :=
  { task0_sb with status := .Verified, composite_score := 1000000#u64, payment_amount := 4750000#u64, fee_amount := 250000#u64, verified_at := 250#i64, challenge_deadline := 310#i64 }
private abbrev vr0 : shillbot_core.VerifyPlan :=
  { reopened := false, payment_amount := 4750000#u64, fee_amount := 250000#u64, client_refund := 0#u64, next_task := task0_vr }
private abbrev task0_fn : shillbot_core.CoreTaskState := { task0_vr with status := .Finalized }
private abbrev fn0 : shillbot_core.FinalizePlan :=
  { next_task := task0_fn, to_agent := 4750000#u64, to_treasury := 250000#u64, to_client := 0#u64, escrow_released := 5000000#u64, should_update_agent_stats := true }
private abbrev adv0State1 : extension_credit_core.CoreAdvanceState :=
  { adv0State0 with status := .Recouped, recouped_lamports := 2000000#u64 }
private abbrev rec0 : extension_credit_core.RecoupPlan :=
  { to_backer := 2000000#u64, to_recipient := 2750000#u64, new_recouped := 2000000#u64, remaining_balance := 1678080#u64, next_state := adv0State1 }
private abbrev adv0State2 : extension_credit_core.CoreAdvanceState := { adv0State1 with status := .Closed }
private abbrev cls0 : extension_credit_core.CloseAdvancePlan := { rent_to_backer := 1678080#u64, next_state := adv0State2 }

private abbrev rate2 : shillbot_core.CoreClientRateState :=
  { is_initialized := true, window_start_ts := 410#i64, tasks_in_window := 1#u32, total_tasks_created := 2#u64 }
private abbrev task1_open : shillbot_core.CoreTaskState :=
  { task0_open with escrow_lamports := 1000000#u64, created_at := 410#i64 }
private abbrev ct1 : shillbot_core.CreateTaskPlan := { task := task1_open, client_rate := rate2, escrow_inflow := 1000000#u64 }
private abbrev agent3 : shillbot_core.CoreAgentState := { agent2 with total_tasks_claimed := 2#u64 }
private abbrev task1_vr : shillbot_core.CoreTaskState :=
  { task1_open with status := .Verified, composite_score := 1000000#u64, payment_amount := 950000#u64, fee_amount := 50000#u64, submitted_at := 420#i64, verified_at := 420#i64, challenge_deadline := 480#i64 }
private abbrev m2_1 : shillbot_core.AtomicM2VerifyPlan :=
  { payment_amount := 950000#u64, fee_amount := 50000#u64, client_refund := 0#u64, next_task := task1_vr, next_agent := agent3 }
private abbrev task1_fn : shillbot_core.CoreTaskState := { task1_vr with status := .Finalized }
private abbrev fn1 : shillbot_core.FinalizePlan :=
  { next_task := task1_fn, to_agent := 950000#u64, to_treasury := 50000#u64, to_client := 0#u64, escrow_released := 1000000#u64, should_update_agent_stats := true }
private abbrev swp0 : extension_credit_core.SweepClosedPlan := { to_recipient := 950000#u64, remaining_balance := 0#u64 }
private def task1_cl : shillbot_core.CoreTaskState := { task1_open with status := .Claimed }
private def agent2_cl : shillbot_core.CoreAgentState := { agent2 with claimed_count := 1#u8, total_tasks_claimed := 2#u64 }
private def task1_sb : shillbot_core.CoreTaskState := { task1_open with status := .Submitted, submitted_at := 420#i64 }

theorem witness_13step_cross_program_trace :
    ∃ acts sFinal,
      ValidInitialLedger emptyLedger ∧
      ProtocolTrace emptyLedger acts sFinal ∧
      totalHeldLamports sFinal + sFinal.totalOutflows = sFinal.totalInflows ∧
      (∀ aid adv, sFinal.advances aid = some adv →
        adv.state.recouped_lamports.val ≤ adv.state.principal_lamports.val) ∧
      (∀ aid adv, sFinal.advances aid = some adv →
        (adv.state.status = .Active ∨ adv.state.status = .Recouped) →
        adv.rentFloor.val ≤ adv.vaultBalance.val) ∧
      (∀ tid, sFinal.taskDisbursements tid ≤ 1) ∧
      (∀ tid t, sFinal.tasks tid = some t → isTerminalTaskStatus t.status = true →
        sFinal.challenges tid = none) := by
  have h1 : extension_credit_core.plan_open_advance 2000000#u64 0#u64 1678080#u64 false true true true false 1000000#u64 1000000#u64 100#i64 = ok (core.result.Result.Ok openPlan) := by eval_b1
  have h2 : shillbot_core.plan_create_task testGlobal emptyClientRate 10#u8 true 5000#i64 10#i64 20#i64 5000000#u64 0#u32 0#u32 0#u32 false 1#u8 100#i64 = ok (core.result.Result.Ok ct0) := by eval_b1
  have h3 : shillbot_core.plan_claim task0_open emptyAgent testGlobal 100#i64 true = ok (core.result.Result.Ok cl0) := by eval_b1
  have h4 : shillbot_core.plan_set_payout_to task0_cl true true 1#u8 = ok (core.result.Result.Ok task0_po) := by eval_b1
  have h5 : shillbot_core.plan_submit task0_po agent1 testGlobal 32#u64 true true 200#i64 = ok (core.result.Result.Ok sb0) := by eval_b1
  have h6 : shillbot_core.plan_verify_attested task0_sb testGlobal 1000000#u64 true true false 250#i64 = ok (core.result.Result.Ok vr0) := by eval_b1
  have h7 : shillbot_core.plan_finalize task0_vr testGlobal 400#i64 true = ok (core.result.Result.Ok fn0) := by eval_b1
  have h8 : extension_credit_core.plan_recoup adv0State0 6428080#u64 1678080#u64 = ok (core.result.Result.Ok rec0) := by eval_b1
  have h9 : extension_credit_core.plan_close_advance adv0State1 1678080#u64 1678080#u64 true = ok (core.result.Result.Ok cls0) := by eval_b1
  have h10 : shillbot_core.plan_create_task testGlobal rate1 10#u8 true 5000#i64 10#i64 20#i64 1000000#u64 0#u32 0#u32 0#u32 false 1#u8 410#i64 = ok (core.result.Result.Ok ct1) := by eval_b1
  have h11a : shillbot_core.plan_claim task1_open agent2 testGlobal 420#i64 true =
      ok (core.result.Result.Ok { next_task := task1_cl, next_agent := agent2_cl, bundle_mode := .AtomicVerifiedM2 }) := by
    unfold task1_cl agent2_cl; eval_b1
  have h11b : shillbot_core.plan_submit task1_cl agent2_cl testGlobal 32#u64 true true 420#i64 =
      ok (core.result.Result.Ok { next_task := task1_sb, next_agent := agent3 }) := by
    unfold task1_cl agent2_cl task1_sb; eval_b1
  have h11c : shillbot_core.plan_verify_attested task1_sb testGlobal 1000000#u64 true true false 420#i64 =
      ok (core.result.Result.Ok { reopened := false, payment_amount := 950000#u64, fee_amount := 50000#u64, client_refund := 0#u64, next_task := task1_vr }) := by
    unfold task1_sb; eval_b1
  have h11 : shillbot_core.plan_atomic_m2_verify task1_open agent2 testGlobal 32#u64 1000000#u64 true true false 420#i64 = ok (core.result.Result.Ok m2_1) := by
    have hbm : shillbot_core.required_claim_bundle_mode task1_open.platform task1_open.verification_kind task1_open.requires_approval =
        ok .AtomicVerifiedM2 := by
      unfold shillbot_core.required_claim_bundle_mode shillbot_core.VERIFICATION_KIND_DETERMINISTIC_ATTESTED
      simp +decide
    have hscore : (1000000#u64 != shillbot_core.MAX_SCORE) = false := by
      unfold shillbot_core.MAX_SCORE; decide
    unfold shillbot_core.plan_atomic_m2_verify
    rw [hbm]
    simp [hscore]
    rw [h11a]
    simp [core.result.Result.Insts.CoreOpsTry.branch]
    rw [h11b]
    simp
    rw [h11c]
    simp
  have h12 : shillbot_core.plan_finalize task1_vr testGlobal 500#i64 true = ok (core.result.Result.Ok fn1) := by eval_b1
  have h13 : extension_credit_core.plan_sweep_closed_advance true 950000#u64 = ok (core.result.Result.Ok swp0) := by eval_b1
  have hadd1 : U64.checked_add 1678080#u64 4750000#u64 = some 6428080#u64 := by
    simp only [U64.checked_add, uscalar_checked_add_eval]; decide
  have hadd2 : U64.checked_add 0#u64 950000#u64 = some 950000#u64 := by
    simp only [U64.checked_add, uscalar_checked_add_eval]; decide
  let s1 : ProtocolLedger :=
    { emptyLedger with nextAdvanceId := 1, advances := fnUpdate emptyLedger.advances 0 (some { state := openPlan.next_state, vaultBalance := openPlan.flows.backer_to_advance_rent, rentFloor := 1678080#u64 }), totalInflows := emptyLedger.totalInflows + openPlan.flows.pre_existing_to_recipient.val + openPlan.flows.backer_to_recipient.val + openPlan.flows.backer_to_advance_rent.val, totalOutflows := emptyLedger.totalOutflows + openPlan.flows.pre_existing_to_recipient.val + openPlan.flows.backer_to_recipient.val }
  let s2 : ProtocolLedger :=
    { s1 with nextTaskId := 1, tasks := fnUpdate s1.tasks 0 (some ct0.task), clientRates := fnUpdate s1.clientRates 0 ct0.client_rate, totalInflows := s1.totalInflows + ct0.escrow_inflow.val }
  let s3 : ProtocolLedger :=
    { s2 with tasks := fnUpdate s2.tasks 0 (some cl0.next_task), agents := fnUpdate s2.agents 0 cl0.next_agent }
  let s4 : ProtocolLedger :=
    { s3 with tasks := fnUpdate s3.tasks 0 (some task0_po) }
  let s5 : ProtocolLedger :=
    { s4 with tasks := fnUpdate s4.tasks 0 (some sb0.next_task), agents := fnUpdate s4.agents 0 sb0.next_agent }
  let s6 : ProtocolLedger :=
    { s5 with tasks := fnUpdate s5.tasks 0 (some vr0.next_task) }
  let advs7 := fnUpdate s6.advances 0 (some { state := adv0State0, vaultBalance := 6428080#u64, rentFloor := 1678080#u64 })
  let s7 : ProtocolLedger :=
    { s6 with tasks := fnUpdate s6.tasks 0 (some fn0.next_task), taskDisbursements := fnUpdate s6.taskDisbursements 0 (s6.taskDisbursements 0 + 1), advances := advs7, totalOutflows := s6.totalOutflows + 0 + fn0.to_treasury.val + fn0.to_client.val }
  let s8 : ProtocolLedger :=
    { s7 with advances := fnUpdate s7.advances 0 (some { state := rec0.next_state, vaultBalance := rec0.remaining_balance, rentFloor := 1678080#u64 }), totalOutflows := s7.totalOutflows + rec0.to_backer.val + rec0.to_recipient.val }
  let s9 : ProtocolLedger :=
    { s8 with advances := fnUpdate s8.advances 0 (some { state := cls0.next_state, vaultBalance := 0#u64, rentFloor := 1678080#u64 }), totalOutflows := s8.totalOutflows + cls0.rent_to_backer.val }
  let s10 : ProtocolLedger :=
    { s9 with nextTaskId := 2, tasks := fnUpdate s9.tasks 1 (some ct1.task), clientRates := fnUpdate s9.clientRates 0 ct1.client_rate, totalInflows := s9.totalInflows + ct1.escrow_inflow.val }
  let s11 : ProtocolLedger :=
    { s10 with tasks := fnUpdate s10.tasks 1 (some m2_1.next_task), agents := fnUpdate s10.agents 0 m2_1.next_agent }
  let advs12 := fnUpdate s11.advances 0 (some { state := adv0State2, vaultBalance := 950000#u64, rentFloor := 1678080#u64 })
  let s12 : ProtocolLedger :=
    { s11 with tasks := fnUpdate s11.tasks 1 (some fn1.next_task), taskDisbursements := fnUpdate s11.taskDisbursements 1 (s11.taskDisbursements 1 + 1), advances := advs12, totalOutflows := s11.totalOutflows + 0 + fn1.to_treasury.val + fn1.to_client.val }
  let s13 : ProtocolLedger :=
    { s12 with advances := fnUpdate s12.advances 0 (some { state := adv0State2, vaultBalance := swp0.remaining_balance, rentFloor := 1678080#u64 }), totalOutflows := s12.totalOutflows + swp0.to_recipient.val }
  have hstep1 : ProtocolStep emptyLedger _ s1 := ProtocolStep.openAdvance emptyLedger 2000000#u64 0#u64 1678080#u64 false true true false 1000000#u64 1000000#u64 100#i64 openPlan h1
  have hstep2 : ProtocolStep s1 _ s2 := ProtocolStep.createTask s1 0 10#u8 true 5000#i64 10#i64 20#i64 5000000#u64 0#u32 0#u32 0#u32 false 1#u8 100#i64 ct0 h2
  have hstep3 : ProtocolStep s2 _ s3 := ProtocolStep.claim s2 0 0 100#i64 true task0_open cl0 rfl h3
  have hstep4 : ProtocolStep s3 _ s4 := ProtocolStep.setPayoutTo s3 0 true true 1#u8 task0_cl task0_po rfl h4
  have hstep5 : ProtocolStep s4 _ s5 := ProtocolStep.submit s4 0 0 32#u64 true true 200#i64 task0_po sb0 rfl h5
  have hstep6 : ProtocolStep s5 _ s6 := ProtocolStep.verifyAttested s5 0 1000000#u64 true true false 250#i64 task0_sb vr0 rfl h6
  have hstep7 : ProtocolStep s6 _ s7 := ProtocolStep.finalize s6 0 400#i64 true (some 0) task0_vr fn0 advs7 0 rfl h7
    ⟨{ state := adv0State0, vaultBalance := 1678080#u64, rentFloor := 1678080#u64 }, 6428080#u64, by decide, rfl, hadd1, rfl, rfl⟩
  have hstep8 : ProtocolStep s7 _ s8 := ProtocolStep.recoup s7 0 _ rec0 rfl h8
  have hstep9 : ProtocolStep s8 _ s9 := ProtocolStep.closeAdvance s8 0 true _ cls0 rfl h9
  have hstep10 : ProtocolStep s9 _ s10 := ProtocolStep.createTask s9 0 10#u8 true 5000#i64 10#i64 20#i64 1000000#u64 0#u32 0#u32 0#u32 false 1#u8 410#i64 ct1 h10
  have hstep11 : ProtocolStep s10 _ s11 := ProtocolStep.atomicM2Verify s10 1 0 32#u64 1000000#u64 true true false 420#i64 task1_open m2_1 rfl h11
  have hstep12 : ProtocolStep s11 _ s12 := ProtocolStep.finalize s11 1 500#i64 true (some 0) task1_vr fn1 advs12 0 rfl h12
    ⟨{ state := adv0State2, vaultBalance := 0#u64, rentFloor := 1678080#u64 }, 950000#u64, by decide, rfl, hadd2, rfl, rfl⟩
  have hstep13 : ProtocolStep s12 _ s13 := ProtocolStep.sweepClosedAdvance s12 0 _ swp0 rfl h13
  have htrace :=
    ProtocolTrace.cons hstep1 (ProtocolTrace.cons hstep2 (ProtocolTrace.cons hstep3
    (ProtocolTrace.cons hstep4 (ProtocolTrace.cons hstep5 (ProtocolTrace.cons hstep6
    (ProtocolTrace.cons hstep7 (ProtocolTrace.cons hstep8 (ProtocolTrace.cons hstep9
    (ProtocolTrace.cons hstep10 (ProtocolTrace.cons hstep11 (ProtocolTrace.cons hstep12
    (ProtocolTrace.cons hstep13 (ProtocolTrace.nil s13)))))))))))))
  refine ⟨_, s13, witness_initial_ledger_valid, htrace, ?_, ?_, ?_, ?_, ?_⟩
  · simp [s13, s12, s11, s10, s9, s8, s7, s6, s5, s4, s3, s2, s1,
      totalHeldLamports, totalHeldTaskLamports, totalHeldChallengeLamports, totalHeldAdvanceLamports,
      natSumRange, fnUpdate, taskHeldLamports, isTerminalTaskStatus, emptyLedger]
  · intro aid adv ha
    by_cases h0 : aid = 0
    · subst h0; simp [s13, fnUpdate] at ha; subst ha; decide
    · simp [s13, s12, s11, s10, s9, s8, s7, s6, s5, s4, s3, s2, s1, advs12, advs7, fnUpdate, emptyLedger, h0] at ha
  · intro aid adv ha hst
    by_cases h0 : aid = 0
    · subst h0; simp [s13, fnUpdate] at ha; subst ha; rcases hst with h | h <;> cases h
    · simp [s13, s12, s11, s10, s9, s8, s7, s6, s5, s4, s3, s2, s1, advs12, advs7, fnUpdate, emptyLedger, h0] at ha
  · intro tid
    by_cases h1' : tid = 1
    · subst h1'; simp [s13, s12, s11, s10, s9, s8, s7, s6, s5, s4, s3, s2, s1, fnUpdate, emptyLedger]
    · by_cases h0 : tid = 0
      · subst h0; simp [s13, s12, s11, s10, s9, s8, s7, s6, s5, s4, s3, s2, s1, fnUpdate, emptyLedger]
      · simp [s13, s12, s11, s10, s9, s8, s7, s6, s5, s4, s3, s2, s1, fnUpdate, emptyLedger, h0, h1']
  · intro tid _ _ _
    rfl

end NonVacuousWitnessB1
