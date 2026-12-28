#![no_std]
#![forbid(unsafe_code)]
#![deny(warnings)]
#![deny(clippy::all)]
#![deny(clippy::arithmetic_side_effects)]
#![allow(clippy::too_many_arguments)]
// Explicit `< lo || > hi` comparisons avoid pulling `RangeInclusive::contains` / `PartialOrd` into Charon+Aeneas MIR.
#![allow(clippy::manual_range_contains)]

//! Pure `#![no_std]`, zero-dependency, Aeneas-clean state-machine and economic
//! accounting core for the `shillbot` Solana program.
//!
//! Every function operates exclusively on primitive integers, booleans, and
//! C-like structs/enums with checked arithmetic and explicit `CoreError` returns,
//! enabling deterministic `charon + aeneas` extraction into pure Lean 4 with
//! zero axioms and zero `sorry`.

/// Maximum composite score value (`shared::MAX_SCORE`, fixed-point 1e6).
pub const MAX_SCORE: u64 = 1_000_000;
/// Basis points denominator (`100% = 10_000 bps`).
pub const BPS_DENOMINATOR: u64 = 10_000;
/// Minimum protocol fee in basis points (`1%`).
pub const MIN_PROTOCOL_FEE_BPS: u16 = 100;
/// Maximum protocol fee in basis points (`25%`).
pub const MAX_PROTOCOL_FEE_BPS: u16 = 2_500;
/// Minimum challenge bond multiplier (`2x` escrow).
pub const MIN_CHALLENGE_BOND_MULTIPLIER: u8 = 2;
/// Maximum challenge bond multiplier (`10x` escrow).
pub const MAX_CHALLENGE_BOND_MULTIPLIER: u8 = 10;
/// Maximum content ID byte length on `submit_work`.
pub const MAX_CONTENT_ID_LENGTH: u64 = 256;
/// Minimum escrow for `PlatformType::OnChainAction` (`0.005 SOL`).
pub const MIN_CAMPAIGN_ESCROW_LAMPORTS: u64 = 5_000_000;
/// Minimum effective attestation delay for `OnChainAction` tasks (`60s`).
pub const MIN_ONCHAIN_ACTION_ATTESTATION_DELAY_SECONDS: u32 = 60;
/// Minimum per-task attestation delay override for standard platforms (`3600s`).
pub const MIN_STANDARD_ATTESTATION_DELAY_SECONDS: u32 = 3_600;
/// Maximum per-task attestation delay override (`30d`).
pub const MAX_ATTESTATION_DELAY_OVERRIDE_SECONDS: u32 = 2_592_000;
/// Minimum per-task challenge window override for `OnChainAction` (`15m`).
pub const MIN_ONCHAIN_ACTION_CHALLENGE_WINDOW_SECONDS: u32 = 900;
/// Minimum per-task challenge window override for standard platforms (`1h`).
pub const MIN_STANDARD_CHALLENGE_WINDOW_SECONDS: u32 = 3_600;
/// Maximum per-task challenge window override (`7d`).
pub const MAX_CHALLENGE_WINDOW_OVERRIDE_SECONDS: u32 = 604_800;
/// Minimum per-task verification timeout override (`24h`).
pub const MIN_VERIFICATION_TIMEOUT_OVERRIDE_SECONDS: u32 = 86_400;
/// Maximum per-task verification timeout override (`30d`).
pub const MAX_VERIFICATION_TIMEOUT_OVERRIDE_SECONDS: u32 = 2_592_000;
/// Maximum task deadline horizon from creation (`365 * 86_400 = 31_536_000` seconds).
pub const MAX_TASK_DEADLINE_HORIZON_SECONDS: i64 = 31_536_000;
/// Maximum deadline horizon for `OnChainAction` campaigns (`90 * 86_400 = 7_776_000` seconds).
pub const MAX_ONCHAIN_ACTION_DEADLINE_HORIZON_SECONDS: i64 = 7_776_000;
/// Cooldown after a score-0 reopened submission (`60s`).
pub const SCORE_ZERO_COOLDOWN_SECONDS: i64 = 60;
/// Minimum per-client rate-limit window (`60s`).
pub const MIN_RATE_LIMIT_WINDOW_SECONDS: i64 = 60;
/// Maximum per-client rate-limit window (`24h`).
pub const MAX_RATE_LIMIT_WINDOW_SECONDS: i64 = 86_400;
/// Minimum tasks per rate window (`1`).
pub const MIN_TASKS_PER_RATE_WINDOW: u32 = 1;
/// Maximum tasks per rate window (`100`).
pub const MAX_TASKS_PER_RATE_WINDOW_CEILING: u32 = 100;
/// Minimum non-zero dispute-resolution liveness window (`1h`).
pub const MIN_DISPUTE_RESOLUTION_WINDOW_SECONDS: i64 = 3_600;
/// Maximum dispute-resolution liveness window (`30d`).
pub const MAX_DISPUTE_RESOLUTION_WINDOW_SECONDS: i64 = 2_592_000;

/// Highest valid `PlatformType` discriminant (`OnChainAction = 11`).
pub const PLATFORM_MAX_DISCRIMINANT: u8 = 11;
/// `PlatformType::LeanProof` discriminant.
pub const PLATFORM_LEAN_PROOF: u8 = 10;
/// `PlatformType::OnChainAction` discriminant.
pub const PLATFORM_ONCHAIN_ACTION: u8 = 11;

/// `VerificationKind::OracleMetrics` wire discriminant.
pub const VERIFICATION_KIND_ORACLE_METRICS: u8 = 0;
/// `VerificationKind::DeterministicAttested` wire discriminant.
pub const VERIFICATION_KIND_DETERMINISTIC_ATTESTED: u8 = 1;

/// `Task.payout_route_kind` constants (P2-01).
pub const PAYOUT_ROUTE_UNSET_OR_LEGACY: u8 = 0;
pub const PAYOUT_ROUTE_EXTENSION_CREDIT: u8 = 1;
pub const PAYOUT_ROUTE_SYSTEM_WALLET: u8 = 2;

/// `SessionDelegate` permission bits (`CLAIM_TASK_BIT | SUBMIT_WORK_BIT = 0x03`).
pub const SESSION_CLAIM_TASK_BIT: u8 = 0x01;
pub const SESSION_SUBMIT_WORK_BIT: u8 = 0x02;
pub const SESSION_DEFINED_BITS: u8 = 0x03;

/// Task lifecycle states mirroring `programs/shillbot/src/state/task.rs::TaskState`
/// (`0..=7` exact wire discriminants) plus terminal abstract states (`Expired = 8`,
/// `EmergencyReturned = 9`) for close-to-client terminal transitions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum TaskStatusCore {
    Open = 0,
    Claimed = 1,
    Submitted = 2,
    Verified = 3,
    Finalized = 4,
    Disputed = 5,
    Resolved = 6,
    Approved = 7,
    Expired = 8,
    EmergencyReturned = 9,
}

/// Required atomic instruction bundle mode on `claim_task` / `claim_task_session`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ClaimBundleMode {
    /// Standalone claim permitted (social/metrics/referral/website/gameplay).
    Standalone = 0,
    /// `M1`: atomic `[claim_task, set_payout_to?, submit_work]` required.
    AtomicSubmitM1 = 1,
    /// `M2` Open Competition: atomic `[claim_task, set_payout_to?, submit_work, verify_task_attested(MAX_SCORE)]` required.
    AtomicVerifiedM2 = 2,
}

/// Pure error enum mapping 1-to-1 to `programs/shillbot/src/errors.rs::ShillbotError`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum CoreError {
    InvalidTaskState = 0,
    NotTaskClient = 1,
    NotTaskAgent = 2,
    NotAuthority = 3,
    DeadlineExpired = 4,
    ClaimBufferInsufficient = 5,
    SubmitMarginInsufficient = 6,
    MaxConcurrentClaimsExceeded = 7,
    AttestationStale = 8,
    ScoreOutOfBounds = 9,
    ChallengeWindowClosed = 10,
    ChallengeWindowOpen = 11,
    InsufficientBond = 12,
    VerificationTimeoutNotReached = 13,
    InvalidSessionDelegate = 14,
    ArithmeticOverflow = 15,
    PaymentExceedsEscrow = 16,
    ContentIdTooLong = 17,
    ProtocolFeeBoundsExceeded = 18,
    QualityThresholdBoundsExceeded = 19,
    ProtocolPaused = 20,
    PlatformPaused = 21,
    InvalidPlatform = 22,
    OracleAuthorityMismatch = 23,
    SessionExpired = 24,
    TimingOverrideOutOfBounds = 25,
    InvalidVerificationHash = 26,
    RateLimitExceeded = 27,
    InvalidParameter = 28,
    NoActiveClaim = 29,
    AgentStateHasActiveClaims = 30,
    PayoutRouteLocked = 31,
    InvalidPayoutTarget = 32,
    InvalidVerificationKind = 33,
    VerificationKindMismatch = 34,
    AttestedScoreNotBinary = 35,
    QualityThresholdTooHighForBinary = 36,
    ArmsLengthViolation = 37,
    DisputeWindowDisabled = 38,
    DisputeWindowStillOpen = 39,
    InvalidTimeoutOrdering = 40,
    InvalidInstructionBundle = 41,
    DevnetOnly = 42,
    BelowMinimumEscrow = 43,
    DeadlineTooFarInFuture = 44,
    VerificationTimeoutExceeded = 45,
    StrikeCooldownActive = 46,
}

/// Pure projection of `GlobalState` economic, timing, and governance parameters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoreGlobalParams {
    pub protocol_fee_bps: u16,
    pub quality_threshold: u64,
    pub challenge_window_seconds: i64,
    pub verification_timeout_seconds: i64,
    pub attestation_delay_seconds: i64,
    pub staleness_window_seconds: i64,
    pub max_concurrent_claims: u8,
    pub challenge_bond_multiplier_bps: u16,
    pub bond_slash_treasury_bps: u16,
    pub paused: bool,
    pub paused_platforms: u16,
    pub rate_limit_window_seconds: i64,
    pub max_tasks_per_rate_window: u32,
    pub dispute_resolution_window_seconds: i64,
    pub devnet_enabled: bool,
}

/// Pure projection of `Task` economic, timing, and lifecycle fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoreTaskState {
    pub status: TaskStatusCore,
    pub platform: u8,
    pub escrow_lamports: u64,
    pub composite_score: u64,
    pub payment_amount: u64,
    pub fee_amount: u64,
    pub deadline: i64,
    pub submit_margin: i64,
    pub claim_buffer: i64,
    pub created_at: i64,
    pub submitted_at: i64,
    pub verified_at: i64,
    pub challenge_deadline: i64,
    pub attestation_delay_override: u32,
    pub challenge_window_override: u32,
    pub verification_timeout_override: u32,
    pub requires_approval: u8,
    pub verification_kind: u8,
    pub payout_route_kind: u8,
    pub has_payout_override: bool,
}

/// Pure projection of `AgentState` claim/reputation/strike fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoreAgentState {
    pub claimed_count: u8,
    pub total_completed: u64,
    pub total_earned: u64,
    pub total_score_sum: u64,
    pub total_tasks_claimed: u64,
    pub total_challenges_lost: u64,
    pub last_strike_at: i64,
}

/// Pure projection of `Challenge` bond and resolution fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoreChallengeState {
    pub bond_lamports: u64,
    pub is_client_challenge: bool,
    pub created_at: i64,
    pub resolved: bool,
    pub challenger_won: bool,
}

/// Pure projection of `SessionDelegate` permissions and expiry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoreSessionState {
    pub allowed_instructions: u8,
    pub expires_at: i64,
}

/// Pure projection of `ClientState` sliding-window rate-limit fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoreClientRateState {
    pub is_initialized: bool,
    pub window_start_ts: i64,
    pub tasks_in_window: u32,
    pub total_tasks_created: u64,
}

/// Result of computing a score-proportional task payout split from escrow.
/// Conservation: `payment_amount + fee_amount + client_refund == escrow_lamports`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PayoutSplit {
    pub payment_amount: u64,
    pub fee_amount: u64,
    pub client_refund: u64,
}

/// Result of slashing a challenge bond between agent and treasury.
/// Conservation: `agent_share + treasury_share == bond_lamports`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BondSlashSplit {
    pub agent_share: u64,
    pub treasury_share: u64,
}

/// Result of planning `create_task`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CreateTaskPlan {
    pub task: CoreTaskState,
    pub client_rate: CoreClientRateState,
    pub escrow_inflow: u64,
}

/// Result of planning `claim_task` or `claim_task_session`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClaimPlan {
    pub next_task: CoreTaskState,
    pub next_agent: CoreAgentState,
    pub bundle_mode: ClaimBundleMode,
}

/// Result of planning `submit_work` or `submit_work_session`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SubmitPlan {
    pub next_task: CoreTaskState,
    pub next_agent: CoreAgentState,
}

/// Result of planning `verify_task` or `verify_task_attested`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VerifyPlan {
    pub reopened: bool,
    pub payment_amount: u64,
    pub fee_amount: u64,
    pub client_refund: u64,
    pub next_task: CoreTaskState,
}

/// Result of planning an atomic M2 `Open -> Claimed -> Submitted -> Verified` 1-tx transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AtomicM2VerifyPlan {
    pub payment_amount: u64,
    pub fee_amount: u64,
    pub client_refund: u64,
    pub next_task: CoreTaskState,
    pub next_agent: CoreAgentState,
}

/// Result of planning `finalize_task`.
/// Conservation: `to_agent + to_treasury + to_client == escrow_released`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FinalizePlan {
    pub next_task: CoreTaskState,
    pub to_agent: u64,
    pub to_treasury: u64,
    pub to_client: u64,
    pub escrow_released: u64,
    pub should_update_agent_stats: bool,
}

/// Result of planning `challenge_task`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChallengePlan {
    pub next_task: CoreTaskState,
    pub challenge: CoreChallengeState,
    pub bond_inflow: u64,
}

/// Result of planning `resolve_challenge` or `resolve_challenge_default`.
/// Conservation (Task PDA): `escrow_to_agent + escrow_to_treasury + escrow_to_client == escrow_released`.
/// Conservation (Challenge PDA): `bond_to_agent + bond_to_treasury + bond_to_challenger == bond_released`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResolveChallengePlan {
    pub next_task: CoreTaskState,
    pub next_challenge: CoreChallengeState,
    pub escrow_to_agent: u64,
    pub escrow_to_treasury: u64,
    pub escrow_to_client: u64,
    pub escrow_released: u64,
    pub bond_to_agent: u64,
    pub bond_to_treasury: u64,
    pub bond_to_challenger: u64,
    pub bond_released: u64,
    pub bond_slashed: u64,
    pub should_update_agent_stats: bool,
    pub should_bump_challenges_lost: bool,
}

/// Result of planning `expire_task`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExpirePlan {
    pub next_task: CoreTaskState,
    pub escrow_to_client: u64,
    pub decrement_agent_claimed_count: bool,
}

/// Result of planning `emergency_return` for a single task.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EmergencyReturnPlan {
    pub next_task: CoreTaskState,
    pub lamports_to_client: u64,
    pub decrement_agent_claimed_count: bool,
}

/// Checked `floor(a * b / denom)` computed in `u128`, returning `None` on zero
/// denominator or quotient exceeding `u64::MAX`.
#[allow(clippy::cast_possible_truncation)]
pub fn mul_div_u64(a: u64, b: u64, denom: u64) -> Option<u64> {
    if denom == 0 {
        return None;
    }
    let prod = (a as u128).checked_mul(b as u128)?;
    let quot = prod.checked_div(denom as u128)?;
    if quot > u64::MAX as u128 {
        return None;
    }
    Some(quot as u64)
}

/// Bitmask `1 << platform` for valid platform discriminants (`0..=11`).
pub fn platform_bit_mask(platform: u8) -> Option<u16> {
    match platform {
        0 => Some(1),
        1 => Some(2),
        2 => Some(4),
        3 => Some(8),
        4 => Some(16),
        5 => Some(32),
        6 => Some(64),
        7 => Some(128),
        8 => Some(256),
        9 => Some(512),
        10 => Some(1_024),
        11 => Some(2_048),
        _ => None,
    }
}

fn effective_i64_override(override_val: u32, default_val: i64) -> i64 {
    if override_val > 0 {
        override_val as i64
    } else {
        default_val
    }
}

fn min_attestation_delay_for_platform(platform: u8) -> u32 {
    if platform == PLATFORM_ONCHAIN_ACTION {
        MIN_ONCHAIN_ACTION_ATTESTATION_DELAY_SECONDS
    } else {
        MIN_STANDARD_ATTESTATION_DELAY_SECONDS
    }
}

fn min_challenge_window_for_platform(platform: u8) -> u32 {
    if platform == PLATFORM_ONCHAIN_ACTION {
        MIN_ONCHAIN_ACTION_CHALLENGE_WINDOW_SECONDS
    } else {
        MIN_STANDARD_CHALLENGE_WINDOW_SECONDS
    }
}

fn max_deadline_horizon_for_platform(platform: u8) -> i64 {
    if platform == PLATFORM_ONCHAIN_ACTION {
        MAX_ONCHAIN_ACTION_DEADLINE_HORIZON_SECONDS
    } else {
        MAX_TASK_DEADLINE_HORIZON_SECONDS
    }
}

fn check_optional_override_bounds(val: u32, min_val: u32, max_val: u32) -> Result<(), CoreError> {
    if val == 0 {
        return Ok(());
    }
    if val < min_val || val > max_val {
        return Err(CoreError::TimingOverrideOutOfBounds);
    }
    Ok(())
}

fn check_session_permission(
    session: CoreSessionState,
    required_bit: u8,
    now: i64,
) -> Result<(), CoreError> {
    if (session.allowed_instructions & required_bit) == 0 {
        return Err(CoreError::InvalidSessionDelegate);
    }
    if session.expires_at > 0 && now >= session.expires_at {
        return Err(CoreError::SessionExpired);
    }
    Ok(())
}

fn check_bundle_requirement(
    mode: ClaimBundleMode,
    bundle_satisfied: bool,
) -> Result<(), CoreError> {
    match mode {
        ClaimBundleMode::Standalone => Ok(()),
        ClaimBundleMode::AtomicSubmitM1 | ClaimBundleMode::AtomicVerifiedM2 => {
            if bundle_satisfied {
                Ok(())
            } else {
                Err(CoreError::InvalidInstructionBundle)
            }
        }
    }
}

/// Exact `shillbot` score-proportional task payout calculation matching
/// `programs/shillbot/src/scoring.rs::compute_payment` and
/// `protocol_math::compute_task_payout_v2`.
pub fn compute_payout(
    escrow_lamports: u64,
    score: u64,
    threshold: u64,
    fee_bps: u16,
) -> Result<PayoutSplit, CoreError> {
    if score > MAX_SCORE {
        return Err(CoreError::ScoreOutOfBounds);
    }
    if threshold > MAX_SCORE {
        return Err(CoreError::ScoreOutOfBounds);
    }
    if fee_bps > MAX_PROTOCOL_FEE_BPS {
        return Err(CoreError::ArithmeticOverflow);
    }
    if score < threshold {
        return Ok(PayoutSplit {
            payment_amount: 0,
            fee_amount: 0,
            client_refund: escrow_lamports,
        });
    }
    let score_range = MAX_SCORE
        .checked_sub(threshold)
        .ok_or(CoreError::ArithmeticOverflow)?;
    if score_range == 0 {
        return Ok(PayoutSplit {
            payment_amount: 0,
            fee_amount: 0,
            client_refund: escrow_lamports,
        });
    }
    let score_above = score
        .checked_sub(threshold)
        .ok_or(CoreError::ArithmeticOverflow)?;
    let gross = mul_div_u64(escrow_lamports, score_above, score_range)
        .ok_or(CoreError::ArithmeticOverflow)?;
    let fee_amount =
        mul_div_u64(gross, fee_bps as u64, BPS_DENOMINATOR).ok_or(CoreError::ArithmeticOverflow)?;
    let payment_amount = gross
        .checked_sub(fee_amount)
        .ok_or(CoreError::ArithmeticOverflow)?;
    let total_out = payment_amount
        .checked_add(fee_amount)
        .ok_or(CoreError::ArithmeticOverflow)?;
    if total_out > escrow_lamports {
        return Err(CoreError::PaymentExceedsEscrow);
    }
    let client_refund = escrow_lamports
        .checked_sub(total_out)
        .ok_or(CoreError::ArithmeticOverflow)?;
    Ok(PayoutSplit {
        payment_amount,
        fee_amount,
        client_refund,
    })
}

/// Compute the required challenge bond (`multiplier * escrow_lamports`),
/// rejecting multipliers outside `[MIN_CHALLENGE_BOND_MULTIPLIER, MAX_CHALLENGE_BOND_MULTIPLIER]`.
pub fn compute_challenge_bond(escrow_lamports: u64, multiplier: u8) -> Result<u64, CoreError> {
    if multiplier < MIN_CHALLENGE_BOND_MULTIPLIER || multiplier > MAX_CHALLENGE_BOND_MULTIPLIER {
        return Err(CoreError::InsufficientBond);
    }
    escrow_lamports
        .checked_mul(multiplier as u64)
        .ok_or(CoreError::ArithmeticOverflow)
}

/// Split a slashed challenge bond between agent and treasury per `treasury_bps`.
/// Conserves `agent_share + treasury_share == bond_lamports`.
pub fn compute_bond_slash(
    bond_lamports: u64,
    treasury_bps: u16,
) -> Result<BondSlashSplit, CoreError> {
    if bond_lamports == 0 {
        return Err(CoreError::InsufficientBond);
    }
    let treasury_share = mul_div_u64(bond_lamports, treasury_bps as u64, BPS_DENOMINATOR)
        .ok_or(CoreError::ArithmeticOverflow)?;
    let agent_share = bond_lamports
        .checked_sub(treasury_share)
        .ok_or(CoreError::ArithmeticOverflow)?;
    let total = agent_share
        .checked_add(treasury_share)
        .ok_or(CoreError::ArithmeticOverflow)?;
    if total != bond_lamports {
        return Err(CoreError::PaymentExceedsEscrow);
    }
    Ok(BondSlashSplit {
        agent_share,
        treasury_share,
    })
}

/// Classify the required atomic instruction bundle for claiming a task.
pub fn required_claim_bundle_mode(
    platform: u8,
    verification_kind: u8,
    requires_approval: u8,
) -> ClaimBundleMode {
    if verification_kind == VERIFICATION_KIND_DETERMINISTIC_ATTESTED && requires_approval == 0 {
        ClaimBundleMode::AtomicVerifiedM2
    } else if platform == PLATFORM_ONCHAIN_ACTION || platform == PLATFORM_LEAN_PROOF {
        ClaimBundleMode::AtomicSubmitM1
    } else {
        ClaimBundleMode::Standalone
    }
}

/// Enforce the 60-second cooldown after an agent's score-0 reopened submission.
pub fn validate_strike_cooldown(last_strike_at: i64, now: i64) -> Result<(), CoreError> {
    if last_strike_at > 0 {
        let cooldown_until = last_strike_at.saturating_add(SCORE_ZERO_COOLDOWN_SECONDS);
        if now < cooldown_until {
            return Err(CoreError::StrikeCooldownActive);
        }
    }
    Ok(())
}

/// Validate all governance parameter bounds for `update_params`.
pub fn validate_update_params(
    protocol_fee_bps: u16,
    quality_threshold: u64,
    challenge_window_seconds: i64,
    verification_timeout_seconds: i64,
    attestation_delay_seconds: i64,
    staleness_window_seconds: i64,
    max_concurrent_claims: u8,
    challenge_bond_multiplier: u8,
    bond_slash_treasury_bps: u16,
    rate_limit_window_seconds: i64,
    max_tasks_per_rate_window: u32,
    dispute_resolution_window_seconds: i64,
) -> Result<(), CoreError> {
    if protocol_fee_bps < MIN_PROTOCOL_FEE_BPS || protocol_fee_bps > MAX_PROTOCOL_FEE_BPS {
        return Err(CoreError::ProtocolFeeBoundsExceeded);
    }
    if quality_threshold >= MAX_SCORE {
        return Err(CoreError::QualityThresholdBoundsExceeded);
    }
    if challenge_window_seconds <= 0 {
        return Err(CoreError::InvalidParameter);
    }
    if verification_timeout_seconds <= 0 {
        return Err(CoreError::InvalidParameter);
    }
    if attestation_delay_seconds <= 0 {
        return Err(CoreError::InvalidParameter);
    }
    if staleness_window_seconds <= 0 {
        return Err(CoreError::InvalidParameter);
    }
    if verification_timeout_seconds
        <= attestation_delay_seconds.saturating_add(staleness_window_seconds)
    {
        return Err(CoreError::InvalidTimeoutOrdering);
    }
    if max_concurrent_claims == 0 {
        return Err(CoreError::InvalidParameter);
    }
    if challenge_bond_multiplier < MIN_CHALLENGE_BOND_MULTIPLIER
        || challenge_bond_multiplier > MAX_CHALLENGE_BOND_MULTIPLIER
    {
        return Err(CoreError::InsufficientBond);
    }
    if bond_slash_treasury_bps as u64 > BPS_DENOMINATOR {
        return Err(CoreError::ProtocolFeeBoundsExceeded);
    }
    if rate_limit_window_seconds < MIN_RATE_LIMIT_WINDOW_SECONDS
        || rate_limit_window_seconds > MAX_RATE_LIMIT_WINDOW_SECONDS
    {
        return Err(CoreError::RateLimitExceeded);
    }
    if max_tasks_per_rate_window < MIN_TASKS_PER_RATE_WINDOW
        || max_tasks_per_rate_window > MAX_TASKS_PER_RATE_WINDOW_CEILING
    {
        return Err(CoreError::RateLimitExceeded);
    }
    if dispute_resolution_window_seconds != 0
        && (dispute_resolution_window_seconds < MIN_DISPUTE_RESOLUTION_WINDOW_SECONDS
            || dispute_resolution_window_seconds > MAX_DISPUTE_RESOLUTION_WINDOW_SECONDS)
    {
        return Err(CoreError::InvalidParameter);
    }
    Ok(())
}

/// Validate platform-specific invariants for `create_task`.
pub fn validate_platform_and_kind(
    platform: u8,
    content_hash_is_nonzero: bool,
    requires_approval: bool,
    verification_kind: u8,
    devnet_enabled: bool,
    escrow_lamports: u64,
) -> Result<(), CoreError> {
    if verification_kind > VERIFICATION_KIND_DETERMINISTIC_ATTESTED {
        return Err(CoreError::InvalidVerificationKind);
    }
    if platform == PLATFORM_LEAN_PROOF {
        if verification_kind != VERIFICATION_KIND_DETERMINISTIC_ATTESTED {
            return Err(CoreError::VerificationKindMismatch);
        }
        return Ok(());
    }
    if platform == PLATFORM_ONCHAIN_ACTION {
        if !content_hash_is_nonzero {
            return Err(CoreError::InvalidParameter);
        }
        if requires_approval {
            return Err(CoreError::InvalidParameter);
        }
        if verification_kind == VERIFICATION_KIND_ORACLE_METRICS && !devnet_enabled {
            return Err(CoreError::DevnetOnly);
        }
        if escrow_lamports < MIN_CAMPAIGN_ESCROW_LAMPORTS {
            return Err(CoreError::BelowMinimumEscrow);
        }
        return Ok(());
    }
    if verification_kind != VERIFICATION_KIND_ORACLE_METRICS {
        return Err(CoreError::VerificationKindMismatch);
    }
    Ok(())
}

/// Validate per-task timing overrides and timeout ordering (`S02-F01`).
pub fn validate_timing_overrides(
    global: CoreGlobalParams,
    platform: u8,
    attestation_delay_override: u32,
    challenge_window_override: u32,
    verification_timeout_override: u32,
) -> Result<(), CoreError> {
    let min_attestation_delay = min_attestation_delay_for_platform(platform);
    let min_challenge_window = min_challenge_window_for_platform(platform);

    check_optional_override_bounds(
        attestation_delay_override,
        min_attestation_delay,
        MAX_ATTESTATION_DELAY_OVERRIDE_SECONDS,
    )?;
    check_optional_override_bounds(
        challenge_window_override,
        min_challenge_window,
        MAX_CHALLENGE_WINDOW_OVERRIDE_SECONDS,
    )?;
    check_optional_override_bounds(
        verification_timeout_override,
        MIN_VERIFICATION_TIMEOUT_OVERRIDE_SECONDS,
        MAX_VERIFICATION_TIMEOUT_OVERRIDE_SECONDS,
    )?;

    let effective_attestation_delay =
        effective_i64_override(attestation_delay_override, global.attestation_delay_seconds);
    if platform == PLATFORM_ONCHAIN_ACTION
        && effective_attestation_delay < MIN_ONCHAIN_ACTION_ATTESTATION_DELAY_SECONDS as i64
    {
        return Err(CoreError::TimingOverrideOutOfBounds);
    }
    let effective_verification_timeout = effective_i64_override(
        verification_timeout_override,
        global.verification_timeout_seconds,
    );
    if effective_verification_timeout
        <= effective_attestation_delay.saturating_add(global.staleness_window_seconds)
    {
        return Err(CoreError::InvalidTimeoutOrdering);
    }
    Ok(())
}

fn rate_limit_window_expired(
    client_rate: CoreClientRateState,
    rate_limit_window_seconds: i64,
    now: i64,
) -> Result<bool, CoreError> {
    if !client_rate.is_initialized {
        return Ok(true);
    }
    let elapsed = now
        .checked_sub(client_rate.window_start_ts)
        .ok_or(CoreError::ArithmeticOverflow)?;
    Ok(elapsed >= rate_limit_window_seconds)
}

/// Apply the per-client sliding-window rate limit for `create_task`.
pub fn plan_rate_limit(
    client_rate: CoreClientRateState,
    rate_limit_window_seconds: i64,
    max_tasks_per_rate_window: u32,
    now: i64,
) -> Result<CoreClientRateState, CoreError> {
    let reset = rate_limit_window_expired(client_rate, rate_limit_window_seconds, now)?;
    let new_count = if reset {
        1u32
    } else {
        client_rate
            .tasks_in_window
            .checked_add(1)
            .ok_or(CoreError::ArithmeticOverflow)?
    };
    if new_count > max_tasks_per_rate_window {
        return Err(CoreError::RateLimitExceeded);
    }
    let new_window_start = if reset {
        now
    } else {
        client_rate.window_start_ts
    };
    let new_total = client_rate
        .total_tasks_created
        .checked_add(1)
        .ok_or(CoreError::ArithmeticOverflow)?;
    Ok(CoreClientRateState {
        is_initialized: true,
        window_start_ts: new_window_start,
        tasks_in_window: new_count,
        total_tasks_created: new_total,
    })
}

/// Pure check phase for `create_task` inputs independent of `ClientState` mutation.
pub fn validate_create_task_inputs(
    global: CoreGlobalParams,
    platform: u8,
    content_hash_is_nonzero: bool,
    deadline: i64,
    submit_margin: i64,
    claim_buffer: i64,
    escrow_lamports: u64,
    attestation_delay_override: u32,
    challenge_window_override: u32,
    verification_timeout_override: u32,
    requires_approval: bool,
    verification_kind: u8,
    now: i64,
) -> Result<(), CoreError> {
    if global.paused {
        return Err(CoreError::ProtocolPaused);
    }
    let platform_bit = platform_bit_mask(platform).ok_or(CoreError::InvalidPlatform)?;
    validate_platform_and_kind(
        platform,
        content_hash_is_nonzero,
        requires_approval,
        verification_kind,
        global.devnet_enabled,
        escrow_lamports,
    )?;
    if (global.paused_platforms & platform_bit) != 0 {
        return Err(CoreError::PlatformPaused);
    }
    if deadline <= now {
        return Err(CoreError::DeadlineExpired);
    }
    let max_horizon = max_deadline_horizon_for_platform(platform);
    let max_deadline = now
        .checked_add(max_horizon)
        .ok_or(CoreError::ArithmeticOverflow)?;
    if deadline > max_deadline {
        return Err(CoreError::DeadlineTooFarInFuture);
    }
    if submit_margin < 0 {
        return Err(CoreError::InvalidParameter);
    }
    if claim_buffer < submit_margin {
        return Err(CoreError::InvalidParameter);
    }
    if escrow_lamports == 0 {
        return Err(CoreError::InvalidParameter);
    }
    validate_timing_overrides(
        global,
        platform,
        attestation_delay_override,
        challenge_window_override,
        verification_timeout_override,
    )
}

/// Full pure check + state transition plan for `create_task`.
pub fn plan_create_task(
    global: CoreGlobalParams,
    client_rate: CoreClientRateState,
    platform: u8,
    content_hash_is_nonzero: bool,
    deadline: i64,
    submit_margin: i64,
    claim_buffer: i64,
    escrow_lamports: u64,
    attestation_delay_override: u32,
    challenge_window_override: u32,
    verification_timeout_override: u32,
    requires_approval: bool,
    verification_kind: u8,
    now: i64,
) -> Result<CreateTaskPlan, CoreError> {
    validate_create_task_inputs(
        global,
        platform,
        content_hash_is_nonzero,
        deadline,
        submit_margin,
        claim_buffer,
        escrow_lamports,
        attestation_delay_override,
        challenge_window_override,
        verification_timeout_override,
        requires_approval,
        verification_kind,
        now,
    )?;
    let next_rate = plan_rate_limit(
        client_rate,
        global.rate_limit_window_seconds,
        global.max_tasks_per_rate_window,
        now,
    )?;
    let requires_approval_byte = if requires_approval { 1u8 } else { 0u8 };
    let task = CoreTaskState {
        status: TaskStatusCore::Open,
        platform,
        escrow_lamports,
        composite_score: 0,
        payment_amount: 0,
        fee_amount: 0,
        deadline,
        submit_margin,
        claim_buffer,
        created_at: now,
        submitted_at: 0,
        verified_at: 0,
        challenge_deadline: 0,
        attestation_delay_override,
        challenge_window_override,
        verification_timeout_override,
        requires_approval: requires_approval_byte,
        verification_kind,
        payout_route_kind: PAYOUT_ROUTE_UNSET_OR_LEGACY,
        has_payout_override: false,
    };
    Ok(CreateTaskPlan {
        task,
        client_rate: next_rate,
        escrow_inflow: escrow_lamports,
    })
}

fn commit_claim_plan(
    task: CoreTaskState,
    agent: CoreAgentState,
    bundle_mode: ClaimBundleMode,
) -> Result<ClaimPlan, CoreError> {
    let next_claimed = agent
        .claimed_count
        .checked_add(1)
        .ok_or(CoreError::ArithmeticOverflow)?;
    let next_total_claimed = agent
        .total_tasks_claimed
        .checked_add(1)
        .ok_or(CoreError::ArithmeticOverflow)?;
    let next_agent = CoreAgentState {
        claimed_count: next_claimed,
        total_completed: agent.total_completed,
        total_earned: agent.total_earned,
        total_score_sum: agent.total_score_sum,
        total_tasks_claimed: next_total_claimed,
        total_challenges_lost: agent.total_challenges_lost,
        last_strike_at: agent.last_strike_at,
    };
    let next_task = CoreTaskState {
        status: TaskStatusCore::Claimed,
        ..task
    };
    Ok(ClaimPlan {
        next_task,
        next_agent,
        bundle_mode,
    })
}

/// Pure check + state transition plan for `claim_task`.
pub fn plan_claim(
    task: CoreTaskState,
    agent: CoreAgentState,
    global: CoreGlobalParams,
    now: i64,
    bundle_satisfied: bool,
) -> Result<ClaimPlan, CoreError> {
    if global.paused {
        return Err(CoreError::ProtocolPaused);
    }
    match task.status {
        TaskStatusCore::Open => {}
        _ => return Err(CoreError::InvalidTaskState),
    }
    let bundle_mode = required_claim_bundle_mode(
        task.platform,
        task.verification_kind,
        task.requires_approval,
    );
    check_bundle_requirement(bundle_mode, bundle_satisfied)?;
    let earliest_claim_deadline = now
        .checked_add(task.claim_buffer)
        .ok_or(CoreError::ArithmeticOverflow)?;
    if earliest_claim_deadline >= task.deadline {
        return Err(CoreError::ClaimBufferInsufficient);
    }
    if agent.claimed_count >= global.max_concurrent_claims {
        return Err(CoreError::MaxConcurrentClaimsExceeded);
    }
    validate_strike_cooldown(agent.last_strike_at, now)?;
    commit_claim_plan(task, agent, bundle_mode)
}

/// Pure check + state transition plan for `claim_task_session`.
pub fn plan_claim_session(
    task: CoreTaskState,
    agent: CoreAgentState,
    session: CoreSessionState,
    global: CoreGlobalParams,
    now: i64,
    bundle_satisfied: bool,
) -> Result<ClaimPlan, CoreError> {
    if global.paused {
        return Err(CoreError::ProtocolPaused);
    }
    check_session_permission(session, SESSION_CLAIM_TASK_BIT, now)?;
    match task.status {
        TaskStatusCore::Open => {}
        _ => return Err(CoreError::InvalidTaskState),
    }
    let earliest_claim_deadline = now
        .checked_add(task.claim_buffer)
        .ok_or(CoreError::ArithmeticOverflow)?;
    if earliest_claim_deadline >= task.deadline {
        return Err(CoreError::ClaimBufferInsufficient);
    }
    if agent.claimed_count >= global.max_concurrent_claims {
        return Err(CoreError::MaxConcurrentClaimsExceeded);
    }
    validate_strike_cooldown(agent.last_strike_at, now)?;
    let bundle_mode = required_claim_bundle_mode(
        task.platform,
        task.verification_kind,
        task.requires_approval,
    );
    check_bundle_requirement(bundle_mode, bundle_satisfied)?;
    commit_claim_plan(task, agent, bundle_mode)
}

/// Pure check + state transition plan for `set_payout_to`.
pub fn plan_set_payout_to(
    task: CoreTaskState,
    caller_is_agent: bool,
    target_is_valid: bool,
    route_kind: u8,
) -> Result<CoreTaskState, CoreError> {
    if !caller_is_agent {
        return Err(CoreError::NotTaskAgent);
    }
    match task.status {
        TaskStatusCore::Claimed | TaskStatusCore::Submitted | TaskStatusCore::Approved => {}
        _ => return Err(CoreError::InvalidTaskState),
    }
    if task.has_payout_override {
        return Err(CoreError::PayoutRouteLocked);
    }
    if !target_is_valid {
        return Err(CoreError::InvalidPayoutTarget);
    }
    Ok(CoreTaskState {
        payout_route_kind: route_kind,
        has_payout_override: true,
        ..task
    })
}

/// Pure `P2-01` fallback policy for `finalize_task` / `resolve_challenge`:
/// returns `true` iff a 0-lamport System-owned `payout_to` account may fall back
/// to paying `task.agent`.
pub fn can_fallback_on_closed_payout_vault(
    payout_route_kind: u8,
    payment_amount: u64,
    zero_byte_rent_floor: u64,
) -> bool {
    payout_route_kind != PAYOUT_ROUTE_SYSTEM_WALLET
        || (payment_amount > 0 && payment_amount < zero_byte_rent_floor)
}

fn check_submit_content_len(platform: u8, content_id_len: u64) -> Result<(), CoreError> {
    if (platform == PLATFORM_ONCHAIN_ACTION || platform == PLATFORM_LEAN_PROOF)
        && content_id_len == 0
    {
        return Err(CoreError::InvalidParameter);
    }
    if content_id_len > MAX_CONTENT_ID_LENGTH {
        return Err(CoreError::ContentIdTooLong);
    }
    Ok(())
}

/// Pure check + state transition plan for `submit_work`.
pub fn plan_submit(
    task: CoreTaskState,
    agent: CoreAgentState,
    global: CoreGlobalParams,
    content_id_len: u64,
    caller_is_agent: bool,
    agent_state_matches: bool,
    now: i64,
) -> Result<SubmitPlan, CoreError> {
    if global.paused {
        return Err(CoreError::ProtocolPaused);
    }
    check_submit_content_len(task.platform, content_id_len)?;
    match task.status {
        TaskStatusCore::Claimed => {}
        _ => return Err(CoreError::InvalidTaskState),
    }
    if !caller_is_agent {
        return Err(CoreError::NotTaskAgent);
    }
    let submission_deadline = task
        .deadline
        .checked_sub(task.submit_margin)
        .ok_or(CoreError::ArithmeticOverflow)?;
    if now >= submission_deadline {
        return Err(CoreError::SubmitMarginInsufficient);
    }
    if !agent_state_matches {
        return Err(CoreError::NotTaskAgent);
    }
    if agent.claimed_count == 0 {
        return Err(CoreError::NoActiveClaim);
    }
    let next_claimed = agent
        .claimed_count
        .checked_sub(1)
        .ok_or(CoreError::ArithmeticOverflow)?;
    let next_agent = CoreAgentState {
        claimed_count: next_claimed,
        ..agent
    };
    let next_task = CoreTaskState {
        status: TaskStatusCore::Submitted,
        submitted_at: now,
        ..task
    };
    Ok(SubmitPlan {
        next_task,
        next_agent,
    })
}

/// Validate session permission bitmask and expiry for `submit_work_session`.
pub fn validate_submit_session(session: CoreSessionState, now: i64) -> Result<(), CoreError> {
    check_session_permission(session, SESSION_SUBMIT_WORK_BIT, now)
}

/// Pure check + state transition plan for `submit_work_session`.
pub fn plan_submit_session(
    task: CoreTaskState,
    agent: CoreAgentState,
    session: CoreSessionState,
    global: CoreGlobalParams,
    content_id_len: u64,
    caller_is_agent: bool,
    agent_state_matches: bool,
    now: i64,
) -> Result<SubmitPlan, CoreError> {
    validate_submit_session(session, now)?;
    plan_submit(
        task,
        agent,
        global,
        content_id_len,
        caller_is_agent,
        agent_state_matches,
        now,
    )
}

/// Pure check + state transition plan for `approve_task`.
pub fn plan_approve(
    task: CoreTaskState,
    caller_is_client: bool,
) -> Result<CoreTaskState, CoreError> {
    match task.status {
        TaskStatusCore::Submitted => {}
        _ => return Err(CoreError::InvalidTaskState),
    }
    if task.requires_approval != 1 {
        return Err(CoreError::InvalidTaskState);
    }
    if !caller_is_client {
        return Err(CoreError::NotTaskClient);
    }
    Ok(CoreTaskState {
        status: TaskStatusCore::Approved,
        ..task
    })
}

/// Returns `true` when an `OnChainAction` or unapproved (`requires_approval == 0`)
/// `LeanProof` submission scored `0` and still has enough claim buffer before
/// `deadline` to reopen in-place.
pub fn should_reopen_on_zero_score(task: CoreTaskState, score: u64, now: i64) -> bool {
    (task.platform == PLATFORM_ONCHAIN_ACTION
        || (task.platform == PLATFORM_LEAN_PROOF && task.requires_approval == 0))
        && score == 0
        && now.saturating_add(task.claim_buffer) < task.deadline
}

/// Reset per-submission fields on a `CoreTaskState` back to `TaskStatusCore::Open`
/// while preserving escrow, deadlines, overrides, and platform/kind metadata.
pub fn reopen_task_state(task: CoreTaskState) -> CoreTaskState {
    CoreTaskState {
        status: TaskStatusCore::Open,
        platform: task.platform,
        escrow_lamports: task.escrow_lamports,
        composite_score: 0,
        payment_amount: 0,
        fee_amount: 0,
        deadline: task.deadline,
        submit_margin: task.submit_margin,
        claim_buffer: task.claim_buffer,
        created_at: task.created_at,
        submitted_at: 0,
        verified_at: 0,
        challenge_deadline: 0,
        attestation_delay_override: task.attestation_delay_override,
        challenge_window_override: task.challenge_window_override,
        verification_timeout_override: task.verification_timeout_override,
        requires_approval: task.requires_approval,
        verification_kind: task.verification_kind,
        payout_route_kind: PAYOUT_ROUTE_UNSET_OR_LEGACY,
        has_payout_override: false,
    }
}

fn check_verify_required_status(task: CoreTaskState) -> Result<(), CoreError> {
    if task.requires_approval == 1 {
        match task.status {
            TaskStatusCore::Approved => Ok(()),
            _ => Err(CoreError::InvalidTaskState),
        }
    } else {
        match task.status {
            TaskStatusCore::Submitted => Ok(()),
            _ => Err(CoreError::InvalidTaskState),
        }
    }
}

fn commit_verify_plan(
    task: CoreTaskState,
    global: CoreGlobalParams,
    score: u64,
    now: i64,
) -> Result<VerifyPlan, CoreError> {
    if should_reopen_on_zero_score(task, score, now) {
        return Ok(VerifyPlan {
            reopened: true,
            payment_amount: 0,
            fee_amount: 0,
            client_refund: 0,
            next_task: reopen_task_state(task),
        });
    }
    let split = compute_payout(
        task.escrow_lamports,
        score,
        global.quality_threshold,
        global.protocol_fee_bps,
    )?;
    let challenge_window = effective_i64_override(
        task.challenge_window_override,
        global.challenge_window_seconds,
    );
    let challenge_deadline = now
        .checked_add(challenge_window)
        .ok_or(CoreError::ArithmeticOverflow)?;
    let next_task = CoreTaskState {
        status: TaskStatusCore::Verified,
        composite_score: score,
        payment_amount: split.payment_amount,
        fee_amount: split.fee_amount,
        verified_at: now,
        challenge_deadline,
        ..task
    };
    Ok(VerifyPlan {
        reopened: false,
        payment_amount: split.payment_amount,
        fee_amount: split.fee_amount,
        client_refund: split.client_refund,
        next_task,
    })
}

/// Pure check + state transition plan for `verify_task` (`verification_kind == 0`).
pub fn plan_verify_oracle(
    task: CoreTaskState,
    global: CoreGlobalParams,
    composite_score: u64,
    verification_hash_is_nonzero: bool,
    oracle_authorized_and_signed: bool,
    oracle_is_task_agent: bool,
    now: i64,
) -> Result<VerifyPlan, CoreError> {
    if global.paused {
        return Err(CoreError::ProtocolPaused);
    }
    check_verify_required_status(task)?;
    if task.verification_kind != VERIFICATION_KIND_ORACLE_METRICS {
        return Err(CoreError::VerificationKindMismatch);
    }
    if composite_score > MAX_SCORE {
        return Err(CoreError::ScoreOutOfBounds);
    }
    if task.platform == PLATFORM_ONCHAIN_ACTION
        && composite_score != 0
        && composite_score != MAX_SCORE
    {
        return Err(CoreError::AttestedScoreNotBinary);
    }
    if !verification_hash_is_nonzero {
        return Err(CoreError::InvalidVerificationHash);
    }
    if task.platform == PLATFORM_ONCHAIN_ACTION && !global.devnet_enabled {
        return Err(CoreError::DevnetOnly);
    }
    let attestation_delay = effective_i64_override(
        task.attestation_delay_override,
        global.attestation_delay_seconds,
    );
    let earliest = task
        .submitted_at
        .checked_add(attestation_delay)
        .ok_or(CoreError::ArithmeticOverflow)?;
    let latest = earliest
        .checked_add(global.staleness_window_seconds)
        .ok_or(CoreError::ArithmeticOverflow)?;
    if earliest > latest {
        return Err(CoreError::ArithmeticOverflow);
    }
    if now < earliest || now > latest {
        return Err(CoreError::AttestationStale);
    }
    if !oracle_authorized_and_signed {
        return Err(CoreError::OracleAuthorityMismatch);
    }
    if oracle_is_task_agent {
        return Err(CoreError::ArmsLengthViolation);
    }
    commit_verify_plan(task, global, composite_score, now)
}

/// Pure check + state transition plan for `verify_task_attested` (`verification_kind == 1`).
pub fn plan_verify_attested(
    task: CoreTaskState,
    global: CoreGlobalParams,
    score: u64,
    verification_hash_is_nonzero: bool,
    attester_is_oracle_authority: bool,
    attester_is_task_agent: bool,
    now: i64,
) -> Result<VerifyPlan, CoreError> {
    if global.paused {
        return Err(CoreError::ProtocolPaused);
    }
    check_verify_required_status(task)?;
    if task.verification_kind != VERIFICATION_KIND_DETERMINISTIC_ATTESTED {
        return Err(CoreError::VerificationKindMismatch);
    }
    if !attester_is_oracle_authority {
        return Err(CoreError::OracleAuthorityMismatch);
    }
    if attester_is_task_agent {
        return Err(CoreError::ArmsLengthViolation);
    }
    if score != 0 && score != MAX_SCORE {
        return Err(CoreError::AttestedScoreNotBinary);
    }
    if global.quality_threshold >= MAX_SCORE {
        return Err(CoreError::QualityThresholdTooHighForBinary);
    }
    if !verification_hash_is_nonzero {
        return Err(CoreError::InvalidVerificationHash);
    }
    let eff_timeout = effective_i64_override(
        task.verification_timeout_override,
        global.verification_timeout_seconds,
    );
    if now > task.submitted_at.saturating_add(eff_timeout) {
        return Err(CoreError::VerificationTimeoutExceeded);
    }
    commit_verify_plan(task, global, score, now)
}

/// Composite pure plan for an atomic `M2` Open Competition 1-transaction settlement
/// (`Open -> Claimed -> Submitted -> Verified` with `score == MAX_SCORE`), composing
/// `plan_claim`, `plan_submit`, and `plan_verify_attested`.
pub fn plan_atomic_m2_verify(
    task: CoreTaskState,
    agent: CoreAgentState,
    global: CoreGlobalParams,
    content_id_len: u64,
    score: u64,
    verification_hash_is_nonzero: bool,
    attester_is_oracle_authority: bool,
    attester_is_task_agent: bool,
    now: i64,
) -> Result<AtomicM2VerifyPlan, CoreError> {
    let bundle_mode = required_claim_bundle_mode(
        task.platform,
        task.verification_kind,
        task.requires_approval,
    );
    match bundle_mode {
        ClaimBundleMode::AtomicVerifiedM2 => {}
        _ => return Err(CoreError::InvalidInstructionBundle),
    }
    if score != MAX_SCORE {
        return Err(CoreError::InvalidInstructionBundle);
    }
    let claimed = plan_claim(task, agent, global, now, true)?;
    let submitted = plan_submit(
        claimed.next_task,
        claimed.next_agent,
        global,
        content_id_len,
        true,
        true,
        now,
    )?;
    let verified = plan_verify_attested(
        submitted.next_task,
        global,
        score,
        verification_hash_is_nonzero,
        attester_is_oracle_authority,
        attester_is_task_agent,
        now,
    )?;
    Ok(AtomicM2VerifyPlan {
        payment_amount: verified.payment_amount,
        fee_amount: verified.fee_amount,
        client_refund: verified.client_refund,
        next_task: verified.next_task,
        next_agent: submitted.next_agent,
    })
}

/// Update `AgentState` reputation counters upon above-threshold completion.
pub fn apply_agent_completion_stats(
    agent: CoreAgentState,
    payment_amount: u64,
    composite_score: u64,
) -> Result<CoreAgentState, CoreError> {
    let total_completed = agent
        .total_completed
        .checked_add(1)
        .ok_or(CoreError::ArithmeticOverflow)?;
    let total_earned = agent
        .total_earned
        .checked_add(payment_amount)
        .ok_or(CoreError::ArithmeticOverflow)?;
    let total_score_sum = agent
        .total_score_sum
        .checked_add(composite_score)
        .ok_or(CoreError::ArithmeticOverflow)?;
    Ok(CoreAgentState {
        total_completed,
        total_earned,
        total_score_sum,
        ..agent
    })
}

/// Pure check + state transition plan for `finalize_task`.
///
/// Exempt from `global.paused` (`ISA-CHAIN-3`, 100% parity with EVM
/// `ShillbotEscrow.finalizeTask`) so pausing new protocol activity can never
/// freeze settlement of already-verified tasks past their challenge window.
pub fn plan_finalize(
    task: CoreTaskState,
    _global: CoreGlobalParams,
    now: i64,
    payout_recipient_valid: bool,
) -> Result<FinalizePlan, CoreError> {
    match task.status {
        TaskStatusCore::Verified => {}
        _ => return Err(CoreError::InvalidTaskState),
    }
    if now <= task.challenge_deadline {
        return Err(CoreError::ChallengeWindowOpen);
    }
    if !payout_recipient_valid {
        return Err(CoreError::NotTaskAgent);
    }
    let total_out = task
        .payment_amount
        .checked_add(task.fee_amount)
        .ok_or(CoreError::ArithmeticOverflow)?;
    if total_out > task.escrow_lamports {
        return Err(CoreError::PaymentExceedsEscrow);
    }
    let remainder = task
        .escrow_lamports
        .checked_sub(total_out)
        .ok_or(CoreError::ArithmeticOverflow)?;
    let next_task = CoreTaskState {
        status: TaskStatusCore::Finalized,
        ..task
    };
    Ok(FinalizePlan {
        next_task,
        to_agent: task.payment_amount,
        to_treasury: task.fee_amount,
        to_client: remainder,
        escrow_released: task.escrow_lamports,
        should_update_agent_stats: task.payment_amount > 0,
    })
}

/// Pure check + state transition plan for `challenge_task`.
///
/// Exempt from `global.paused` (`ISA-CHAIN-3`, 100% parity with EVM
/// `ShillbotEscrow.challengeTask`) so pausing the protocol can never silence
/// disputes against fraudulent verifications during an open challenge window.
pub fn plan_challenge(
    task: CoreTaskState,
    global: CoreGlobalParams,
    is_client_challenge: bool,
    now: i64,
) -> Result<ChallengePlan, CoreError> {
    match task.status {
        TaskStatusCore::Verified => {}
        _ => return Err(CoreError::InvalidTaskState),
    }
    if now >= task.challenge_deadline {
        return Err(CoreError::ChallengeWindowClosed);
    }
    if global.challenge_bond_multiplier_bps > u8::MAX as u16 {
        return Err(CoreError::ArithmeticOverflow);
    }
    #[allow(clippy::cast_possible_truncation)]
    let multiplier = global.challenge_bond_multiplier_bps as u8;
    let bond_lamports = compute_challenge_bond(task.escrow_lamports, multiplier)?;
    let challenge = CoreChallengeState {
        bond_lamports,
        is_client_challenge,
        created_at: now,
        resolved: false,
        challenger_won: false,
    };
    let next_task = CoreTaskState {
        status: TaskStatusCore::Disputed,
        ..task
    };
    Ok(ChallengePlan {
        next_task,
        challenge,
        bond_inflow: bond_lamports,
    })
}

fn check_authority_dispute_window(
    created_at: i64,
    dispute_resolution_window_seconds: i64,
    now: i64,
) -> Result<(), CoreError> {
    if dispute_resolution_window_seconds <= 0 {
        return Ok(());
    }
    let resolution_deadline = created_at
        .checked_add(dispute_resolution_window_seconds)
        .ok_or(CoreError::ArithmeticOverflow)?;
    if now > resolution_deadline {
        return Err(CoreError::ChallengeWindowClosed);
    }
    Ok(())
}

/// Pure check + state transition plan for `resolve_challenge` (authority adjudication).
pub fn plan_resolve_challenge(
    task: CoreTaskState,
    challenge: CoreChallengeState,
    global: CoreGlobalParams,
    challenger_won: bool,
    caller_is_authority: bool,
    challenge_matches_task: bool,
    payout_recipient_valid: bool,
    now: i64,
) -> Result<ResolveChallengePlan, CoreError> {
    match task.status {
        TaskStatusCore::Disputed => {}
        _ => return Err(CoreError::InvalidTaskState),
    }
    if !caller_is_authority {
        return Err(CoreError::NotAuthority);
    }
    if !challenge_matches_task || challenge.resolved {
        return Err(CoreError::InvalidTaskState);
    }
    check_authority_dispute_window(
        challenge.created_at,
        global.dispute_resolution_window_seconds,
        now,
    )?;

    let next_task = CoreTaskState {
        status: TaskStatusCore::Resolved,
        ..task
    };
    let next_challenge = CoreChallengeState {
        resolved: true,
        challenger_won,
        ..challenge
    };

    if challenger_won {
        Ok(ResolveChallengePlan {
            next_task,
            next_challenge,
            escrow_to_agent: 0,
            escrow_to_treasury: 0,
            escrow_to_client: task.escrow_lamports,
            escrow_released: task.escrow_lamports,
            bond_to_agent: 0,
            bond_to_treasury: 0,
            bond_to_challenger: challenge.bond_lamports,
            bond_released: challenge.bond_lamports,
            bond_slashed: 0,
            should_update_agent_stats: false,
            should_bump_challenges_lost: true,
        })
    } else {
        if !payout_recipient_valid {
            return Err(CoreError::NotTaskAgent);
        }
        let total_out = task
            .payment_amount
            .checked_add(task.fee_amount)
            .ok_or(CoreError::ArithmeticOverflow)?;
        let remainder = task
            .escrow_lamports
            .checked_sub(total_out)
            .ok_or(CoreError::ArithmeticOverflow)?;
        let slash = compute_bond_slash(challenge.bond_lamports, global.bond_slash_treasury_bps)?;
        Ok(ResolveChallengePlan {
            next_task,
            next_challenge,
            escrow_to_agent: task.payment_amount,
            escrow_to_treasury: task.fee_amount,
            escrow_to_client: remainder,
            escrow_released: task.escrow_lamports,
            bond_to_agent: slash.agent_share,
            bond_to_treasury: slash.treasury_share,
            bond_to_challenger: 0,
            bond_released: challenge.bond_lamports,
            bond_slashed: challenge.bond_lamports,
            should_update_agent_stats: task.payment_amount > 0,
            should_bump_challenges_lost: false,
        })
    }
}

/// Pure check + state transition plan for `resolve_challenge_default`
/// (permissionless liveness crank once the dispute window expires).
pub fn plan_resolve_challenge_default(
    task: CoreTaskState,
    challenge: CoreChallengeState,
    global: CoreGlobalParams,
    challenge_matches_task: bool,
    payout_recipient_valid: bool,
    now: i64,
) -> Result<ResolveChallengePlan, CoreError> {
    match task.status {
        TaskStatusCore::Disputed => {}
        _ => return Err(CoreError::InvalidTaskState),
    }
    if !challenge_matches_task || challenge.resolved {
        return Err(CoreError::InvalidTaskState);
    }
    if global.dispute_resolution_window_seconds <= 0 {
        return Err(CoreError::DisputeWindowDisabled);
    }
    let resolution_deadline = challenge
        .created_at
        .checked_add(global.dispute_resolution_window_seconds)
        .ok_or(CoreError::ArithmeticOverflow)?;
    if now <= resolution_deadline {
        return Err(CoreError::DisputeWindowStillOpen);
    }
    if !payout_recipient_valid {
        return Err(CoreError::NotTaskAgent);
    }
    let total_out = task
        .payment_amount
        .checked_add(task.fee_amount)
        .ok_or(CoreError::ArithmeticOverflow)?;
    if total_out > task.escrow_lamports {
        return Err(CoreError::PaymentExceedsEscrow);
    }
    let remainder = task
        .escrow_lamports
        .checked_sub(total_out)
        .ok_or(CoreError::ArithmeticOverflow)?;

    let next_task = CoreTaskState {
        status: TaskStatusCore::Resolved,
        ..task
    };
    let next_challenge = CoreChallengeState {
        resolved: true,
        challenger_won: false,
        ..challenge
    };
    Ok(ResolveChallengePlan {
        next_task,
        next_challenge,
        escrow_to_agent: task.payment_amount,
        escrow_to_treasury: task.fee_amount,
        escrow_to_client: remainder,
        escrow_released: task.escrow_lamports,
        bond_to_agent: 0,
        bond_to_treasury: 0,
        bond_to_challenger: challenge.bond_lamports,
        bond_released: challenge.bond_lamports,
        bond_slashed: 0,
        should_update_agent_stats: task.payment_amount > 0,
        should_bump_challenges_lost: false,
    })
}

/// Pure check + state transition plan for `expire_task`.
pub fn plan_expire(
    task: CoreTaskState,
    global: CoreGlobalParams,
    now: i64,
) -> Result<ExpirePlan, CoreError> {
    let decrement_agent_claimed_count = match task.status {
        TaskStatusCore::Open => {
            if now <= task.deadline {
                return Err(CoreError::DeadlineExpired);
            }
            false
        }
        TaskStatusCore::Claimed => {
            if now <= task.deadline {
                return Err(CoreError::DeadlineExpired);
            }
            true
        }
        TaskStatusCore::Submitted | TaskStatusCore::Approved => {
            let verification_timeout = effective_i64_override(
                task.verification_timeout_override,
                global.verification_timeout_seconds,
            );
            let verification_deadline = task
                .submitted_at
                .checked_add(verification_timeout)
                .ok_or(CoreError::ArithmeticOverflow)?;
            if now <= verification_deadline {
                return Err(CoreError::VerificationTimeoutNotReached);
            }
            false
        }
        _ => return Err(CoreError::InvalidTaskState),
    };
    let next_task = CoreTaskState {
        status: TaskStatusCore::Expired,
        ..task
    };
    Ok(ExpirePlan {
        next_task,
        escrow_to_client: task.escrow_lamports,
        decrement_agent_claimed_count,
    })
}

/// Returns `true` iff a task status is eligible for authority `emergency_return`
/// (`Open` and `Claimed` only — never post-submission states).
pub fn is_emergency_returnable_status(status: TaskStatusCore) -> bool {
    matches!(status, TaskStatusCore::Open | TaskStatusCore::Claimed)
}

/// Pure check + state transition plan for `emergency_return` on a single task.
pub fn plan_emergency_return(
    task: CoreTaskState,
    caller_is_authority: bool,
    client_matches: bool,
    task_account_lamports: u64,
) -> Result<EmergencyReturnPlan, CoreError> {
    if !caller_is_authority {
        return Err(CoreError::NotAuthority);
    }
    if !is_emergency_returnable_status(task.status) {
        return Err(CoreError::InvalidTaskState);
    }
    if !client_matches {
        return Err(CoreError::NotTaskClient);
    }
    let decrement_agent_claimed_count = matches!(task.status, TaskStatusCore::Claimed);
    let next_task = CoreTaskState {
        status: TaskStatusCore::EmergencyReturned,
        ..task
    };
    Ok(EmergencyReturnPlan {
        next_task,
        lamports_to_client: task_account_lamports,
        decrement_agent_claimed_count,
    })
}

/// Pure validation for `close_agent_state`.
///
/// Matches `ClientState` permanence once used (`ISA-CHAIN-4`): rejects closing
/// whenever `agent.total_tasks_claimed != 0` so an agent can never close its
/// `AgentState` PDA between `submit_work` and `verify_task*`/`resolve_challenge`
/// to wipe `T1-07` strike cooldowns or permanent `total_challenges_lost` slashes.
pub fn plan_close_agent_state(
    agent: CoreAgentState,
    caller_is_agent: bool,
    now: i64,
) -> Result<(), CoreError> {
    if !caller_is_agent {
        return Err(CoreError::NotTaskAgent);
    }
    if agent.claimed_count != 0 {
        return Err(CoreError::AgentStateHasActiveClaims);
    }
    if agent.total_challenges_lost != 0 {
        return Err(CoreError::InvalidTaskState);
    }
    if agent.total_tasks_claimed != 0 {
        return Err(CoreError::InvalidTaskState);
    }
    validate_strike_cooldown(agent.last_strike_at, now)
}

/// Pure check + state initialization plan for `create_session`.
pub fn plan_create_session(
    allowed_instructions: u8,
    duration_seconds: i64,
    is_self_delegation: bool,
    now: i64,
) -> Result<CoreSessionState, CoreError> {
    if allowed_instructions == 0 || allowed_instructions > SESSION_DEFINED_BITS {
        return Err(CoreError::InvalidSessionDelegate);
    }
    if duration_seconds <= 0 {
        return Err(CoreError::InvalidParameter);
    }
    if is_self_delegation {
        return Err(CoreError::InvalidSessionDelegate);
    }
    let expires_at = now
        .checked_add(duration_seconds)
        .ok_or(CoreError::ArithmeticOverflow)?;
    Ok(CoreSessionState {
        allowed_instructions,
        expires_at,
    })
}

#[cfg(test)]
extern crate std;

#[cfg(test)]
#[allow(clippy::arithmetic_side_effects)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use std::vec;

    fn sample_global() -> CoreGlobalParams {
        CoreGlobalParams {
            protocol_fee_bps: 1_000,
            quality_threshold: 200_000,
            challenge_window_seconds: 86_400,
            verification_timeout_seconds: 1_209_600,
            attestation_delay_seconds: 86_400,
            staleness_window_seconds: 86_400,
            max_concurrent_claims: 5,
            challenge_bond_multiplier_bps: 2,
            bond_slash_treasury_bps: 5_000,
            paused: false,
            paused_platforms: 0,
            rate_limit_window_seconds: 3_600,
            max_tasks_per_rate_window: 10,
            dispute_resolution_window_seconds: 604_800,
            devnet_enabled: false,
        }
    }

    fn fresh_agent() -> CoreAgentState {
        CoreAgentState {
            claimed_count: 0,
            total_completed: 0,
            total_earned: 0,
            total_score_sum: 0,
            total_tasks_claimed: 0,
            total_challenges_lost: 0,
            last_strike_at: 0,
        }
    }

    fn fresh_client_rate() -> CoreClientRateState {
        CoreClientRateState {
            is_initialized: false,
            window_start_ts: 0,
            tasks_in_window: 0,
            total_tasks_created: 0,
        }
    }

    #[test]
    fn payout_and_bond_math_conserve_lamports_and_enforce_bounds() {
        let p0 = compute_payout(1_000_000, 199_999, 200_000, 1_000).unwrap();
        assert_eq!(
            p0,
            PayoutSplit {
                payment_amount: 0,
                fee_amount: 0,
                client_refund: 1_000_000
            }
        );

        let p_eq = compute_payout(1_000_000, 200_000, 200_000, 1_000).unwrap();
        assert_eq!(p_eq.payment_amount, 0);
        assert_eq!(p_eq.fee_amount, 0);
        assert_eq!(p_eq.client_refund, 1_000_000);

        let p_mid = compute_payout(1_000_000, 600_000, 200_000, 1_000).unwrap();
        assert_eq!(p_mid.payment_amount, 450_000);
        assert_eq!(p_mid.fee_amount, 50_000);
        assert_eq!(p_mid.client_refund, 500_000);

        // Threshold == MAX_SCORE safely pays 0 and refunds 100% without div-by-zero
        let p_top_thresh = compute_payout(1_000_000, MAX_SCORE, MAX_SCORE, 1_000).unwrap();
        assert_eq!(p_top_thresh.payment_amount, 0);
        assert_eq!(p_top_thresh.fee_amount, 0);
        assert_eq!(p_top_thresh.client_refund, 1_000_000);

        // u64::MAX escrow without overflow + exact conservation
        let p_max = compute_payout(u64::MAX, MAX_SCORE, 0, MAX_PROTOCOL_FEE_BPS).unwrap();
        assert_eq!(
            u128::from(p_max.payment_amount)
                .checked_add(u128::from(p_max.fee_amount))
                .unwrap()
                .checked_add(u128::from(p_max.client_refund))
                .unwrap(),
            u128::from(u64::MAX)
        );

        assert_eq!(
            compute_payout(1_000_000, MAX_SCORE.checked_add(1).unwrap(), 200_000, 1_000),
            Err(CoreError::ScoreOutOfBounds)
        );
        assert_eq!(
            compute_payout(1_000_000, 500_000, MAX_SCORE.checked_add(1).unwrap(), 1_000),
            Err(CoreError::ScoreOutOfBounds)
        );
        assert_eq!(
            compute_payout(1_000_000, 500_000, 200_000, 2_501),
            Err(CoreError::ArithmeticOverflow)
        );

        assert_eq!(
            compute_challenge_bond(500_000, 1),
            Err(CoreError::InsufficientBond)
        );
        assert_eq!(
            compute_challenge_bond(500_000, 11),
            Err(CoreError::InsufficientBond)
        );
        assert_eq!(compute_challenge_bond(500_000, 2).unwrap(), 1_000_000);
        assert_eq!(compute_challenge_bond(500_000, 10).unwrap(), 5_000_000);
        assert_eq!(
            compute_challenge_bond(u64::MAX, 2),
            Err(CoreError::ArithmeticOverflow)
        );

        assert_eq!(
            compute_bond_slash(0, 5_000),
            Err(CoreError::InsufficientBond)
        );
        for bond in [1u64, 999, 1_000_001, 10_000_000, u64::MAX] {
            for bps in [0u16, 1, 3_333, 5_000, 9_999, 10_000] {
                let s = compute_bond_slash(bond, bps).unwrap();
                assert_eq!(s.agent_share.checked_add(s.treasury_share).unwrap(), bond);
            }
        }
    }

    #[test]
    fn update_params_and_create_task_guards_enforce_all_bounds() {
        // Valid update_params
        assert!(validate_update_params(
            500, 200_000, 86_400, 1_209_600, 86_400, 86_400, 5, 2, 5_000, 3_600, 10, 604_800,
        )
        .is_ok());

        // Fee out of [100, 2500]
        assert_eq!(
            validate_update_params(
                99, 200_000, 86_400, 1_209_600, 86_400, 86_400, 5, 2, 5_000, 3_600, 10, 0
            ),
            Err(CoreError::ProtocolFeeBoundsExceeded)
        );
        assert_eq!(
            validate_update_params(
                2_501, 200_000, 86_400, 1_209_600, 86_400, 86_400, 5, 2, 5_000, 3_600, 10, 0
            ),
            Err(CoreError::ProtocolFeeBoundsExceeded)
        );
        // Threshold == MAX_SCORE rejected
        assert_eq!(
            validate_update_params(
                500, MAX_SCORE, 86_400, 1_209_600, 86_400, 86_400, 5, 2, 5_000, 3_600, 10, 0
            ),
            Err(CoreError::QualityThresholdBoundsExceeded)
        );
        // Timeout ordering violated
        assert_eq!(
            validate_update_params(
                500, 200_000, 86_400, 172_800, 86_400, 86_400, 5, 2, 5_000, 3_600, 10, 0
            ),
            Err(CoreError::InvalidTimeoutOrdering)
        );
        // Dispute window nonzero out of bounds
        assert_eq!(
            validate_update_params(
                500, 200_000, 86_400, 1_209_600, 86_400, 86_400, 5, 2, 5_000, 3_600, 10, 3_599
            ),
            Err(CoreError::InvalidParameter)
        );

        // Create task checks: paused protocol, paused platform, unknown platform, rate limit
        let mut g = sample_global();
        let now = 1_700_000_000i64;
        let deadline = now.checked_add(100_000).unwrap();

        g.paused = true;
        assert_eq!(
            plan_create_task(
                g,
                fresh_client_rate(),
                9,
                true,
                deadline,
                600,
                1_200,
                1_000_000,
                0,
                0,
                0,
                false,
                0,
                now
            ),
            Err(CoreError::ProtocolPaused)
        );
        g.paused = false;

        assert_eq!(
            plan_create_task(
                g,
                fresh_client_rate(),
                12,
                true,
                deadline,
                600,
                1_200,
                1_000_000,
                0,
                0,
                0,
                false,
                0,
                now
            ),
            Err(CoreError::InvalidPlatform)
        );

        g.paused_platforms = platform_bit_mask(9).unwrap();
        assert_eq!(
            plan_create_task(
                g,
                fresh_client_rate(),
                9,
                true,
                deadline,
                600,
                1_200,
                1_000_000,
                0,
                0,
                0,
                false,
                0,
                now
            ),
            Err(CoreError::PlatformPaused)
        );
        g.paused_platforms = 0;

        // Sliding window rate limit enforcement + window expiry reset
        g.max_tasks_per_rate_window = 2;
        let c1 = plan_create_task(
            g,
            fresh_client_rate(),
            9,
            true,
            deadline,
            600,
            1_200,
            1_000_000,
            0,
            0,
            0,
            false,
            0,
            now,
        )
        .unwrap();
        let c2 = plan_create_task(
            g,
            c1.client_rate,
            9,
            true,
            deadline,
            600,
            1_200,
            1_000_000,
            0,
            0,
            0,
            false,
            0,
            now.checked_add(10).unwrap(),
        )
        .unwrap();
        assert_eq!(
            plan_create_task(
                g,
                c2.client_rate,
                9,
                true,
                deadline,
                600,
                1_200,
                1_000_000,
                0,
                0,
                0,
                false,
                0,
                now.checked_add(20).unwrap()
            ),
            Err(CoreError::RateLimitExceeded)
        );
        let c3 = plan_create_task(
            g,
            c2.client_rate,
            9,
            true,
            deadline,
            600,
            1_200,
            1_000_000,
            0,
            0,
            0,
            false,
            0,
            now.checked_add(g.rate_limit_window_seconds).unwrap(),
        )
        .unwrap();
        assert_eq!(c3.client_rate.tasks_in_window, 1);
        assert_eq!(c3.client_rate.total_tasks_created, 3);
    }

    #[test]
    fn full_oracle_lifecycle_with_approval_and_finalize_conserves_escrow() {
        let g = sample_global();
        let now = 1_700_000_000i64;
        let deadline = now.checked_add(100_000).unwrap();

        let created = plan_create_task(
            g,
            fresh_client_rate(),
            9, // Website
            true,
            deadline,
            3_600,
            14_400,
            10_000_000,
            0,
            0,
            0,
            true,
            VERIFICATION_KIND_ORACLE_METRICS,
            now,
        )
        .unwrap();
        assert_eq!(created.task.status, TaskStatusCore::Open);
        assert_eq!(created.client_rate.tasks_in_window, 1);

        let claimed = plan_claim(created.task, fresh_agent(), g, now, false).unwrap();
        assert_eq!(claimed.bundle_mode, ClaimBundleMode::Standalone);
        assert_eq!(claimed.next_task.status, TaskStatusCore::Claimed);
        assert_eq!(claimed.next_agent.claimed_count, 1);
        assert_eq!(claimed.next_agent.total_tasks_claimed, 1);

        // Route payout while Claimed (one-shot lock)
        let routed =
            plan_set_payout_to(claimed.next_task, true, true, PAYOUT_ROUTE_EXTENSION_CREDIT)
                .unwrap();
        assert!(routed.has_payout_override);
        assert_eq!(
            plan_set_payout_to(routed, true, true, PAYOUT_ROUTE_SYSTEM_WALLET),
            Err(CoreError::PayoutRouteLocked)
        );

        let submit_ts = now.checked_add(1_000).unwrap();
        let submitted =
            plan_submit(routed, claimed.next_agent, g, 32, true, true, submit_ts).unwrap();
        assert_eq!(submitted.next_task.status, TaskStatusCore::Submitted);
        assert_eq!(submitted.next_agent.claimed_count, 0);

        // Requires approval -> verify before approve fails
        let verify_ts = submit_ts.checked_add(g.attestation_delay_seconds).unwrap();
        assert_eq!(
            plan_verify_oracle(
                submitted.next_task,
                g,
                MAX_SCORE,
                true,
                true,
                false,
                verify_ts
            ),
            Err(CoreError::InvalidTaskState)
        );

        // Non-client cannot approve
        assert_eq!(
            plan_approve(submitted.next_task, false),
            Err(CoreError::NotTaskClient)
        );
        let approved = plan_approve(submitted.next_task, true).unwrap();
        assert_eq!(approved.status, TaskStatusCore::Approved);

        // Too early / too late staleness rejected
        assert_eq!(
            plan_verify_oracle(
                approved,
                g,
                MAX_SCORE,
                true,
                true,
                false,
                verify_ts.checked_sub(1).unwrap()
            ),
            Err(CoreError::AttestationStale)
        );
        assert_eq!(
            plan_verify_oracle(
                approved,
                g,
                MAX_SCORE,
                true,
                true,
                false,
                verify_ts
                    .checked_add(g.staleness_window_seconds)
                    .unwrap()
                    .checked_add(1)
                    .unwrap()
            ),
            Err(CoreError::AttestationStale)
        );

        // CHAIN-8: oracle/authority matching task.agent MUST reject ArmsLengthViolation
        assert_eq!(
            plan_verify_oracle(approved, g, 600_000, true, true, true, verify_ts),
            Err(CoreError::ArmsLengthViolation)
        );

        let verified =
            plan_verify_oracle(approved, g, 600_000, true, true, false, verify_ts).unwrap();
        assert!(!verified.reopened);
        assert_eq!(verified.next_task.status, TaskStatusCore::Verified);
        assert_eq!(verified.payment_amount, 4_500_000);
        assert_eq!(verified.fee_amount, 500_000);
        assert_eq!(verified.client_refund, 5_000_000);

        // Cannot set payout route after Verified
        assert_eq!(
            plan_set_payout_to(verified.next_task, true, true, PAYOUT_ROUTE_SYSTEM_WALLET),
            Err(CoreError::InvalidTaskState)
        );

        // Finalize at challenge_deadline fails (strict >), succeeds at +1
        assert_eq!(
            plan_finalize(
                verified.next_task,
                g,
                verified.next_task.challenge_deadline,
                true
            ),
            Err(CoreError::ChallengeWindowOpen)
        );
        let fin = plan_finalize(
            verified.next_task,
            g,
            verified
                .next_task
                .challenge_deadline
                .checked_add(1)
                .unwrap(),
            true,
        )
        .unwrap();
        assert_eq!(fin.next_task.status, TaskStatusCore::Finalized);
        assert_eq!(
            fin.to_agent
                .checked_add(fin.to_treasury)
                .unwrap()
                .checked_add(fin.to_client)
                .unwrap(),
            fin.escrow_released
        );
        assert!(fin.should_update_agent_stats);

        let updated_agent =
            apply_agent_completion_stats(submitted.next_agent, fin.to_agent, 600_000).unwrap();
        assert_eq!(updated_agent.total_completed, 1);
        assert_eq!(updated_agent.total_earned, 4_500_000);
        assert_eq!(updated_agent.total_score_sum, 600_000);

        // Terminal Finalized rejects re-finalize, challenge, expire, emergency_return
        assert_eq!(
            plan_finalize(
                fin.next_task,
                g,
                verified
                    .next_task
                    .challenge_deadline
                    .checked_add(10)
                    .unwrap(),
                true
            ),
            Err(CoreError::InvalidTaskState)
        );
        assert_eq!(
            plan_challenge(fin.next_task, g, false, verify_ts),
            Err(CoreError::InvalidTaskState)
        );
        assert_eq!(
            plan_expire(fin.next_task, g, deadline.checked_add(10_000_000).unwrap()),
            Err(CoreError::InvalidTaskState)
        );
        assert_eq!(
            plan_emergency_return(fin.next_task, true, true, 10_000_000),
            Err(CoreError::InvalidTaskState)
        );
    }

    #[test]
    fn m2_atomic_open_competition_and_score_zero_reopen_with_strike_cooldown() {
        let g = sample_global();
        let now = 1_700_000_000i64;
        let deadline = now.checked_add(50_000).unwrap();

        let created = plan_create_task(
            g,
            fresh_client_rate(),
            PLATFORM_LEAN_PROOF,
            true,
            deadline,
            600,
            1_200,
            5_000_000,
            0,
            3_600,
            0,
            false,
            VERIFICATION_KIND_DETERMINISTIC_ATTESTED,
            now,
        )
        .unwrap();

        // Bare claim on M2 task without bundle fails
        assert_eq!(
            plan_claim(created.task, fresh_agent(), g, now, false),
            Err(CoreError::InvalidInstructionBundle)
        );

        // Arms-length check: attester cannot be task agent
        assert_eq!(
            plan_atomic_m2_verify(
                created.task,
                fresh_agent(),
                g,
                64,
                MAX_SCORE,
                true,
                true,
                true,
                now,
            ),
            Err(CoreError::ArmsLengthViolation)
        );

        // Atomic M2 1-tx transition Open -> Verified keeps agent.claimed_count net-unchanged (0 -> 1 -> 0)
        let m2 = plan_atomic_m2_verify(
            created.task,
            fresh_agent(),
            g,
            64,
            MAX_SCORE,
            true,
            true,
            false,
            now,
        )
        .unwrap();
        assert_eq!(m2.next_task.status, TaskStatusCore::Verified);
        assert_eq!(m2.next_agent.claimed_count, 0);
        assert_eq!(m2.next_agent.total_tasks_claimed, 1);
        assert_eq!(
            m2.payment_amount
                .checked_add(m2.fee_amount)
                .unwrap()
                .checked_add(m2.client_refund)
                .unwrap(),
            created.task.escrow_lamports
        );

        // Score-0 on submitted OnChainAction while claimable reopens to Open
        let oc = plan_create_task(
            g,
            fresh_client_rate(),
            PLATFORM_ONCHAIN_ACTION,
            true,
            deadline,
            600,
            1_200,
            MIN_CAMPAIGN_ESCROW_LAMPORTS,
            60,
            900,
            0,
            false,
            VERIFICATION_KIND_DETERMINISTIC_ATTESTED,
            now,
        )
        .unwrap()
        .task;
        let cl = plan_claim(oc, fresh_agent(), g, now, true).unwrap();
        let sub = plan_submit(cl.next_task, cl.next_agent, g, 20, true, true, now).unwrap();
        let reopened = plan_verify_attested(sub.next_task, g, 0, true, true, false, now).unwrap();
        assert!(reopened.reopened);
        assert_eq!(reopened.next_task.status, TaskStatusCore::Open);
        assert_eq!(
            reopened.next_task.escrow_lamports,
            MIN_CAMPAIGN_ESCROW_LAMPORTS
        );

        // Struck agent blocked during 60s cooldown, allowed at +60s
        let mut struck_agent = sub.next_agent;
        struck_agent.last_strike_at = now;
        assert_eq!(
            plan_claim(
                reopened.next_task,
                struck_agent,
                g,
                now.checked_add(59).unwrap(),
                true
            ),
            Err(CoreError::StrikeCooldownActive)
        );
        assert!(plan_claim(
            reopened.next_task,
            struck_agent,
            g,
            now.checked_add(60).unwrap(),
            true
        )
        .is_ok());
    }

    #[test]
    fn challenge_and_dispute_resolution_partition_timeline_and_conserve_both_pdas() {
        let g = sample_global();
        let now = 1_700_000_000i64;
        let verified_task = CoreTaskState {
            status: TaskStatusCore::Verified,
            platform: 9,
            escrow_lamports: 10_000_000,
            composite_score: MAX_SCORE,
            payment_amount: 9_000_000,
            fee_amount: 1_000_000,
            deadline: now.checked_add(100_000).unwrap(),
            submit_margin: 3_600,
            claim_buffer: 14_400,
            created_at: now.checked_sub(10_000).unwrap(),
            submitted_at: now.checked_sub(5_000).unwrap(),
            verified_at: now,
            challenge_deadline: now.checked_add(86_400).unwrap(),
            attestation_delay_override: 0,
            challenge_window_override: 0,
            verification_timeout_override: 0,
            requires_approval: 0,
            verification_kind: 0,
            payout_route_kind: 0,
            has_payout_override: false,
        };

        assert_eq!(
            plan_challenge(verified_task, g, true, verified_task.challenge_deadline),
            Err(CoreError::ChallengeWindowClosed)
        );
        let ch = plan_challenge(
            verified_task,
            g,
            true,
            verified_task.challenge_deadline.checked_sub(1).unwrap(),
        )
        .unwrap();
        assert_eq!(ch.next_task.status, TaskStatusCore::Disputed);
        assert_eq!(ch.bond_inflow, 20_000_000);

        let res_deadline = ch
            .challenge
            .created_at
            .checked_add(g.dispute_resolution_window_seconds)
            .unwrap();

        // At exact boundary `res_deadline`: authority CAN resolve, default crank CANNOT
        assert_eq!(
            plan_resolve_challenge_default(ch.next_task, ch.challenge, g, true, true, res_deadline),
            Err(CoreError::DisputeWindowStillOpen)
        );
        let agent_won = plan_resolve_challenge(
            ch.next_task,
            ch.challenge,
            g,
            false,
            true,
            true,
            true,
            res_deadline,
        )
        .unwrap();
        assert_eq!(agent_won.next_task.status, TaskStatusCore::Resolved);
        assert_eq!(
            agent_won
                .escrow_to_agent
                .checked_add(agent_won.escrow_to_treasury)
                .unwrap()
                .checked_add(agent_won.escrow_to_client)
                .unwrap(),
            agent_won.escrow_released
        );
        assert_eq!(
            agent_won
                .bond_to_agent
                .checked_add(agent_won.bond_to_treasury)
                .unwrap()
                .checked_add(agent_won.bond_to_challenger)
                .unwrap(),
            agent_won.bond_released
        );
        assert_eq!(agent_won.bond_slashed, 20_000_000);

        // Challenger won conserves both PDAs
        let ch_won = plan_resolve_challenge(
            ch.next_task,
            ch.challenge,
            g,
            true,
            true,
            true,
            false,
            res_deadline,
        )
        .unwrap();
        assert_eq!(ch_won.escrow_to_client, 10_000_000);
        assert_eq!(ch_won.bond_to_challenger, 20_000_000);
        assert_eq!(ch_won.bond_slashed, 0);
        assert!(ch_won.should_bump_challenges_lost);

        // Already-resolved challenge rejected
        assert_eq!(
            plan_resolve_challenge(
                ch.next_task,
                ch_won.next_challenge,
                g,
                true,
                true,
                true,
                false,
                res_deadline,
            ),
            Err(CoreError::InvalidTaskState)
        );

        // At `res_deadline + 1`: authority CANNOT resolve, permissionless default crank CAN
        let past_deadline = res_deadline.checked_add(1).unwrap();
        assert_eq!(
            plan_resolve_challenge(
                ch.next_task,
                ch.challenge,
                g,
                false,
                true,
                true,
                true,
                past_deadline,
            ),
            Err(CoreError::ChallengeWindowClosed)
        );
        let def_res = plan_resolve_challenge_default(
            ch.next_task,
            ch.challenge,
            g,
            true,
            true,
            past_deadline,
        )
        .unwrap();
        assert_eq!(def_res.next_task.status, TaskStatusCore::Resolved);
        assert_eq!(def_res.escrow_to_agent, 9_000_000);
        assert_eq!(def_res.escrow_to_treasury, 1_000_000);
        assert_eq!(def_res.bond_to_challenger, 20_000_000);
        assert_eq!(def_res.bond_slashed, 0);

        // Disabled dispute window (0): authority has no timeout, default crank returns DisputeWindowDisabled
        let mut g_no_win = g;
        g_no_win.dispute_resolution_window_seconds = 0;
        assert_eq!(
            plan_resolve_challenge_default(
                ch.next_task,
                ch.challenge,
                g_no_win,
                true,
                true,
                past_deadline,
            ),
            Err(CoreError::DisputeWindowDisabled)
        );
        assert!(plan_resolve_challenge(
            ch.next_task,
            ch.challenge,
            g_no_win,
            false,
            true,
            true,
            true,
            past_deadline,
        )
        .is_ok());
    }

    #[test]
    fn expire_emergency_return_session_fallback_and_close_agent_guards() {
        let g = sample_global();
        let now = 1_700_000_000i64;
        let deadline = now.checked_add(10_000).unwrap();

        let open_task = plan_create_task(
            g,
            fresh_client_rate(),
            9,
            true,
            deadline,
            600,
            1_200,
            1_000_000,
            0,
            0,
            0,
            false,
            0,
            now,
        )
        .unwrap()
        .task;

        assert_eq!(
            plan_expire(open_task, g, deadline),
            Err(CoreError::DeadlineExpired)
        );
        let exp_open = plan_expire(open_task, g, deadline.checked_add(1).unwrap()).unwrap();
        assert_eq!(exp_open.next_task.status, TaskStatusCore::Expired);
        assert_eq!(exp_open.escrow_to_client, 1_000_000);
        assert!(!exp_open.decrement_agent_claimed_count);

        let cl = plan_claim(open_task, fresh_agent(), g, now, false).unwrap();
        let exp_cl = plan_expire(cl.next_task, g, deadline.checked_add(1).unwrap()).unwrap();
        assert!(exp_cl.decrement_agent_claimed_count);

        let sub = plan_submit(cl.next_task, cl.next_agent, g, 10, true, true, now).unwrap();
        let v_deadline = now.checked_add(g.verification_timeout_seconds).unwrap();
        assert_eq!(
            plan_expire(sub.next_task, g, v_deadline),
            Err(CoreError::VerificationTimeoutNotReached)
        );
        let exp_sub = plan_expire(sub.next_task, g, v_deadline.checked_add(1).unwrap()).unwrap();
        assert!(!exp_sub.decrement_agent_claimed_count);

        assert!(plan_emergency_return(open_task, true, true, 2_000_000).is_ok());
        let er_cl = plan_emergency_return(cl.next_task, true, true, 2_000_000).unwrap();
        assert!(er_cl.decrement_agent_claimed_count);
        assert_eq!(er_cl.next_task.status, TaskStatusCore::EmergencyReturned);
        assert_eq!(
            plan_emergency_return(sub.next_task, true, true, 2_000_000),
            Err(CoreError::InvalidTaskState)
        );

        // Closed payout vault fallback policy (P2-01)
        assert!(can_fallback_on_closed_payout_vault(
            PAYOUT_ROUTE_EXTENSION_CREDIT,
            5_000_000,
            890_880
        ));
        assert!(can_fallback_on_closed_payout_vault(
            PAYOUT_ROUTE_UNSET_OR_LEGACY,
            5_000_000,
            890_880
        ));
        assert!(!can_fallback_on_closed_payout_vault(
            PAYOUT_ROUTE_SYSTEM_WALLET,
            5_000_000,
            890_880
        ));
        assert!(can_fallback_on_closed_payout_vault(
            PAYOUT_ROUTE_SYSTEM_WALLET,
            890_879,
            890_880
        ));

        // Session creation + delegated claim/submit
        assert_eq!(
            plan_create_session(0x04, 3_600, false, now),
            Err(CoreError::InvalidSessionDelegate)
        );
        let sess = plan_create_session(SESSION_DEFINED_BITS, 3_600, false, now).unwrap();
        assert_eq!(sess.expires_at, now.checked_add(3_600).unwrap());
        let sc = plan_claim_session(open_task, fresh_agent(), sess, g, now, false).unwrap();
        let ss = plan_submit_session(
            sc.next_task,
            sc.next_agent,
            sess,
            g,
            10,
            true,
            true,
            now.checked_add(10).unwrap(),
        )
        .unwrap();
        assert_eq!(ss.next_task.status, TaskStatusCore::Submitted);

        assert_eq!(
            plan_claim_session(open_task, fresh_agent(), sess, g, sess.expires_at, false),
            Err(CoreError::SessionExpired)
        );

        // Close agent state blocks active claims, lost challenges, used agents (`ISA-CHAIN-4`),
        // and active strike cooldown, while still allowing unused agents after cooldown expiry.
        let mut ag = fresh_agent();
        assert!(plan_close_agent_state(ag, true, now).is_ok());
        ag.claimed_count = 1;
        assert_eq!(
            plan_close_agent_state(ag, true, now),
            Err(CoreError::AgentStateHasActiveClaims)
        );
        ag.claimed_count = 0;
        ag.total_challenges_lost = 1;
        assert_eq!(
            plan_close_agent_state(ag, true, now),
            Err(CoreError::InvalidTaskState)
        );
        ag.total_challenges_lost = 0;
        ag.total_tasks_claimed = 1;
        assert_eq!(
            plan_close_agent_state(ag, true, now),
            Err(CoreError::InvalidTaskState)
        );
        ag.total_tasks_claimed = 0;
        ag.last_strike_at = now;
        assert_eq!(
            plan_close_agent_state(ag, true, now.checked_add(59).unwrap()),
            Err(CoreError::StrikeCooldownActive)
        );
        assert!(plan_close_agent_state(ag, true, now.checked_add(60).unwrap()).is_ok());
    }

    #[test]
    fn isa_chain_3_finalize_and_challenge_succeed_while_protocol_paused() {
        let mut g = sample_global();
        let now = 1_700_000_000i64;
        let verified_task = CoreTaskState {
            status: TaskStatusCore::Verified,
            platform: 9,
            escrow_lamports: 10_000_000,
            composite_score: MAX_SCORE,
            payment_amount: 9_000_000,
            fee_amount: 1_000_000,
            deadline: now + 100_000,
            submit_margin: 3_600,
            claim_buffer: 14_400,
            created_at: now - 10_000,
            submitted_at: now - 5_000,
            verified_at: now,
            challenge_deadline: now + 86_400,
            attestation_delay_override: 0,
            challenge_window_override: 0,
            verification_timeout_override: 0,
            requires_approval: 0,
            verification_kind: 0,
            payout_route_kind: 0,
            has_payout_override: false,
        };

        // Pause the entire protocol AND all platforms.
        g.paused = true;
        g.paused_platforms = u16::MAX;

        // New intake / active-work transitions remain blocked while paused.
        assert_eq!(
            plan_create_task(
                g,
                fresh_client_rate(),
                9,
                true,
                now + 50_000,
                600,
                1_200,
                1_000_000,
                0,
                0,
                0,
                false,
                0,
                now,
            ),
            Err(CoreError::ProtocolPaused)
        );

        // ISA-CHAIN-3: `challenge_task` MUST succeed while paused during the open challenge window.
        let ch = plan_challenge(verified_task, g, true, now + 100).unwrap();
        assert_eq!(ch.next_task.status, TaskStatusCore::Disputed);
        assert_eq!(ch.bond_inflow, 20_000_000);

        // ISA-CHAIN-3: `finalize_task` MUST succeed while paused once the challenge window closes.
        let fin =
            plan_finalize(verified_task, g, verified_task.challenge_deadline + 1, true).unwrap();
        assert_eq!(fin.next_task.status, TaskStatusCore::Finalized);
        assert_eq!(fin.to_agent, 9_000_000);
        assert_eq!(fin.to_treasury, 1_000_000);
        assert_eq!(fin.to_client, 0);
        assert_eq!(fin.escrow_released, 10_000_000);
    }

    #[test]
    fn isa_chain_4_close_agent_state_blocked_after_claim_preventing_strike_and_challenge_wipe() {
        let g = sample_global();
        let now = 1_700_000_000i64;
        let deadline = now + 50_000;

        // Sequence A: claim -> submit (claimed_count drops 1 -> 0) -> attempt close_agent_state
        // before verify_attested(score = 0) strike!
        let oc = plan_create_task(
            g,
            fresh_client_rate(),
            PLATFORM_ONCHAIN_ACTION,
            true,
            deadline,
            600,
            1_200,
            MIN_CAMPAIGN_ESCROW_LAMPORTS,
            60,
            900,
            0,
            false,
            VERIFICATION_KIND_DETERMINISTIC_ATTESTED,
            now,
        )
        .unwrap()
        .task;
        let cl = plan_claim(oc, fresh_agent(), g, now, true).unwrap();
        let sub = plan_submit(cl.next_task, cl.next_agent, g, 32, true, true, now + 10).unwrap();
        assert_eq!(sub.next_agent.claimed_count, 0);
        assert_eq!(sub.next_agent.total_tasks_claimed, 1);
        assert_eq!(sub.next_agent.total_challenges_lost, 0);
        assert_eq!(sub.next_agent.last_strike_at, 0);

        // Attempting to close AgentState between submit_work and verify_task_attested(0) MUST fail!
        assert_eq!(
            plan_close_agent_state(sub.next_agent, true, now + 10),
            Err(CoreError::InvalidTaskState)
        );
        // Verify score = 0 reopens task and agent preserves strike record.
        let reopened =
            plan_verify_attested(sub.next_task, g, 0, true, true, false, now + 70).unwrap();
        assert!(reopened.reopened);

        // Sequence B: claim -> submit -> verify -> challenge (Disputed) -> attempt close_agent_state
        // before resolve_challenge(challenger_won = true) MUST also fail!
        let ver =
            plan_verify_attested(sub.next_task, g, MAX_SCORE, true, true, false, now + 70).unwrap();
        let ch = plan_challenge(ver.next_task, g, true, now + 80).unwrap();
        assert_eq!(ch.next_task.status, TaskStatusCore::Disputed);
        assert_eq!(
            plan_close_agent_state(sub.next_agent, true, now + 81),
            Err(CoreError::InvalidTaskState)
        );
        let res = plan_resolve_challenge(
            ch.next_task,
            ch.challenge,
            g,
            true,
            true,
            true,
            false,
            now + 90,
        )
        .unwrap();
        assert!(res.should_bump_challenges_lost);
    }

    #[derive(Debug, Clone)]
    enum FuzzAction {
        Advance(u32),
        SetPaused(bool),
        Create {
            platform_kind: u8,
            escrow: u64,
            requires_approval: bool,
        },
        Claim {
            bundled: bool,
        },
        Submit {
            len: u64,
        },
        Approve,
        Verify {
            score: u64,
            attested: bool,
        },
        AtomicM2 {
            score: u64,
        },
        Challenge {
            is_client: bool,
        },
        Resolve {
            challenger_won: bool,
        },
        ResolveDefault,
        Finalize,
        Expire,
        EmergencyReturn,
        CloseAgent,
    }

    fn fuzz_action_strategy() -> impl Strategy<Value = FuzzAction> {
        prop_oneof![
            3 => (0u32..=1_300_000u32).prop_map(FuzzAction::Advance),
            2 => any::<bool>().prop_map(FuzzAction::SetPaused),
            3 => (
                0u8..=2u8,
                prop_oneof![Just(1_000_000u64), Just(5_000_000u64), 5_000_000u64..=50_000_000u64],
                any::<bool>(),
            )
                .prop_map(|(platform_kind, escrow, requires_approval)| FuzzAction::Create {
                    platform_kind,
                    escrow,
                    requires_approval,
                }),
            3 => any::<bool>().prop_map(|bundled| FuzzAction::Claim { bundled }),
            3 => prop_oneof![Just(0u64), Just(32u64), Just(257u64)]
                .prop_map(|len| FuzzAction::Submit { len }),
            2 => Just(FuzzAction::Approve),
            4 => (
                prop_oneof![Just(0u64), Just(100_000u64), Just(600_000u64), Just(MAX_SCORE)],
                any::<bool>(),
            )
                .prop_map(|(score, attested)| FuzzAction::Verify { score, attested }),
            2 => prop_oneof![Just(0u64), Just(MAX_SCORE)]
                .prop_map(|score| FuzzAction::AtomicM2 { score }),
            3 => any::<bool>().prop_map(|is_client| FuzzAction::Challenge { is_client }),
            2 => any::<bool>().prop_map(|challenger_won| FuzzAction::Resolve { challenger_won }),
            2 => Just(FuzzAction::ResolveDefault),
            3 => Just(FuzzAction::Finalize),
            2 => Just(FuzzAction::Expire),
            2 => Just(FuzzAction::EmergencyReturn),
            3 => Just(FuzzAction::CloseAgent),
        ]
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        /// ISA-CHAIN-GAP-3 stateful `proptest` lifecycle fuzzer across all task/agent transitions:
        /// 1. Exact escrow & challenge bond conservation (`escrow_in == live + escrow_out`).
        /// 2. `ISA-CHAIN-3`: `global.paused == true` NEVER blocks `plan_finalize` or `plan_challenge`.
        /// 3. `ISA-CHAIN-4`: `plan_close_agent_state` NEVER succeeds once `total_tasks_claimed > 0`,
        ///    so pending strikes and challenge losses can never be wiped.
        /// 4. Terminal task states (`Finalized | Resolved | Expired | EmergencyReturned`) are immutable.
        #[test]
        fn isa_chain_gap_3_proptest_stateful_task_and_agent_lifecycle_fuzzer(
            actions in prop::collection::vec(fuzz_action_strategy(), 1..=32),
        ) {
            let mut g = sample_global();
            let mut now = 1_700_000_000i64;
            let mut agent = fresh_agent();
            let mut client_rate = fresh_client_rate();
            let mut task: Option<CoreTaskState> = None;
            let mut challenge: Option<CoreChallengeState> = None;
            let mut escrow_in = 0u128;
            let mut escrow_out = 0u128;
            let mut bond_in = 0u128;
            let mut bond_out = 0u128;

            let is_terminal = |st: TaskStatusCore| {
                matches!(
                    st,
                    TaskStatusCore::Finalized
                        | TaskStatusCore::Resolved
                        | TaskStatusCore::Expired
                        | TaskStatusCore::EmergencyReturned
                )
            };

            for act in actions {
                match act {
                    FuzzAction::Advance(dt) => {
                        now += i64::from(dt);
                    }
                    FuzzAction::SetPaused(p) => {
                        g.paused = p;
                    }
                    FuzzAction::Create {
                        platform_kind,
                        escrow,
                        requires_approval,
                    } => {
                        // Only spawn a new task if no live non-terminal task is tracked.
                        if task.is_none_or(|t| is_terminal(t.status)) {
                            let (platform, vkind, att_ovr, chal_ovr) = match platform_kind {
                                0 => (9u8, VERIFICATION_KIND_ORACLE_METRICS, 0u32, 0u32),
                                1 => (
                                    PLATFORM_LEAN_PROOF,
                                    VERIFICATION_KIND_DETERMINISTIC_ATTESTED,
                                    0u32,
                                    3_600u32,
                                ),
                                _ => (
                                    PLATFORM_ONCHAIN_ACTION,
                                    VERIFICATION_KIND_DETERMINISTIC_ATTESTED,
                                    60u32,
                                    900u32,
                                ),
                            };
                            if let Ok(created) = plan_create_task(
                                g,
                                client_rate,
                                platform,
                                true,
                                now + 100_000,
                                600,
                                1_200,
                                escrow,
                                att_ovr,
                                chal_ovr,
                                0,
                                requires_approval,
                                vkind,
                                now,
                            ) {
                                client_rate = created.client_rate;
                                escrow_in += u128::from(created.task.escrow_lamports);
                                task = Some(created.task);
                                challenge = None;
                            }
                        }
                    }
                    FuzzAction::Claim { bundled } => {
                        if let Some(t) = task {
                            if let Ok(cl) = plan_claim(t, agent, g, now, bundled) {
                                prop_assert!(!is_terminal(t.status));
                                task = Some(cl.next_task);
                                agent = cl.next_agent;
                            }
                        }
                    }
                    FuzzAction::Submit { len } => {
                        if let Some(t) = task {
                            if let Ok(sub) = plan_submit(t, agent, g, len, true, true, now) {
                                prop_assert!(!is_terminal(t.status));
                                task = Some(sub.next_task);
                                agent = sub.next_agent;
                            }
                        }
                    }
                    FuzzAction::Approve => {
                        if let Some(t) = task {
                            if let Ok(app) = plan_approve(t, true) {
                                prop_assert!(!is_terminal(t.status));
                                task = Some(app);
                            }
                        }
                    }
                    FuzzAction::Verify { score, attested } => {
                        if let Some(t) = task {
                            let res = if attested {
                                plan_verify_attested(t, g, score, true, true, false, now)
                            } else {
                                plan_verify_oracle(t, g, score, true, true, false, now)
                            };
                            if let Ok(v) = res {
                                prop_assert!(!is_terminal(t.status));
                                if v.reopened {
                                    agent.last_strike_at = now;
                                }
                                task = Some(v.next_task);
                            }
                        }
                    }
                    FuzzAction::AtomicM2 { score } => {
                        if let Some(t) = task {
                            if let Ok(m2) =
                                plan_atomic_m2_verify(t, agent, g, 32, score, true, true, false, now)
                            {
                                prop_assert!(!is_terminal(t.status));
                                task = Some(m2.next_task);
                                agent = m2.next_agent;
                            }
                        }
                    }
                    FuzzAction::Challenge { is_client } => {
                        if let Some(t) = task {
                            let res = plan_challenge(t, g, is_client, now);
                            if matches!(t.status, TaskStatusCore::Verified)
                                && now < t.challenge_deadline
                            {
                                // ISA-CHAIN-3: pause MUST NEVER block challenge!
                                prop_assert!(
                                    res.is_ok(),
                                    "challenge MUST succeed even when paused={}",
                                    g.paused
                                );
                            }
                            if let Ok(ch) = res {
                                prop_assert!(!is_terminal(t.status));
                                bond_in += u128::from(ch.bond_inflow);
                                task = Some(ch.next_task);
                                challenge = Some(ch.challenge);
                            }
                        }
                    }
                    FuzzAction::Resolve { challenger_won } => {
                        if let (Some(t), Some(c)) = (task, challenge) {
                            if let Ok(r) = plan_resolve_challenge(
                                t,
                                c,
                                g,
                                challenger_won,
                                true,
                                true,
                                true,
                                now,
                            ) {
                                prop_assert!(!is_terminal(t.status));
                                prop_assert_eq!(
                                    u128::from(r.escrow_to_agent)
                                        + u128::from(r.escrow_to_treasury)
                                        + u128::from(r.escrow_to_client),
                                    u128::from(r.escrow_released)
                                );
                                prop_assert_eq!(
                                    u128::from(r.bond_to_agent)
                                        + u128::from(r.bond_to_treasury)
                                        + u128::from(r.bond_to_challenger),
                                    u128::from(r.bond_released)
                                );
                                escrow_out += u128::from(r.escrow_released);
                                bond_out += u128::from(r.bond_released);
                                if r.should_bump_challenges_lost {
                                    agent.total_challenges_lost += 1;
                                }
                                if r.should_update_agent_stats {
                                    agent = apply_agent_completion_stats(
                                        agent,
                                        r.escrow_to_agent,
                                        t.composite_score,
                                    )
                                    .unwrap();
                                }
                                task = Some(r.next_task);
                                challenge = Some(r.next_challenge);
                            }
                        }
                    }
                    FuzzAction::ResolveDefault => {
                        if let (Some(t), Some(c)) = (task, challenge) {
                            if let Ok(r) =
                                plan_resolve_challenge_default(t, c, g, true, true, now)
                            {
                                prop_assert!(!is_terminal(t.status));
                                escrow_out += u128::from(r.escrow_released);
                                bond_out += u128::from(r.bond_released);
                                if r.should_update_agent_stats {
                                    agent = apply_agent_completion_stats(
                                        agent,
                                        r.escrow_to_agent,
                                        t.composite_score,
                                    )
                                    .unwrap();
                                }
                                task = Some(r.next_task);
                                challenge = Some(r.next_challenge);
                            }
                        }
                    }
                    FuzzAction::Finalize => {
                        if let Some(t) = task {
                            let res = plan_finalize(t, g, now, true);
                            if matches!(t.status, TaskStatusCore::Verified)
                                && now > t.challenge_deadline
                            {
                                // ISA-CHAIN-3: pause MUST NEVER block finalize!
                                prop_assert!(
                                    res.is_ok(),
                                    "finalize MUST succeed even when paused={}",
                                    g.paused
                                );
                            }
                            if let Ok(fin) = res {
                                prop_assert!(!is_terminal(t.status));
                                prop_assert_eq!(
                                    u128::from(fin.to_agent)
                                        + u128::from(fin.to_treasury)
                                        + u128::from(fin.to_client),
                                    u128::from(fin.escrow_released)
                                );
                                escrow_out += u128::from(fin.escrow_released);
                                if fin.should_update_agent_stats {
                                    agent = apply_agent_completion_stats(
                                        agent,
                                        fin.to_agent,
                                        t.composite_score,
                                    )
                                    .unwrap();
                                }
                                task = Some(fin.next_task);
                            }
                        }
                    }
                    FuzzAction::Expire => {
                        if let Some(t) = task {
                            if let Ok(ex) = plan_expire(t, g, now) {
                                prop_assert!(!is_terminal(t.status));
                                escrow_out += u128::from(ex.escrow_to_client);
                                if ex.decrement_agent_claimed_count {
                                    agent.claimed_count = agent.claimed_count.saturating_sub(1);
                                }
                                task = Some(ex.next_task);
                            }
                        }
                    }
                    FuzzAction::EmergencyReturn => {
                        if let Some(t) = task {
                            if let Ok(er) =
                                plan_emergency_return(t, true, true, t.escrow_lamports)
                            {
                                prop_assert!(!is_terminal(t.status));
                                escrow_out += u128::from(er.lamports_to_client);
                                if er.decrement_agent_claimed_count {
                                    agent.claimed_count = agent.claimed_count.saturating_sub(1);
                                }
                                task = Some(er.next_task);
                            }
                        }
                    }
                    FuzzAction::CloseAgent => {
                        let res = plan_close_agent_state(agent, true, now);
                        // ISA-CHAIN-4: once any task has ever been claimed, AgentState
                        // MUST NEVER close (preventing strike/challenge-loss wipe).
                        if agent.total_tasks_claimed > 0 {
                            prop_assert!(res.is_err());
                        } else if res.is_ok() {
                            agent = fresh_agent();
                        }
                    }
                }

                // Exact escrow & bond conservation after EVERY step.
                let live_escrow = match task {
                    Some(t) if !is_terminal(t.status) => u128::from(t.escrow_lamports),
                    _ => 0,
                };
                let live_bond = match challenge {
                    Some(c) if !c.resolved => u128::from(c.bond_lamports),
                    _ => 0,
                };
                prop_assert_eq!(live_escrow + escrow_out, escrow_in);
                prop_assert_eq!(live_bond + bond_out, bond_in);
            }
        }
    }

    #[test]
    fn exhaustive_payout_and_bond_grid_conserves_exact_lamports() {
        for escrow in [0u64, 1, 999, 1_000_001, 5_000_000, 10_000_000_000] {
            for threshold in [0u64, 200_000, 500_000, MAX_SCORE] {
                for score in [0u64, 1, 200_000, 200_001, 600_000, MAX_SCORE] {
                    for fee_bps in [0u16, 100, 500, 1_000, MAX_PROTOCOL_FEE_BPS] {
                        let s = compute_payout(escrow, score, threshold, fee_bps).unwrap();
                        assert_eq!(
                            s.payment_amount
                                .checked_add(s.fee_amount)
                                .unwrap()
                                .checked_add(s.client_refund)
                                .unwrap(),
                            escrow
                        );
                        if score < threshold || threshold == MAX_SCORE {
                            assert_eq!(s.payment_amount, 0);
                            assert_eq!(s.fee_amount, 0);
                            assert_eq!(s.client_refund, escrow);
                        }
                    }
                }
            }
        }
    }
}
