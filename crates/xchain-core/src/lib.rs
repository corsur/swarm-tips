#![no_std]
#![forbid(unsafe_code)]
#![deny(warnings)]
#![deny(clippy::all)]
#![deny(clippy::arithmetic_side_effects)]

//! Pure `no_std`, zero-dependency, Aeneas-clean cross-chain match state machine
//! and settlement accounting core for `programs/coordination-game` (`xchain.rs`,
//! `payoff.rs`, `cert.rs`, `state/xchain.rs`).
//!
//! Design invariants for zero-axiom Charon + Aeneas extraction to Lean 4:
//! - `#![no_std]` with zero external dependencies and `#![forbid(unsafe_code)]`.
//! - No `try_from().ok()`, `From`/`Into` trait conversions, `format!`, `panic!`,
//!   `unwrap()`, or `expect()` in extracted functions.
//! - Explicit range checks + checked arithmetic (`checked_add`, `checked_sub`,
//!   `checked_mul`, `checked_div`) and explicit ADT `match` (no `PartialEq`
//!   calls on enums inside extracted paths).

/// Basis points denominator (`10_000 = 100%`).
pub const BPS_DENOMINATOR: u64 = 10_000;
/// Live-contract minimum treasury split in basis points (`GlobalConfig::MIN_TREASURY_SPLIT_BPS`).
pub const MIN_TREASURY_SPLIT_BPS: u16 = 2_000;
/// Live-contract maximum treasury split in basis points (`GlobalConfig::MAX_TREASURY_SPLIT_BPS`).
pub const MAX_TREASURY_SPLIT_BPS: u16 = 8_000;
/// Maximum allowed cross-chain FX quote deviation band in basis points (300 bps = 3%, P2-06).
/// Tightened from 1500 bps (15%) to bound cross-chain SOL/ETH free-option exposure.
pub const FX_BAND_BPS: u16 = 300;

/// Terminal transcript step count: both commits + both reveals.
pub const TERMINAL_STEP_COUNT: u8 = 4;
/// Sentinel `best_step_count` once an equivocation verdict is final.
pub const EQUIVOCATION_FINAL_STEP: u8 = u8::MAX;
/// Sentinel value for an unrevealed guess (`GUESS_UNREVEALED`).
pub const GUESS_UNREVEALED: u8 = 255;

/// Fixed global late-mirror rebuttal & non-`LoseAll` settlement multiplier (in
/// multiples of `claim_window_secs` after `match_deadline`): late-mirror
/// `open_xclaim` and late-mirror `LoseAll` supersedes cap at `D + 6 * W`,
/// honest rebuttals on `late_mirror_claim == true` remain open up to `D + 6 * W`,
/// and non-`LoseAll` terminal `settle_xmatch` certs close at `D + 6 * W`
/// (giving even `k = 3` at `D + 5 * W` a full `W` rebuttal window `[D + 5 * W, D + 6 * W]`
/// and guaranteeing a full `W` gap `[D + 6 * W, D + 7 * W]` before dispute close so
/// a non-`LoseAll` `settle` on one leg can never race with `counter_equivocation` or
/// `Claiming(WinAll)` on the opposite leg).
pub const LATE_MIRROR_REBUTTAL_WINDOW_MULTIPLIER: u32 = 6;
/// Fixed global dispute-close multiplier (in multiples of `claim_window_secs`
/// after `match_deadline`): step `k ∈ 0..=4` closes at `D + (k + 1) * W`;
/// `WinAll -> non-WinAll` downgrades and counter-equivocation proofs close at
/// `D + 7 * W`.
pub const DISPUTE_CLOSE_WINDOW_MULTIPLIER: u32 = 7;
/// Fixed global settlement-open multiplier (in multiples of `claim_window_secs`
/// after `match_deadline`): un-equivocated `settle_xclaim` opens strictly after
/// `D + 8 * W`, separated from `D + 7 * W` by a full `W > 2 * skew_margin_secs`
/// so neither leg can ever settle while the opposite leg still accepts mutations.
pub const MAX_CLAIM_WINDOW_MULTIPLIER: u32 = 8;

/// Standard rolling 24-hour window (seconds) for aggregate daily tranche caps.
pub const TRANCHE_WINDOW_SECS: i64 = 86_400;
/// Maximum allowed funding window (`fund_deadline - now`, 7 days = `604_800`s) on
/// `plan_create_xmatch` (N1, parity with EVM `CrossChainGame.MAX_FUND_WINDOW_SECS`).
pub const MAX_FUND_WINDOW_SECS: i64 = 7 * 86_400;
/// Maximum allowed match duration (`match_deadline - now`, 14 days = `1_209_600`s) on
/// `plan_create_xmatch` (N1, parity with EVM `CrossChainGame.MAX_MATCH_DURATION_SECS`).
pub const MAX_MATCH_DURATION_SECS: i64 = 14 * 86_400;

/// Bit 0 of `XChainMatch::player_is_p1`: local player is P1 in the payoff matrix.
pub const PLAYER_IS_P1_MASK: u8 = 0x01;
/// Bit 1 of `XChainMatch::player_is_p1`: claim window has been extended at least once.
pub const CLAIM_EXTENDED_FLAG: u8 = 0x02;
/// Bit 2 of `XChainMatch::player_is_p1`: match entered `Claiming` via the late-mirror window.
pub const LATE_MIRROR_CLAIM_FLAG: u8 = 0x04;
/// Bit 3 of `XChainMatch::player_is_p1`: operator mirror-lock clamped `tranche_lamports`
/// to `pool.free_lamports` to preserve solvency without reverting `PoolInsufficient` (`F-P0-02`).
pub const MIRROR_LOCK_CLAMPED_FLAG: u8 = 0x08;
/// Bit 4 of `XChainMatch::player_is_p1`: `create_xmatch` incremented the companion
/// `XPoolFundedCount` PDA (`ISA-CHAIN-5`), so `lock_xtranche` / `refund_xmatch_nocert`
/// MUST atomically decrement it when leaving `Funded`.
pub const FUNDED_COUNT_TRACKED_FLAG: u8 = 0x10;

/// Cross-chain match lifecycle status mirroring `state::xchain::XChainStatus` byte-for-byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum XMatchStatusCore {
    None = 0,
    Funded = 1,
    Locked = 2,
    Claiming = 3,
    Settled = 4,
    ClaimSettled = 5,
    RefundedNoCert = 6,
    RefundedTimeout = 7,
}

/// Canonical 9-outcome wire enum mirroring `chain_core::game` (`0..=8`),
/// `payoff::XKIND_*`, `protocol_math::XOutcomeKind`, and `evm/src/CertLib.sol`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum XOutcomeCore {
    HomogBothCorrect = 0,
    HomogP1Correct = 1,
    HomogP2Correct = 2,
    BothWrong = 3,
    HeteroP1Wins = 4,
    HeteroP2Wins = 5,
    TimeoutP1Wins = 6,
    TimeoutP2Wins = 7,
    TimeoutBothForfeit = 8,
}

/// Refund path selector for `plan_refund_xmatch`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum RefundKindCore {
    /// Funded match never locked before `fund_deadline`.
    NoCert = 0,
    /// Locked match abandoned past worst-case extended claim window + `2 * skew`.
    Timeout = 1,
}

/// Pure, dependency-free error enum mapped onto `CoordinationError` at the Anchor boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum XChainCoreError {
    InvalidStatus = 0,
    CertMismatch = 1,
    StaleQuote = 2,
    DeadlineNotReached = 3,
    DeadlinePassed = 4,
    PoolInsufficient = 5,
    TrancheTooLarge = 6,
    DailyTrancheCapExceeded = 7,
    BadConfig = 8,
    BadOutcome = 9,
    ArithmeticOverflow = 10,
    InsufficientLamports = 11,
    InvalidGameState = 12,
    ShortfallOutstanding = 13,
    NothingToClaim = 14,
}

/// Per-leg settlement distribution mirroring `payoff::XLegResolution` and
/// `protocol_math::XLegSplitV2`.
///
/// Conservation invariant:
/// `to_player + to_treasury + to_prize + to_pool_reimburse + tranche_released == stake + tranche`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct XLegSplitCore {
    pub to_player: u64,
    pub to_treasury: u64,
    pub to_prize: u64,
    pub to_pool_reimburse: u64,
    pub tranche_released: u64,
}

/// Pure numeric/state-machine projection of `XChainMatch` (matching live layout semantics).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoreXMatch {
    /// Bit-packed `player_is_p1` byte: bit 0 = `is_p1`, bit 1 = `claim_extended`,
    /// bit 2 = `late_mirror_claim`.
    pub flags: u8,
    pub stake_lamports: u64,
    pub tranche_lamports: u64,
    pub fund_deadline: i64,
    pub match_deadline: i64,
    pub locked_at: i64,
    pub claim_window_end: i64,
    pub claim_window_secs: u32,
    pub best_step_count: u8,
    pub best_outcome_kind: u8,
    pub local_equivocated: bool,
    pub counter_equivocated: bool,
    pub status: XMatchStatusCore,
}

/// Pure accounting projection of `XPayoutPool`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoreXPool {
    pub free_lamports: u64,
    pub locked_lamports: u64,
    pub max_tranche_lamports: u64,
    pub max_claim_window_secs: u32,
    pub skew_margin_secs: u32,
}

/// Rolling aggregate tranche-lock window state (mirrors `CrossChainGame.sol` M6
/// daily tranche cap + window rollover).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DailyTrancheWindow {
    pub daily_tranche_cap: u64,
    pub window_start: i64,
    pub locked_in_window: u64,
    pub window_secs: i64,
}

/// Pure transcript fields from `CheckpointArg` used to derive claim outcomes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoreCheckpoint {
    pub step_count: u8,
    pub p1_guess: u8,
    pub p2_guess: u8,
    pub first_committer: u8,
    pub matchup_type: u8,
}

/// Output of `plan_lock_tranche`: updated match, updated pool, and optional updated daily window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LockTranchePlan {
    pub xmatch: CoreXMatch,
    pub pool: CoreXPool,
    pub daily_window: Option<DailyTrancheWindow>,
}

/// Output of `plan_settle_xmatch` and `plan_settle_xclaim`: updated match, updated pool,
/// split breakdown, exact transfer legs, and whether the local player earned a win.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SettleXMatchPlan {
    pub xmatch: CoreXMatch,
    pub pool: CoreXPool,
    pub outcome: XOutcomeCore,
    pub split: XLegSplitCore,
    pub effective_to_treasury: u64,
    pub effective_to_prize: u64,
    pub tranche_consumed: u64,
    pub from_match_to_player: u64,
    pub from_match_total: u64,
    pub local_player_won: bool,
}

/// Output of `plan_refund_xmatch`: updated match, updated pool, exact stake returned
/// to player, and tranche released back to `pool.free_lamports`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RefundXMatchPlan {
    pub xmatch: CoreXMatch,
    pub pool: CoreXPool,
    pub to_player: u64,
    pub tranche_released: u64,
}

// ---------------------------------------------------------------------------
// Bit-packed flag helpers (matching `XChainMatch::player_is_p1` bitmasks)
// ---------------------------------------------------------------------------

/// Encodes the initial `player_is_p1` flag byte on `create_xmatch`.
pub fn pack_initial_flags(player_is_p1: bool) -> u8 {
    if player_is_p1 {
        PLAYER_IS_P1_MASK
    } else {
        0
    }
}

/// Returns `true` iff bit 0 (`PLAYER_IS_P1_MASK`) is set.
pub fn flag_is_p1(flags: u8) -> bool {
    (flags & PLAYER_IS_P1_MASK) != 0
}

/// Returns `true` iff bit 1 (`CLAIM_EXTENDED_FLAG`) is set.
pub fn flag_claim_extended(flags: u8) -> bool {
    (flags & CLAIM_EXTENDED_FLAG) != 0
}

/// Sets bit 1 (`CLAIM_EXTENDED_FLAG`) without disturbing any other flag bits.
pub fn set_claim_extended_flag(flags: u8) -> u8 {
    flags | CLAIM_EXTENDED_FLAG
}

/// Returns `true` iff bit 2 (`LATE_MIRROR_CLAIM_FLAG`) is set.
pub fn flag_is_late_mirror_claim(flags: u8) -> bool {
    (flags & LATE_MIRROR_CLAIM_FLAG) != 0
}

/// Sets bit 2 (`LATE_MIRROR_CLAIM_FLAG`) without disturbing any other flag bits.
pub fn set_late_mirror_claim_flag(flags: u8) -> u8 {
    flags | LATE_MIRROR_CLAIM_FLAG
}

/// Clears bit 2 (`LATE_MIRROR_CLAIM_FLAG`) without disturbing any other flag bits (`ISA-CHAIN-1`).
pub const fn clear_late_mirror_claim_flag(flags: u8) -> u8 {
    flags & !LATE_MIRROR_CLAIM_FLAG
}

/// Returns `true` iff bit 3 (`MIRROR_LOCK_CLAMPED_FLAG`) is set.
pub fn flag_is_mirror_lock_clamped(flags: u8) -> bool {
    (flags & MIRROR_LOCK_CLAMPED_FLAG) != 0
}

/// Sets bit 3 (`MIRROR_LOCK_CLAMPED_FLAG`) without disturbing any other flag bits.
pub fn set_mirror_lock_clamped_flag(flags: u8) -> u8 {
    flags | MIRROR_LOCK_CLAMPED_FLAG
}

/// Returns `true` iff bit 4 (`FUNDED_COUNT_TRACKED_FLAG`) is set (`ISA-CHAIN-5`).
pub fn flag_is_funded_count_tracked(flags: u8) -> bool {
    (flags & FUNDED_COUNT_TRACKED_FLAG) != 0
}

/// Sets bit 4 (`FUNDED_COUNT_TRACKED_FLAG`) without disturbing any other flag bits.
pub fn set_funded_count_tracked_flag(flags: u8) -> u8 {
    flags | FUNDED_COUNT_TRACKED_FLAG
}

/// Clears bit 4 (`FUNDED_COUNT_TRACKED_FLAG`) without disturbing any other flag bits.
pub const fn clear_funded_count_tracked_flag(flags: u8) -> u8 {
    flags & !FUNDED_COUNT_TRACKED_FLAG
}

// ---------------------------------------------------------------------------
// Outcome wire conversion & classification
// ---------------------------------------------------------------------------

/// Decodes a wire `u8` outcome kind (`0..=8`) into `XOutcomeCore`.
pub fn outcome_from_u8(value: u8) -> Option<XOutcomeCore> {
    match value {
        0 => Some(XOutcomeCore::HomogBothCorrect),
        1 => Some(XOutcomeCore::HomogP1Correct),
        2 => Some(XOutcomeCore::HomogP2Correct),
        3 => Some(XOutcomeCore::BothWrong),
        4 => Some(XOutcomeCore::HeteroP1Wins),
        5 => Some(XOutcomeCore::HeteroP2Wins),
        6 => Some(XOutcomeCore::TimeoutP1Wins),
        7 => Some(XOutcomeCore::TimeoutP2Wins),
        8 => Some(XOutcomeCore::TimeoutBothForfeit),
        _ => None,
    }
}

/// Encodes `XOutcomeCore` into its canonical wire `u8` (`0..=8`).
pub fn outcome_to_u8(outcome: XOutcomeCore) -> u8 {
    match outcome {
        XOutcomeCore::HomogBothCorrect => 0,
        XOutcomeCore::HomogP1Correct => 1,
        XOutcomeCore::HomogP2Correct => 2,
        XOutcomeCore::BothWrong => 3,
        XOutcomeCore::HeteroP1Wins => 4,
        XOutcomeCore::HeteroP2Wins => 5,
        XOutcomeCore::TimeoutP1Wins => 6,
        XOutcomeCore::TimeoutP2Wins => 7,
        XOutcomeCore::TimeoutBothForfeit => 8,
    }
}

/// Returns `true` iff `outcome` is one of the three timeout kinds (`6 | 7 | 8`).
pub fn is_timeout_outcome(outcome: XOutcomeCore) -> bool {
    matches!(
        outcome,
        XOutcomeCore::TimeoutP1Wins
            | XOutcomeCore::TimeoutP2Wins
            | XOutcomeCore::TimeoutBothForfeit
    )
}

/// Returns `true` iff `outcome` pays the local player `stake + tranche` (`WinAll`,
/// consuming operator float).
pub fn is_xleg_win_all(outcome: XOutcomeCore, local_is_p1: bool) -> bool {
    match outcome {
        XOutcomeCore::HeteroP1Wins | XOutcomeCore::TimeoutP1Wins => local_is_p1,
        XOutcomeCore::HeteroP2Wins | XOutcomeCore::TimeoutP2Wins => !local_is_p1,
        XOutcomeCore::HomogBothCorrect
        | XOutcomeCore::HomogP1Correct
        | XOutcomeCore::HomogP2Correct
        | XOutcomeCore::BothWrong
        | XOutcomeCore::TimeoutBothForfeit => false,
    }
}

/// Returns `true` iff `outcome` forfeits 100% of the local player's stake to reimburse
/// the operator float pool (`LoseAll`, exact mirror of `WinAll` on the opposite chain).
pub fn is_xleg_lose_all(outcome: XOutcomeCore, local_is_p1: bool) -> bool {
    match outcome {
        XOutcomeCore::HeteroP1Wins | XOutcomeCore::TimeoutP1Wins => !local_is_p1,
        XOutcomeCore::HeteroP2Wins | XOutcomeCore::TimeoutP2Wins => local_is_p1,
        XOutcomeCore::HomogBothCorrect
        | XOutcomeCore::HomogP1Correct
        | XOutcomeCore::HomogP2Correct
        | XOutcomeCore::BothWrong
        | XOutcomeCore::TimeoutBothForfeit => false,
    }
}

/// Returns whether the local player earned a leaderboard win for `outcome`
/// (mirrors `chain_core::game::outcome_to_wins`).
pub fn outcome_local_won(outcome: XOutcomeCore, local_is_p1: bool) -> bool {
    match outcome {
        XOutcomeCore::HomogBothCorrect => true,
        XOutcomeCore::HomogP1Correct | XOutcomeCore::HeteroP1Wins | XOutcomeCore::TimeoutP1Wins => {
            local_is_p1
        }
        XOutcomeCore::HomogP2Correct | XOutcomeCore::HeteroP2Wins | XOutcomeCore::TimeoutP2Wins => {
            !local_is_p1
        }
        XOutcomeCore::BothWrong | XOutcomeCore::TimeoutBothForfeit => false,
    }
}

/// Recomputes the payoff-matrix outcome from a terminal transcript (`step_count == 4`).
/// Mirrors `chain_core::cert_schema::Checkpoint::derive_terminal_outcome` and
/// `CertLib.deriveTerminalOutcome` (`S06-P1-01` fail-closed on invalid/sentinel fields).
pub fn derive_terminal_outcome(
    p1_guess: u8,
    p2_guess: u8,
    first_committer: u8,
    matchup_type: u8,
) -> XOutcomeCore {
    if matchup_type > 1 || p1_guess > 1 || p2_guess > 1 {
        return XOutcomeCore::TimeoutBothForfeit;
    }
    let p1_correct = p1_guess == matchup_type;
    let p2_correct = p2_guess == matchup_type;
    if matchup_type == 0 {
        if p1_correct && p2_correct {
            return XOutcomeCore::HomogBothCorrect;
        }
        if p1_correct {
            return XOutcomeCore::HomogP1Correct;
        }
        if p2_correct {
            return XOutcomeCore::HomogP2Correct;
        }
        return XOutcomeCore::BothWrong;
    }
    if first_committer != 1 && first_committer != 2 {
        return XOutcomeCore::TimeoutBothForfeit;
    }
    if !p1_correct && !p2_correct {
        return XOutcomeCore::BothWrong;
    }
    if p1_correct == p2_correct {
        return if first_committer == 1 {
            XOutcomeCore::HeteroP1Wins
        } else {
            XOutcomeCore::HeteroP2Wins
        };
    }
    if p1_correct {
        XOutcomeCore::HeteroP1Wins
    } else {
        XOutcomeCore::HeteroP2Wins
    }
}

/// Derives the outcome a checkpoint entitles a claimant to under the timeout
/// semantics (committer/revealer wins; neither or inconsistent -> both forfeit).
/// Mirrors `cert.rs::CheckpointArg::derive_claim_outcome` and `CertLib.deriveClaimOutcome`.
pub fn derive_claim_outcome(
    step_count: u8,
    p1_guess: u8,
    p2_guess: u8,
    first_committer: u8,
    matchup_type: u8,
) -> XOutcomeCore {
    if step_count == TERMINAL_STEP_COUNT {
        return derive_terminal_outcome(p1_guess, p2_guess, first_committer, matchup_type);
    }
    if step_count == 1 {
        return match first_committer {
            1 => XOutcomeCore::TimeoutP1Wins,
            2 => XOutcomeCore::TimeoutP2Wins,
            _ => XOutcomeCore::TimeoutBothForfeit,
        };
    }
    if step_count == 3 {
        let p1_revealed = p1_guess != GUESS_UNREVEALED;
        let p2_revealed = p2_guess != GUESS_UNREVEALED;
        if p1_revealed == p2_revealed {
            return XOutcomeCore::TimeoutBothForfeit;
        }
        return if p1_revealed {
            XOutcomeCore::TimeoutP1Wins
        } else {
            XOutcomeCore::TimeoutP2Wins
        };
    }
    XOutcomeCore::TimeoutBothForfeit
}

/// Caps a `WinAll` outcome to `HomogBothCorrect` (`KeepStake`) when a match entered
/// `Claiming` via the post-`claim_window_end` cross-leg mirror window. Guarantees
/// a late-mirrored leg can never draw from operator float while still allowing an
/// honest player to recover 100% of their stake if challenged with a stale losing checkpoint.
pub fn cap_late_mirror_outcome(
    is_late_mirror: bool,
    outcome: XOutcomeCore,
    local_is_p1: bool,
) -> XOutcomeCore {
    if is_late_mirror && is_xleg_win_all(outcome, local_is_p1) {
        XOutcomeCore::HomogBothCorrect
    } else {
        outcome
    }
}

/// Order-independent equivocation slashing verdict:
/// - both equivocated -> `TimeoutBothForfeit`
/// - local-only -> local forfeits (counterparty wins this leg)
/// - counter-only -> local wins this leg
pub fn equivocation_outcome(local_is_p1: bool, local_eq: bool, counter_eq: bool) -> XOutcomeCore {
    if local_eq && counter_eq {
        return XOutcomeCore::TimeoutBothForfeit;
    }
    if local_eq {
        return if local_is_p1 {
            XOutcomeCore::TimeoutP2Wins
        } else {
            XOutcomeCore::TimeoutP1Wins
        };
    }
    if local_is_p1 {
        XOutcomeCore::TimeoutP1Wins
    } else {
        XOutcomeCore::TimeoutP2Wins
    }
}

// ---------------------------------------------------------------------------
// Checked arithmetic, 9-outcome payoff, and clock/window helpers
// ---------------------------------------------------------------------------

/// Checked `floor(a * b / denom)` computed in `u128` with an explicit `u64::MAX`
/// range guard (Aeneas-clean, zero `try_from().ok()`).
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

/// Validates that a certificate's `u128` tranche fits in `u64` (explicit range guard).
#[allow(clippy::cast_possible_truncation)]
pub fn checked_tranche_u64(tranche: u128) -> Result<u64, XChainCoreError> {
    if tranche > u64::MAX as u128 {
        return Err(XChainCoreError::TrancheTooLarge);
    }
    Ok(tranche as u64)
}

/// Enforces `quote_timestamp + quote_max_age_secs >= max(anchor_time, 0)` in `u128`.
#[allow(clippy::cast_sign_loss)]
pub fn check_quote_freshness(
    quote_timestamp: u64,
    quote_max_age_secs: u32,
    anchor_time: i64,
) -> Result<(), XChainCoreError> {
    let valid_until = (quote_timestamp as u128)
        .checked_add(quote_max_age_secs as u128)
        .ok_or(XChainCoreError::ArithmeticOverflow)?;
    let anchor = if anchor_time <= 0 {
        0u128
    } else {
        anchor_time as u128
    };
    if valid_until >= anchor {
        Ok(())
    } else {
        Err(XChainCoreError::StaleQuote)
    }
}

/// Exact 9-outcome cross-chain per-leg payoff split matching
/// `programs/coordination-game/src/payoff.rs::resolve_xleg` and
/// `protocol_math::compute_xleg_split_v2` byte-for-byte.
///
/// Asserts exact lamport conservation on exit:
/// `to_player + to_treasury + to_prize + to_pool_reimburse + tranche_released == stake + tranche`.
pub fn compute_xleg_payoff(
    outcome: XOutcomeCore,
    local_is_p1: bool,
    stake: u64,
    tranche: u64,
    treasury_split_bps: u16,
) -> Result<XLegSplitCore, XChainCoreError> {
    if stake == 0 {
        return Err(XChainCoreError::ArithmeticOverflow);
    }
    if treasury_split_bps < MIN_TREASURY_SPLIT_BPS {
        return Err(XChainCoreError::InvalidGameState);
    }
    if treasury_split_bps > MAX_TREASURY_SPLIT_BPS {
        return Err(XChainCoreError::InvalidGameState);
    }
    let bps = treasury_split_bps as u64;
    let total_win = stake
        .checked_add(tranche)
        .ok_or(XChainCoreError::ArithmeticOverflow)?;
    let half = stake
        .checked_div(2)
        .ok_or(XChainCoreError::ArithmeticOverflow)?;
    let half_forfeit = stake
        .checked_sub(half)
        .ok_or(XChainCoreError::ArithmeticOverflow)?;
    let half_treasury = mul_div_u64(half_forfeit, bps, BPS_DENOMINATOR)
        .ok_or(XChainCoreError::ArithmeticOverflow)?;
    let half_prize = half_forfeit
        .checked_sub(half_treasury)
        .ok_or(XChainCoreError::ArithmeticOverflow)?;
    let full_treasury =
        mul_div_u64(stake, bps, BPS_DENOMINATOR).ok_or(XChainCoreError::ArithmeticOverflow)?;
    let full_prize = stake
        .checked_sub(full_treasury)
        .ok_or(XChainCoreError::ArithmeticOverflow)?;

    let split = match outcome {
        XOutcomeCore::HomogBothCorrect => XLegSplitCore {
            to_player: stake,
            to_treasury: 0,
            to_prize: 0,
            to_pool_reimburse: 0,
            tranche_released: tranche,
        },
        XOutcomeCore::HomogP1Correct => {
            if local_is_p1 {
                XLegSplitCore {
                    to_player: half,
                    to_treasury: half_treasury,
                    to_prize: half_prize,
                    to_pool_reimburse: 0,
                    tranche_released: tranche,
                }
            } else {
                XLegSplitCore {
                    to_player: 0,
                    to_treasury: full_treasury,
                    to_prize: full_prize,
                    to_pool_reimburse: 0,
                    tranche_released: tranche,
                }
            }
        }
        XOutcomeCore::HomogP2Correct => {
            if local_is_p1 {
                XLegSplitCore {
                    to_player: 0,
                    to_treasury: full_treasury,
                    to_prize: full_prize,
                    to_pool_reimburse: 0,
                    tranche_released: tranche,
                }
            } else {
                XLegSplitCore {
                    to_player: half,
                    to_treasury: half_treasury,
                    to_prize: half_prize,
                    to_pool_reimburse: 0,
                    tranche_released: tranche,
                }
            }
        }
        XOutcomeCore::BothWrong | XOutcomeCore::TimeoutBothForfeit => XLegSplitCore {
            to_player: 0,
            to_treasury: full_treasury,
            to_prize: full_prize,
            to_pool_reimburse: 0,
            tranche_released: tranche,
        },
        XOutcomeCore::HeteroP1Wins | XOutcomeCore::TimeoutP1Wins => {
            if local_is_p1 {
                XLegSplitCore {
                    to_player: total_win,
                    to_treasury: 0,
                    to_prize: 0,
                    to_pool_reimburse: 0,
                    tranche_released: 0,
                }
            } else {
                XLegSplitCore {
                    to_player: 0,
                    to_treasury: 0,
                    to_prize: 0,
                    to_pool_reimburse: stake,
                    tranche_released: tranche,
                }
            }
        }
        XOutcomeCore::HeteroP2Wins | XOutcomeCore::TimeoutP2Wins => {
            if local_is_p1 {
                XLegSplitCore {
                    to_player: 0,
                    to_treasury: 0,
                    to_prize: 0,
                    to_pool_reimburse: stake,
                    tranche_released: tranche,
                }
            } else {
                XLegSplitCore {
                    to_player: total_win,
                    to_treasury: 0,
                    to_prize: 0,
                    to_pool_reimburse: 0,
                    tranche_released: 0,
                }
            }
        }
    };

    // Postcondition: every lamport of stake + locked tranche is routed exactly once.
    let s1 = split
        .to_player
        .checked_add(split.to_treasury)
        .ok_or(XChainCoreError::ArithmeticOverflow)?;
    let s2 = s1
        .checked_add(split.to_prize)
        .ok_or(XChainCoreError::ArithmeticOverflow)?;
    let s3 = s2
        .checked_add(split.to_pool_reimburse)
        .ok_or(XChainCoreError::ArithmeticOverflow)?;
    let out = s3
        .checked_add(split.tranche_released)
        .ok_or(XChainCoreError::ArithmeticOverflow)?;
    if out != total_win {
        return Err(XChainCoreError::ArithmeticOverflow);
    }

    Ok(split)
}

/// If the match's tournament was already finalized before cross-chain settlement,
/// redirects `to_prize` into `treasury` so no lamports are stranded above the
/// finalized `prize_snapshot` (P2-03).
pub fn route_xleg_prize_for_tournament(
    to_treasury: u64,
    to_prize: u64,
    tournament_finalized: bool,
) -> Result<(u64, u64), XChainCoreError> {
    if tournament_finalized {
        let combined = to_treasury
            .checked_add(to_prize)
            .ok_or(XChainCoreError::ArithmeticOverflow)?;
        Ok((combined, 0))
    } else {
        Ok((to_treasury, to_prize))
    }
}

/// Computes the fixed global step deadline `match_deadline + (step_count + 1) * claim_window_secs`
/// for `step_count ∈ 0..=TERMINAL_STEP_COUNT` (identical on both chains; guarantees every
/// higher step or equivocation proof a full `>= claim_window_secs` response window without
/// any local-timestamp drift across chains).
pub fn step_claim_deadline(
    match_deadline: i64,
    claim_window_secs: u32,
    step_count: u8,
) -> Result<i64, XChainCoreError> {
    if step_count > TERMINAL_STEP_COUNT {
        return Err(XChainCoreError::BadOutcome);
    }
    let mult = (step_count as i64)
        .checked_add(1)
        .ok_or(XChainCoreError::ArithmeticOverflow)?;
    let span = mult
        .checked_mul(claim_window_secs as i64)
        .ok_or(XChainCoreError::ArithmeticOverflow)?;
    match_deadline
        .checked_add(span)
        .ok_or(XChainCoreError::ArithmeticOverflow)
}

/// Computes the fixed global late-mirror rebuttal deadline `match_deadline + 6 * claim_window_secs`,
/// capping late-mirror `open_xclaim` / `LoseAll` supersedes and granting honest victims on a
/// `late_mirror_claim == true` leg a full `W` rebuttal window `[D + 5 * W, D + 6 * W]` (F-03).
pub fn late_mirror_rebuttal_deadline(
    match_deadline: i64,
    claim_window_secs: u32,
) -> Result<i64, XChainCoreError> {
    let span = (LATE_MIRROR_REBUTTAL_WINDOW_MULTIPLIER as i64)
        .checked_mul(claim_window_secs as i64)
        .ok_or(XChainCoreError::ArithmeticOverflow)?;
    match_deadline
        .checked_add(span)
        .ok_or(XChainCoreError::ArithmeticOverflow)
}

/// Computes the fixed global dispute-close deadline `match_deadline + 7 * claim_window_secs`,
/// after which neither leg may accept `supersede_xclaim`, `submit_equivocation_proof`, or
/// non-`LoseAll` `settle_xmatch`.
pub fn dispute_close_deadline(
    match_deadline: i64,
    claim_window_secs: u32,
) -> Result<i64, XChainCoreError> {
    let span = (DISPUTE_CLOSE_WINDOW_MULTIPLIER as i64)
        .checked_mul(claim_window_secs as i64)
        .ok_or(XChainCoreError::ArithmeticOverflow)?;
    match_deadline
        .checked_add(span)
        .ok_or(XChainCoreError::ArithmeticOverflow)
}

/// Computes the fixed global late-mirror `open_xclaim` / `LoseAll`-supersede deadline for
/// `step_count`:
/// `min(match_deadline + (step_count + 2) * claim_window_secs, match_deadline + 6 * claim_window_secs)`.
/// Caps at `late_mirror_rebuttal_deadline` (`D + 6 * W`) so `k = 3` closes at `D + 5 * W`
/// and ALWAYS leaves a full `W` rebuttal window `[D + 5 * W, D + 6 * W]` (HIGH-01 / F-03).
pub fn late_mirror_open_deadline(
    match_deadline: i64,
    claim_window_secs: u32,
    step_count: u8,
) -> Result<i64, XChainCoreError> {
    if step_count > TERMINAL_STEP_COUNT {
        return Err(XChainCoreError::BadOutcome);
    }
    let mult = (step_count as i64)
        .checked_add(2)
        .ok_or(XChainCoreError::ArithmeticOverflow)?;
    let span = mult
        .checked_mul(claim_window_secs as i64)
        .ok_or(XChainCoreError::ArithmeticOverflow)?;
    let step_plus_two = match_deadline
        .checked_add(span)
        .ok_or(XChainCoreError::ArithmeticOverflow)?;
    let rebuttal_end = late_mirror_rebuttal_deadline(match_deadline, claim_window_secs)?;
    if step_plus_two <= rebuttal_end {
        Ok(step_plus_two)
    } else {
        Ok(rebuttal_end)
    }
}

/// Computes the per-match effective dispute-close deadline derived from the match's
/// snapshotted `claim_window_end` (N2):
/// `min(m.claim_window_end - m.claim_window_secs, dispute_close_deadline(D, W))`.
///
/// - For fresh post-upgrade matches (`claim_window_end == D + 8 * W`), returns `D + 7 * W`.
/// - For pre-upgrade in-flight matches (`claim_window_end == D + 7 * W`), returns `D + 6 * W`,
///   preserving a full `W > 2 * skew_margin_secs` dispute-to-settlement gap before
///   `settle_xclaim` opens at `m.claim_window_end + 1`.
pub fn effective_dispute_close_deadline(m: CoreXMatch) -> Result<i64, XChainCoreError> {
    let canonical = dispute_close_deadline(m.match_deadline, m.claim_window_secs)?;
    let snap_bound = m
        .claim_window_end
        .checked_sub(m.claim_window_secs as i64)
        .ok_or(XChainCoreError::ArithmeticOverflow)?;
    if snap_bound < canonical {
        Ok(snap_bound)
    } else {
        Ok(canonical)
    }
}

/// Computes the per-match effective late-mirror rebuttal deadline derived from
/// `effective_dispute_close_deadline(m)` (N2):
/// `min(effective_dispute_close_deadline(m) - m.claim_window_secs, late_mirror_rebuttal_deadline(D, W))`.
///
/// - For fresh post-upgrade matches (`claim_window_end == D + 8 * W`), returns `D + 6 * W`.
/// - For pre-upgrade in-flight matches (`claim_window_end == D + 7 * W`), returns `D + 5 * W`,
///   preserving a full `W` window before `effective_dispute_close_deadline`.
pub fn effective_rebuttal_close_deadline(m: CoreXMatch) -> Result<i64, XChainCoreError> {
    let eff_dispute = effective_dispute_close_deadline(m)?;
    let snap_rebuttal = eff_dispute
        .checked_sub(m.claim_window_secs as i64)
        .ok_or(XChainCoreError::ArithmeticOverflow)?;
    let canonical = late_mirror_rebuttal_deadline(m.match_deadline, m.claim_window_secs)?;
    if snap_rebuttal < canonical {
        Ok(snap_rebuttal)
    } else {
        Ok(canonical)
    }
}

/// Computes the per-match effective late-mirror `open_xclaim` / `LoseAll`-supersede
/// deadline for `step_count` (N2):
/// `min(late_mirror_open_deadline(D, W, step_count), effective_dispute_close_deadline(m))`.
pub fn effective_late_mirror_open_deadline(
    m: CoreXMatch,
    step_count: u8,
) -> Result<i64, XChainCoreError> {
    let canonical = late_mirror_open_deadline(m.match_deadline, m.claim_window_secs, step_count)?;
    let eff_dispute = effective_dispute_close_deadline(m)?;
    if eff_dispute < canonical {
        Ok(eff_dispute)
    } else {
        Ok(canonical)
    }
}

/// Computes the fixed global settlement-open boundary `match_deadline + 8 * claim_window_secs`,
/// bounded by `max_claim_window_secs`. Identical on both chains and never extended by local
/// `block.timestamp`, preventing cross-chain claim-window desync under relay latency.
pub fn claim_window_end(
    match_deadline: i64,
    claim_window_secs: u32,
    max_claim_window_secs: u32,
) -> Result<i64, XChainCoreError> {
    if claim_window_secs > max_claim_window_secs {
        return Err(XChainCoreError::BadConfig);
    }
    let span = (MAX_CLAIM_WINDOW_MULTIPLIER as i64)
        .checked_mul(claim_window_secs as i64)
        .ok_or(XChainCoreError::ArithmeticOverflow)?;
    match_deadline
        .checked_add(span)
        .ok_or(XChainCoreError::ArithmeticOverflow)
}

/// Computes the earliest unix timestamp (exclusive) when `refund_xmatch_timeout`
/// may execute on a `Locked` match:
/// `max(match_deadline + 8 * max_claim_window_secs + 2 * skew, claim_window_end + 2 * skew)`.
pub fn compute_refund_timeout_opens_at(
    match_deadline: i64,
    max_claim_window_secs: u32,
    skew_margin_secs: u32,
    claim_window_end_ts: i64,
) -> Result<i128, XChainCoreError> {
    let skew_margin = 2i128
        .checked_mul(skew_margin_secs as i128)
        .ok_or(XChainCoreError::ArithmeticOverflow)?;
    let worst_case_claim_span = (MAX_CLAIM_WINDOW_MULTIPLIER as i128)
        .checked_mul(max_claim_window_secs as i128)
        .ok_or(XChainCoreError::ArithmeticOverflow)?;
    let pool_mid = (match_deadline as i128)
        .checked_add(worst_case_claim_span)
        .ok_or(XChainCoreError::ArithmeticOverflow)?;
    let pool_opens_at = pool_mid
        .checked_add(skew_margin)
        .ok_or(XChainCoreError::ArithmeticOverflow)?;
    let snapshotted_opens_at = (claim_window_end_ts as i128)
        .checked_add(skew_margin)
        .ok_or(XChainCoreError::ArithmeticOverflow)?;
    if pool_opens_at >= snapshotted_opens_at {
        Ok(pool_opens_at)
    } else {
        Ok(snapshotted_opens_at)
    }
}

// ---------------------------------------------------------------------------
// Status & transition guards
// ---------------------------------------------------------------------------

/// Returns `true` iff a match is in `Funded` status and eligible for `lock_xtranche`.
pub fn can_lock_xtranche(m: CoreXMatch) -> bool {
    matches!(m.status, XMatchStatusCore::Funded)
}

/// Returns `true` iff terminal cert settlement (`settle_xmatch`) is permitted for any outcome:
/// `Locked`, or `Claiming` when `!m.local_equivocated` (CRIT-1: `m.counter_equivocated` never
/// blocks a 3-of-3 co-signed `OutcomeCert`; `plan_settle_xmatch` additionally allows `LoseAll`
/// even when `m.local_equivocated`).
pub fn can_settle_xmatch(m: CoreXMatch) -> bool {
    match m.status {
        XMatchStatusCore::Locked => true,
        XMatchStatusCore::Claiming => !m.local_equivocated,
        XMatchStatusCore::None
        | XMatchStatusCore::Funded
        | XMatchStatusCore::Settled
        | XMatchStatusCore::ClaimSettled
        | XMatchStatusCore::RefundedNoCert
        | XMatchStatusCore::RefundedTimeout => false,
    }
}

/// Returns `true` iff `status` is terminal and rent may be reclaimed via `close_xmatch`.
pub fn can_close_xmatch(status: XMatchStatusCore) -> bool {
    matches!(
        status,
        XMatchStatusCore::Settled
            | XMatchStatusCore::ClaimSettled
            | XMatchStatusCore::RefundedNoCert
            | XMatchStatusCore::RefundedTimeout
    )
}

/// Returns `true` iff `submit_equivocation_proof` may execute for `m`.
/// Rejecting repeated counter-equivocation proofs (`!m.counter_equivocated`)
/// ensures equivocation can extend the claim window at most once per match.
pub fn can_submit_counter_equivocation(m: CoreXMatch) -> bool {
    let active = matches!(
        m.status,
        XMatchStatusCore::Locked | XMatchStatusCore::Claiming
    );
    active && !m.counter_equivocated
}

/// Returns `true` iff `prove_local_equivocation` may execute for `m`.
/// Rejecting repeated local-equivocation proofs (`!m.local_equivocated`)
/// mirrors EVM `CrossChainGame.proveLocalEquivocation` (F3-7).
pub fn can_prove_local_equivocation(m: CoreXMatch) -> bool {
    let active = matches!(
        m.status,
        XMatchStatusCore::Locked | XMatchStatusCore::Claiming
    );
    active && !m.local_equivocated
}

/// Validates an outcome certificate's `(outcome_kind, step_count)` pair for `settle_xmatch`.
pub fn validate_terminal_outcome(
    outcome_kind: u8,
    step_count: u8,
) -> Result<XOutcomeCore, XChainCoreError> {
    let outcome = outcome_from_u8(outcome_kind).ok_or(XChainCoreError::BadOutcome)?;
    if step_count != TERMINAL_STEP_COUNT && !is_timeout_outcome(outcome) {
        return Err(XChainCoreError::BadOutcome);
    }
    Ok(outcome)
}

/// Validates a checkpoint step count on `open_xclaim` (`0..=TERMINAL_STEP_COUNT`).
pub fn validate_open_claim_step(step_count: u8) -> Result<(), XChainCoreError> {
    if step_count > TERMINAL_STEP_COUNT {
        return Err(XChainCoreError::BadOutcome);
    }
    Ok(())
}

/// Validates `open_xclaim` status and fixed global step window
/// (`match_deadline + (step_count + 1) * claim_window_secs`), returning `is_late_mirror`.
/// Bounded by `effective_dispute_close_deadline(m)` and `effective_late_mirror_open_deadline`
/// (`min(late_mirror_open_deadline(D, W, step_count), effective_dispute_close_deadline(m))`)
/// so pre-upgrade `7 * W` matches retain a full `W` gap before settlement (HIGH-01 / N2).
pub fn validate_open_xclaim_window(
    m: CoreXMatch,
    _pool: CoreXPool,
    step_count: u8,
    now: i64,
) -> Result<bool, XChainCoreError> {
    let is_locked = matches!(m.status, XMatchStatusCore::Locked);
    if !is_locked || m.local_equivocated {
        return Err(XChainCoreError::InvalidStatus);
    }
    validate_open_claim_step(step_count)?;
    let dispute_end = effective_dispute_close_deadline(m)?;
    if now > dispute_end {
        return Err(XChainCoreError::DeadlinePassed);
    }
    let step_end = step_claim_deadline(m.match_deadline, m.claim_window_secs, step_count)?;
    let is_late_mirror = now > step_end;
    if is_late_mirror {
        let late_end = effective_late_mirror_open_deadline(m, step_count)?;
        if now > late_end {
            return Err(XChainCoreError::DeadlinePassed);
        }
    }
    Ok(is_late_mirror)
}

/// Validates `supersede_xclaim` status and per-match effective dispute-close deadline
/// (`effective_dispute_close_deadline(m)` = `min(m.claim_window_end - W, D + 7 * W)`, N2).
pub fn validate_supersede_window(m: CoreXMatch, now: i64) -> Result<(), XChainCoreError> {
    if !matches!(m.status, XMatchStatusCore::Claiming) {
        return Err(XChainCoreError::InvalidStatus);
    }
    let dispute_end = effective_dispute_close_deadline(m)?;
    if now > dispute_end {
        return Err(XChainCoreError::DeadlinePassed);
    }
    Ok(())
}

/// Validates a checkpoint step count on `supersede_xclaim`: equivocation verdicts are
/// final, and `step_count` must strictly increase within `0..=TERMINAL_STEP_COUNT`.
pub fn validate_supersede_step(m: CoreXMatch, step_count: u8) -> Result<(), XChainCoreError> {
    if m.local_equivocated || m.best_step_count == EQUIVOCATION_FINAL_STEP {
        return Err(XChainCoreError::BadOutcome);
    }
    if step_count <= m.best_step_count || step_count > TERMINAL_STEP_COUNT {
        return Err(XChainCoreError::BadOutcome);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Pool & match state-machine transitions
// ---------------------------------------------------------------------------

/// Initializes a clean `CoreXPool` with zero free/locked balance.
pub fn plan_initialize_xpool(
    max_tranche_lamports: u64,
    max_claim_window_secs: u32,
    skew_margin_secs: u32,
) -> Result<CoreXPool, XChainCoreError> {
    if max_tranche_lamports == 0 {
        return Err(XChainCoreError::BadConfig);
    }
    if skew_margin_secs == 0 {
        return Err(XChainCoreError::BadConfig);
    }
    let two_skew = (skew_margin_secs as u64)
        .checked_mul(2)
        .ok_or(XChainCoreError::ArithmeticOverflow)?;
    if (max_claim_window_secs as u64) <= two_skew {
        return Err(XChainCoreError::BadConfig);
    }
    Ok(CoreXPool {
        free_lamports: 0,
        locked_lamports: 0,
        max_tranche_lamports,
        max_claim_window_secs,
        skew_margin_secs,
    })
}

/// Credits `amount` into `pool.free_lamports`.
pub fn plan_pool_deposit(pool: CoreXPool, amount: u64) -> Result<CoreXPool, XChainCoreError> {
    if amount == 0 {
        return Err(XChainCoreError::BadConfig);
    }
    let next_free = pool
        .free_lamports
        .checked_add(amount)
        .ok_or(XChainCoreError::ArithmeticOverflow)?;
    Ok(CoreXPool {
        free_lamports: next_free,
        locked_lamports: pool.locked_lamports,
        max_tranche_lamports: pool.max_tranche_lamports,
        max_claim_window_secs: pool.max_claim_window_secs,
        skew_margin_secs: pool.skew_margin_secs,
    })
}

/// Debits `amount` from `pool.free_lamports` (never touching `locked_lamports`),
/// enforcing the pool account's rent floor.
pub fn plan_pool_withdraw(
    pool: CoreXPool,
    amount: u64,
    pool_lamports: u64,
    pool_rent_floor: u64,
) -> Result<CoreXPool, XChainCoreError> {
    if amount > pool.free_lamports {
        return Err(XChainCoreError::PoolInsufficient);
    }
    let after_lamports = pool_lamports.saturating_sub(amount);
    if after_lamports < pool_rent_floor {
        return Err(XChainCoreError::PoolInsufficient);
    }
    let next_free = pool
        .free_lamports
        .checked_sub(amount)
        .ok_or(XChainCoreError::ArithmeticOverflow)?;
    Ok(CoreXPool {
        free_lamports: next_free,
        locked_lamports: pool.locked_lamports,
        max_tranche_lamports: pool.max_tranche_lamports,
        max_claim_window_secs: pool.max_claim_window_secs,
        skew_margin_secs: pool.skew_margin_secs,
    })
}

/// Pure numeric projection of the `XPoolShortfall` companion PDA (`CHAIN-2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoreXPoolShortfall {
    pub total_shortfall_lamports: u64,
    pub total_pending_shortfall_lamports: u64,
}

/// Pure numeric projection of the `XMatchShortfall` companion PDA (`CHAIN-2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoreXMatchShortfall {
    pub pending_shortfall_lamports: u64,
    pub owed_shortfall_lamports: u64,
}

/// Pure settlement plan for permissionless `claim_xshortfall` (`CHAIN-2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClaimShortfallPlan {
    pub pool: CoreXPool,
    pub pool_shortfall: CoreXPoolShortfall,
    pub match_shortfall: CoreXMatchShortfall,
    pub paid_lamports: u64,
}

/// Blocks `xpool_withdraw` while any owed (`total_shortfall_lamports`) or
/// unsettled clamped (`total_pending_shortfall_lamports`) shortfall remains (`CHAIN-2`).
pub fn check_pool_withdraw_shortfall_clear(
    shortfall: CoreXPoolShortfall,
) -> Result<(), XChainCoreError> {
    let total = shortfall
        .total_shortfall_lamports
        .checked_add(shortfall.total_pending_shortfall_lamports)
        .ok_or(XChainCoreError::ArithmeticOverflow)?;
    if total > 0 {
        return Err(XChainCoreError::ShortfallOutstanding);
    }
    Ok(())
}

/// Returns `pool.free_lamports` available for locking new tranches net of senior
/// owed player shortfalls (`total_shortfall_lamports`, `CHAIN-2` / EVM `CHAIN-3` parity).
/// Non-operators strictly fail `PoolInsufficient` whenever `pool.free_lamports < total_shortfall`.
pub fn available_pool_free_for_lock(
    pool: CoreXPool,
    shortfall: CoreXPoolShortfall,
    is_operator: bool,
) -> Result<u64, XChainCoreError> {
    if !is_operator && pool.free_lamports < shortfall.total_shortfall_lamports {
        return Err(XChainCoreError::PoolInsufficient);
    }
    Ok(pool
        .free_lamports
        .saturating_sub(shortfall.total_shortfall_lamports))
}

/// Records `signed_tranche - locked_tranche` as pending shortfall on a clamped
/// operator mirror-lock (`CHAIN-2`).
pub fn plan_accrue_pending_shortfall(
    pool_shortfall: CoreXPoolShortfall,
    signed_tranche: u64,
    locked_tranche: u64,
) -> Result<(CoreXPoolShortfall, CoreXMatchShortfall, u64), XChainCoreError> {
    let delta = signed_tranche
        .checked_sub(locked_tranche)
        .ok_or(XChainCoreError::ArithmeticOverflow)?;
    if delta == 0 {
        return Ok((
            pool_shortfall,
            CoreXMatchShortfall {
                pending_shortfall_lamports: 0,
                owed_shortfall_lamports: 0,
            },
            0,
        ));
    }
    let next_pending_total = pool_shortfall
        .total_pending_shortfall_lamports
        .checked_add(delta)
        .ok_or(XChainCoreError::ArithmeticOverflow)?;
    Ok((
        CoreXPoolShortfall {
            total_shortfall_lamports: pool_shortfall.total_shortfall_lamports,
            total_pending_shortfall_lamports: next_pending_total,
        },
        CoreXMatchShortfall {
            pending_shortfall_lamports: delta,
            owed_shortfall_lamports: 0,
        },
        delta,
    ))
}

/// Clears a clamped match's pending shortfall on `refund_xmatch_timeout` (`CHAIN-2`).
pub fn plan_clear_pending_shortfall(
    pool_shortfall: CoreXPoolShortfall,
    match_shortfall: CoreXMatchShortfall,
) -> (CoreXPoolShortfall, CoreXMatchShortfall) {
    let pending = match_shortfall.pending_shortfall_lamports;
    let next_pending_total = pool_shortfall
        .total_pending_shortfall_lamports
        .saturating_sub(pending);
    (
        CoreXPoolShortfall {
            total_shortfall_lamports: pool_shortfall.total_shortfall_lamports,
            total_pending_shortfall_lamports: next_pending_total,
        },
        CoreXMatchShortfall {
            pending_shortfall_lamports: 0,
            owed_shortfall_lamports: match_shortfall.owed_shortfall_lamports,
        },
    )
}

/// Releases pending shortfall on settlement and promotes it to owed shortfall
/// iff the local player won (`WinAll`, `CHAIN-2` / EVM `P0-06` parity).
pub fn plan_settle_shortfall(
    pool_shortfall: CoreXPoolShortfall,
    match_shortfall: CoreXMatchShortfall,
    outcome: XOutcomeCore,
    local_is_p1: bool,
) -> Result<(CoreXPoolShortfall, CoreXMatchShortfall, u64), XChainCoreError> {
    let pending = match_shortfall.pending_shortfall_lamports;
    let (cleared_pool, cleared_match) =
        plan_clear_pending_shortfall(pool_shortfall, match_shortfall);
    if pending == 0 || !is_xleg_win_all(outcome, local_is_p1) {
        return Ok((cleared_pool, cleared_match, 0));
    }
    let next_total_owed = cleared_pool
        .total_shortfall_lamports
        .checked_add(pending)
        .ok_or(XChainCoreError::ArithmeticOverflow)?;
    let next_match_owed = cleared_match
        .owed_shortfall_lamports
        .checked_add(pending)
        .ok_or(XChainCoreError::ArithmeticOverflow)?;
    Ok((
        CoreXPoolShortfall {
            total_shortfall_lamports: next_total_owed,
            total_pending_shortfall_lamports: cleared_pool.total_pending_shortfall_lamports,
        },
        CoreXMatchShortfall {
            pending_shortfall_lamports: 0,
            owed_shortfall_lamports: next_match_owed,
        },
        pending,
    ))
}

/// Plans permissionless full or partial reimbursement of a winning player's owed
/// mirror-lock shortfall from `pool.free_lamports` respecting the pool rent floor (`CHAIN-2`).
///
/// When `min_player_post_balance > 0` (non-executable, non-forbidden System account with empty
/// data), rejects sub-rent payouts (`player_lamports + pay < min_player_post_balance`) with
/// `PoolInsufficient` so a partial dust deposit can never trigger treasury diversion or erase
/// senior player debt on a 0-lamport EOA.
pub fn plan_claim_xshortfall(
    pool: CoreXPool,
    pool_shortfall: CoreXPoolShortfall,
    match_shortfall: CoreXMatchShortfall,
    pool_lamports: u64,
    pool_rent_floor: u64,
    player_lamports: u64,
    min_player_post_balance: u64,
) -> Result<ClaimShortfallPlan, XChainCoreError> {
    let owed = match_shortfall.owed_shortfall_lamports;
    if owed == 0 {
        return Err(XChainCoreError::NothingToClaim);
    }
    let spendable_lamports = pool_lamports.saturating_sub(pool_rent_floor);
    let avail = if pool.free_lamports < spendable_lamports {
        pool.free_lamports
    } else {
        spendable_lamports
    };
    if avail == 0 {
        return Err(XChainCoreError::PoolInsufficient);
    }
    let pay = if avail < owed { avail } else { owed };
    if player_lamports.saturating_add(pay) < min_player_post_balance {
        return Err(XChainCoreError::PoolInsufficient);
    }
    let next_free = pool
        .free_lamports
        .checked_sub(pay)
        .ok_or(XChainCoreError::ArithmeticOverflow)?;
    let next_owed = owed
        .checked_sub(pay)
        .ok_or(XChainCoreError::ArithmeticOverflow)?;
    let next_total_owed = pool_shortfall.total_shortfall_lamports.saturating_sub(pay);
    Ok(ClaimShortfallPlan {
        pool: CoreXPool {
            free_lamports: next_free,
            locked_lamports: pool.locked_lamports,
            max_tranche_lamports: pool.max_tranche_lamports,
            max_claim_window_secs: pool.max_claim_window_secs,
            skew_margin_secs: pool.skew_margin_secs,
        },
        pool_shortfall: CoreXPoolShortfall {
            total_shortfall_lamports: next_total_owed,
            total_pending_shortfall_lamports: pool_shortfall.total_pending_shortfall_lamports,
        },
        match_shortfall: CoreXMatchShortfall {
            pending_shortfall_lamports: match_shortfall.pending_shortfall_lamports,
            owed_shortfall_lamports: next_owed,
        },
        paid_lamports: pay,
    })
}

/// Validates and plans an authority-gated `update_xpool_config` transition (`CHAIN-6` / `ISA-CHAIN-5`).
///
/// Safety invariants preserved across live matches (since fixed-layout 211-byte
/// `XChainMatch` accounts do not snapshot pool timing parameters):
/// 1. `max_claim_window_secs` and `skew_margin_secs` are immutable after pool
///    initialization so live `refund_xmatch_nocert` (`CRIT-2`), `lock_xtranche`
///    (`CHAIN-4`), and `refund_xmatch_timeout` (`SF1`) deadlines can never shift.
/// 2. When `daily_window` is provided, enforces `max_tranche_lamports <= daily_tranche_cap`
///    so raising `max_tranche_lamports` can never violate the M6 rolling daily cap invariant.
/// 3. Rotating `operator_signer` or lowering `max_tranche_lamports` requires full pool
///    quiescence (`pool.locked_lamports == 0 && pool_shortfall.total_pending_shortfall_lamports == 0
///    && funded_match_count == 0`) so neither live `Funded` nor `Locked`/clamped matches
///    can have their certs invalidated or be orphaned into risk-free `refund_xmatch_nocert`.
/// 4. Raising `max_tranche_lamports` (within `daily_tranche_cap`) or rotating only the SOL
///    `operator` hot wallet is monotone-safe and permitted while matches are active.
#[allow(clippy::too_many_arguments)]
pub fn plan_update_xpool_config(
    pool: CoreXPool,
    pool_shortfall: CoreXPoolShortfall,
    daily_window: Option<DailyTrancheWindow>,
    funded_match_count: u64,
    operator_signer_changed: bool,
    max_tranche_lamports: u64,
    max_claim_window_secs: u32,
    skew_margin_secs: u32,
) -> Result<CoreXPool, XChainCoreError> {
    if max_tranche_lamports == 0 {
        return Err(XChainCoreError::BadConfig);
    }
    let validated = plan_initialize_xpool(
        max_tranche_lamports,
        max_claim_window_secs,
        skew_margin_secs,
    )?;
    if validated.max_claim_window_secs != pool.max_claim_window_secs
        || validated.skew_margin_secs != pool.skew_margin_secs
    {
        return Err(XChainCoreError::BadConfig);
    }
    if let Some(w) = daily_window {
        if max_tranche_lamports > w.daily_tranche_cap {
            return Err(XChainCoreError::BadConfig);
        }
    }
    let requires_quiescence =
        operator_signer_changed || max_tranche_lamports < pool.max_tranche_lamports;
    if requires_quiescence
        && (pool.locked_lamports > 0
            || pool_shortfall.total_pending_shortfall_lamports > 0
            || funded_match_count > 0)
    {
        return Err(XChainCoreError::BadConfig);
    }
    Ok(CoreXPool {
        free_lamports: pool.free_lamports,
        locked_lamports: pool.locked_lamports,
        max_tranche_lamports,
        max_claim_window_secs: pool.max_claim_window_secs,
        skew_margin_secs: pool.skew_margin_secs,
    })
}

/// Validates deadlines (including upper bounds `MAX_FUND_WINDOW_SECS` and
/// `MAX_MATCH_DURATION_SECS`, N1) and constructs the initial `Funded` match state.
pub fn plan_create_xmatch(
    player_is_p1: bool,
    stake_lamports: u64,
    fund_deadline: i64,
    match_deadline: i64,
    now: i64,
) -> Result<CoreXMatch, XChainCoreError> {
    if stake_lamports == 0 {
        return Err(XChainCoreError::BadConfig);
    }
    if fund_deadline <= now || match_deadline <= fund_deadline {
        return Err(XChainCoreError::DeadlinePassed);
    }
    let max_fund_deadline = now
        .checked_add(MAX_FUND_WINDOW_SECS)
        .ok_or(XChainCoreError::ArithmeticOverflow)?;
    if fund_deadline > max_fund_deadline {
        return Err(XChainCoreError::BadConfig);
    }
    let max_match_deadline = now
        .checked_add(MAX_MATCH_DURATION_SECS)
        .ok_or(XChainCoreError::ArithmeticOverflow)?;
    if match_deadline > max_match_deadline {
        return Err(XChainCoreError::BadConfig);
    }
    Ok(CoreXMatch {
        flags: pack_initial_flags(player_is_p1),
        stake_lamports,
        tranche_lamports: 0,
        fund_deadline,
        match_deadline,
        locked_at: 0,
        claim_window_end: 0,
        claim_window_secs: 0,
        best_step_count: 0,
        best_outcome_kind: 0,
        local_equivocated: false,
        counter_equivocated: false,
        status: XMatchStatusCore::Funded,
    })
}

/// Evaluates the rolling aggregate daily tranche cap + window rollover (M6):
/// resets `locked_in_window` to 0 and anchors `window_start = now` whenever
/// `now >= window_start + window_secs`, then enforces `locked + tranche <= cap`.
pub fn plan_daily_tranche_rollover(
    window: DailyTrancheWindow,
    tranche_lamports: u64,
    now: i64,
) -> Result<DailyTrancheWindow, XChainCoreError> {
    if window.window_secs <= 0 {
        return Err(XChainCoreError::BadConfig);
    }
    let window_end = window
        .window_start
        .checked_add(window.window_secs)
        .ok_or(XChainCoreError::ArithmeticOverflow)?;
    let new_window = now >= window_end;
    let base_locked = if new_window {
        0u64
    } else {
        window.locked_in_window
    };
    let next_locked = base_locked
        .checked_add(tranche_lamports)
        .ok_or(XChainCoreError::DailyTrancheCapExceeded)?;
    if next_locked > window.daily_tranche_cap {
        return Err(XChainCoreError::DailyTrancheCapExceeded);
    }
    let next_start = if new_window { now } else { window.window_start };
    Ok(DailyTrancheWindow {
        daily_tranche_cap: window.daily_tranche_cap,
        window_start: next_start,
        locked_in_window: next_locked,
        window_secs: window.window_secs,
    })
}

/// Rolling-window update for `is_operator` mirror-locks (`F-P0-02` / `S02-P0-01`).
///
/// Rolls over the window on `now >= window_end` and saturating-adds `tranche_lamports`
/// into `locked_in_window` WITHOUT reverting `DailyTrancheCapExceeded`, so unsynchronized
/// cross-chain 24h cap rollovers can never block the watchtower from mirror-locking an
/// opposite leg while still keeping permissionless callers strictly capped.
pub fn plan_daily_tranche_rollover_operator(
    window: DailyTrancheWindow,
    tranche_lamports: u64,
    now: i64,
) -> Result<DailyTrancheWindow, XChainCoreError> {
    if window.window_secs <= 0 {
        return Err(XChainCoreError::BadConfig);
    }
    let window_end = window
        .window_start
        .checked_add(window.window_secs)
        .ok_or(XChainCoreError::ArithmeticOverflow)?;
    let new_window = now >= window_end;
    let base_locked = if new_window {
        0u64
    } else {
        window.locked_in_window
    };
    let next_locked = base_locked.saturating_add(tranche_lamports);
    let next_start = if new_window { now } else { window.window_start };
    Ok(DailyTrancheWindow {
        daily_tranche_cap: window.daily_tranche_cap,
        window_start: next_start,
        locked_in_window: next_locked,
        window_secs: window.window_secs,
    })
}

/// Transitions `Funded -> Locked`, moving `effective_tranche` from `pool.free_lamports`
/// to `pool.locked_lamports`, enforcing `max_tranche_lamports`, pool solvency, optional
/// rolling daily tranche cap/window rollover, `2 * skew_margin_secs < claim_window_secs <= max_claim_window_secs`,
/// and W2-CRIT-1 split lock window / CRIT-2 lock-vs-refundNoCert deadline separation:
/// - Validates `2 * pool.skew_margin_secs < claim_window_secs <= pool.max_claim_window_secs`
///   FIRST so `in_exclusive_mirror_window` can never be gamed with an invalid window.
/// - If `is_operator` (`F-P0-02` / `S02-P0-01` / `ISA-CHAIN-2`): exclusive mirror-lock
///   grace window `(fund_deadline - W, fund_deadline]` (`W = claim_window_secs > 2*skew`),
///   enforcing `now <= m.fund_deadline` and `now < m.match_deadline`. ONLY inside
///   `in_exclusive_mirror_window` is the operator exempt from `DailyTrancheCapExceeded`
///   (saturating-added into window) and `PoolInsufficient` (clamping `effective_tranche`
///   to `pool.free_lamports` and setting `MIRROR_LOCK_CLAMPED_FLAG`); outside the exclusive
///   mirror window, operator locks strictly enforce both `daily_tranche_cap` and
///   `pool.free_lamports` (100% parity with EVM `CrossChainGame.sol`).
/// - Otherwise (`!is_operator`): enforces `check_quote_freshness`, `now <= m.fund_deadline`,
///   `now + claim_window_secs <= m.fund_deadline`,
///   `quote_timestamp + quote_max_age_secs <= m.fund_deadline`, `now < m.match_deadline`,
///   `tranche_lamports <= pool.free_lamports`, and `daily_tranche_cap`.
#[allow(clippy::too_many_arguments, clippy::cast_sign_loss)]
pub fn plan_lock_tranche(
    m: CoreXMatch,
    pool: CoreXPool,
    daily_window: Option<DailyTrancheWindow>,
    tranche_lamports: u64,
    claim_window_secs: u32,
    quote_timestamp: u64,
    quote_max_age_secs: u32,
    now: i64,
    is_operator: bool,
) -> Result<LockTranchePlan, XChainCoreError> {
    if !can_lock_xtranche(m) {
        return Err(XChainCoreError::InvalidStatus);
    }
    if m.fund_deadline < 0 {
        return Err(XChainCoreError::DeadlinePassed);
    }
    let min_window = pool
        .skew_margin_secs
        .checked_mul(2)
        .ok_or(XChainCoreError::ArithmeticOverflow)?;
    if claim_window_secs <= min_window || claim_window_secs > pool.max_claim_window_secs {
        return Err(XChainCoreError::BadConfig);
    }
    let lock_window_limit = now
        .checked_add(claim_window_secs as i64)
        .ok_or(XChainCoreError::ArithmeticOverflow)?;
    // Exclusive mirror-lock grace window: (fund_deadline - W, fund_deadline] where
    // W = claim_window_secs > 2*skew. Widening from (F - 2*S, F] to (F - W, F] gives
    // operators a full W mirror-lock window under per-chain UTC skew |t_i - tau| <= S
    // and single-chain censorship C (C + Δ_relay + 2*S < W).
    // Clamping tranche_lamports to pool.free_lamports is strictly restricted to this
    // window so an operator can never clamp normal matches during the open lock period (P0-06).
    let in_exclusive_mirror_window = lock_window_limit > m.fund_deadline;
    if is_operator {
        if now > m.fund_deadline || now >= m.match_deadline {
            return Err(XChainCoreError::DeadlinePassed);
        }
    } else {
        check_quote_freshness(quote_timestamp, quote_max_age_secs, now)?;
        let quote_valid_until = (quote_timestamp as u128)
            .checked_add(quote_max_age_secs as u128)
            .ok_or(XChainCoreError::ArithmeticOverflow)?;
        if now > m.fund_deadline
            || in_exclusive_mirror_window
            || quote_valid_until > (m.fund_deadline as u128)
            || now >= m.match_deadline
        {
            return Err(XChainCoreError::DeadlinePassed);
        }
    }
    if tranche_lamports == 0 {
        return Err(XChainCoreError::BadConfig);
    }
    if tranche_lamports > pool.max_tranche_lamports {
        return Err(XChainCoreError::TrancheTooLarge);
    }
    let (effective_tranche, mirror_clamped) = if tranche_lamports <= pool.free_lamports {
        (tranche_lamports, false)
    } else if is_operator && in_exclusive_mirror_window {
        (pool.free_lamports, true)
    } else {
        return Err(XChainCoreError::PoolInsufficient);
    };
    let next_daily_window = match daily_window {
        Some(w) => {
            if is_operator && in_exclusive_mirror_window {
                Some(plan_daily_tranche_rollover_operator(
                    w,
                    effective_tranche,
                    now,
                )?)
            } else {
                Some(plan_daily_tranche_rollover(w, effective_tranche, now)?)
            }
        }
        None => None,
    };
    let window_end = claim_window_end(
        m.match_deadline,
        claim_window_secs,
        pool.max_claim_window_secs,
    )?;
    let next_free = pool
        .free_lamports
        .checked_sub(effective_tranche)
        .ok_or(XChainCoreError::ArithmeticOverflow)?;
    let next_locked = pool
        .locked_lamports
        .checked_add(effective_tranche)
        .ok_or(XChainCoreError::ArithmeticOverflow)?;

    let mut next_match = m;
    if mirror_clamped {
        next_match.flags = set_mirror_lock_clamped_flag(next_match.flags);
    }
    next_match.tranche_lamports = effective_tranche;
    next_match.locked_at = now;
    next_match.claim_window_secs = claim_window_secs;
    next_match.claim_window_end = window_end;
    next_match.status = XMatchStatusCore::Locked;

    let next_pool = CoreXPool {
        free_lamports: next_free,
        locked_lamports: next_locked,
        max_tranche_lamports: pool.max_tranche_lamports,
        max_claim_window_secs: pool.max_claim_window_secs,
        skew_margin_secs: pool.skew_margin_secs,
    };

    Ok(LockTranchePlan {
        xmatch: next_match,
        pool: next_pool,
        daily_window: next_daily_window,
    })
}

/// Transitions `Locked -> Claiming` on a verified co-signed checkpoint, enforcing
/// fixed global step-indexed windows (`D + (step_count + 1) * W`) and late-mirror
/// `LoseAll`-only rules without mutating `claim_window_end` (`D + 8 * W`).
pub fn plan_open_xclaim(
    m: CoreXMatch,
    pool: CoreXPool,
    cp: CoreCheckpoint,
    now: i64,
) -> Result<CoreXMatch, XChainCoreError> {
    let is_late_mirror = validate_open_xclaim_window(m, pool, cp.step_count, now)?;
    let claimed_outcome = derive_claim_outcome(
        cp.step_count,
        cp.p1_guess,
        cp.p2_guess,
        cp.first_committer,
        cp.matchup_type,
    );
    let mut next = m;
    if is_late_mirror {
        if !is_xleg_lose_all(claimed_outcome, flag_is_p1(next.flags)) {
            return Err(XChainCoreError::DeadlinePassed);
        }
        next.flags = set_late_mirror_claim_flag(next.flags);
    }
    next.status = XMatchStatusCore::Claiming;
    next.best_step_count = cp.step_count;
    next.best_outcome_kind = outcome_to_u8(claimed_outcome);
    Ok(next)
}

/// Advances an active `Claiming` match with a strictly higher verified checkpoint step
/// (`best_step_count < step_count <= TERMINAL_STEP_COUNT`) within the unified 8-window
/// fixed global schedule (byte-for-byte parity with EVM `CrossChainGame.supersedeClaim`):
/// - Normal window (`now <= step_claim_deadline(D, W, k)` = `D + (k + 1) * W`): any valid step,
///   uncapped (`raw_outcome`), clearing `LATE_MIRROR_CLAIM_FLAG` (`ISA-CHAIN-1`) so a prior
///   permissionless lower-step late-mirror claim can never poison an honest in-window `WinAll`.
/// - Past `step_end` (`now > D + (k + 1) * W`, always bounded by `dispute_close_deadline` `D + 7 * W`):
///   - Branch A (F-01 — `WinAll -> non-WinAll` downgrade): allowed up to `D + 7 * W` so watchtowers
///     can always mirror an opposite-leg non-`WinAll` outcome (even a `D + 6 * W` late-mirror rebuttal)
///     onto a `WinAll` leg with zero float drain.
///   - Branch B (Late-mirror `LoseAll` supersede): capped at `effective_late_mirror_open_deadline(m, k)`
///     (`min(D + (k + 2) * W, D + 6 * W)`) and sets `LATE_MIRROR_CLAIM_FLAG`, guaranteeing `k = 3`
///     closes at `D + 5 * W` with a full `[D + 5 * W, D + 6 * W]` rebuttal window.
///   - Branch C (F-03 — Rebuttal on `late_mirror_claim == true`): allowed up to
///     `effective_rebuttal_close_deadline(m)` (`D + 6 * W` on 8W, `D + 5 * W` on 7W);
///     caps `WinAll` via `cap_late_mirror_outcome(true, ...)` so late rebuttals past `step_end`
///     can never draw operator float and leave `[D + 6 * W, D + 7 * W]` for watchtower mirroring.
///   - Branch D: otherwise returns `Err(XChainCoreError::DeadlinePassed)`.
pub fn plan_supersede_xclaim(
    m: CoreXMatch,
    cp: CoreCheckpoint,
    now: i64,
) -> Result<CoreXMatch, XChainCoreError> {
    validate_supersede_window(m, now)?;
    validate_supersede_step(m, cp.step_count)?;
    let mut next = m;
    let local_is_p1 = flag_is_p1(next.flags);
    let raw_outcome = derive_claim_outcome(
        cp.step_count,
        cp.p1_guess,
        cp.p2_guess,
        cp.first_committer,
        cp.matchup_type,
    );
    let step_end = step_claim_deadline(next.match_deadline, next.claim_window_secs, cp.step_count)?;
    let prev_outcome =
        outcome_from_u8(next.best_outcome_kind).ok_or(XChainCoreError::BadOutcome)?;
    let final_outcome = if now <= step_end {
        next.flags = clear_late_mirror_claim_flag(next.flags);
        raw_outcome
    } else {
        let is_win_all_downgrade = is_xleg_win_all(prev_outcome, local_is_p1)
            && !is_xleg_win_all(raw_outcome, local_is_p1);
        let new_is_lose_all = is_xleg_lose_all(raw_outcome, local_is_p1);
        if is_win_all_downgrade {
            // Branch A (F-01 / N2): allowed up to `effective_dispute_close_deadline(m)`
            // (`min(m.claim_window_end - W, D + 7 * W)`), already enforced by
            // `validate_supersede_window`.
            raw_outcome
        } else if new_is_lose_all {
            let late_end = effective_late_mirror_open_deadline(next, cp.step_count)?;
            if now > late_end {
                return Err(XChainCoreError::DeadlinePassed);
            }
            next.flags = set_late_mirror_claim_flag(next.flags);
            raw_outcome
        } else if flag_is_late_mirror_claim(next.flags) {
            let rebuttal_end = effective_rebuttal_close_deadline(next)?;
            if now > rebuttal_end {
                return Err(XChainCoreError::DeadlinePassed);
            }
            cap_late_mirror_outcome(true, raw_outcome, local_is_p1)
        } else {
            return Err(XChainCoreError::DeadlinePassed);
        }
    };
    next.best_step_count = cp.step_count;
    next.best_outcome_kind = outcome_to_u8(final_outcome);
    Ok(next)
}

/// Records a proven counterparty equivocation (`Locked | Claiming -> Claiming`, at most once)
/// up to `effective_dispute_close_deadline(m)` (`min(m.claim_window_end - W, D + 7 * W)`, N2),
/// preserving a full `W - S > S` watchtower window to submit `prove_local_equivocation` on
/// the opposite leg before `settle_xclaim` opens at `m.claim_window_end + 1`.
/// Clears `LATE_MIRROR_CLAIM_FLAG` (`ISA-CHAIN-1`) and preserves uncapped `raw` verdict so
/// prior late-mirror claims cannot strip equivocation slash profit from an honest player.
/// Rejects out-of-range steps (`> TERMINAL_STEP_COUNT`).
pub fn plan_counter_equivocation(
    m: CoreXMatch,
    step_a: u8,
    step_b: u8,
    digests_distinct: bool,
    now: i64,
) -> Result<CoreXMatch, XChainCoreError> {
    if !can_submit_counter_equivocation(m) {
        return Err(XChainCoreError::InvalidStatus);
    }
    let dispute_end = effective_dispute_close_deadline(m)?;
    if now > dispute_end {
        return Err(XChainCoreError::DeadlinePassed);
    }
    if step_a > TERMINAL_STEP_COUNT || step_a != step_b || !digests_distinct {
        return Err(XChainCoreError::BadOutcome);
    }
    let mut next = m;
    next.counter_equivocated = true;
    next.status = XMatchStatusCore::Claiming;
    let local_is_p1 = flag_is_p1(next.flags);
    let raw = equivocation_outcome(local_is_p1, next.local_equivocated, true);
    next.flags = clear_late_mirror_claim_flag(next.flags);
    next.best_outcome_kind = outcome_to_u8(raw);
    next.best_step_count = EQUIVOCATION_FINAL_STEP;
    Ok(next)
}

/// Records a proven local-player equivocation (`Locked | Claiming -> Claiming`),
/// setting an un-supersedable forfeiture verdict (`best_step_count = u8::MAX`) that
/// enables immediate settlement via `plan_settle_xclaim` when `!counter_equivocated`.
/// Rejects out-of-range steps (`> TERMINAL_STEP_COUNT`).
pub fn plan_local_equivocation(
    m: CoreXMatch,
    step_a: u8,
    step_b: u8,
    digests_distinct: bool,
) -> Result<CoreXMatch, XChainCoreError> {
    if !can_prove_local_equivocation(m) {
        return Err(XChainCoreError::InvalidStatus);
    }
    if step_a > TERMINAL_STEP_COUNT || step_a != step_b || !digests_distinct {
        return Err(XChainCoreError::BadOutcome);
    }
    let mut next = m;
    next.local_equivocated = true;
    next.status = XMatchStatusCore::Claiming;
    let verdict = equivocation_outcome(flag_is_p1(next.flags), true, next.counter_equivocated);
    next.best_outcome_kind = outcome_to_u8(verdict);
    next.best_step_count = EQUIVOCATION_FINAL_STEP;
    Ok(next)
}

#[allow(clippy::too_many_arguments)]
fn plan_execute_settlement(
    next_match: CoreXMatch,
    pool: CoreXPool,
    outcome: XOutcomeCore,
    treasury_split_bps: u16,
    tournament_finalized: bool,
    pool_lamports: u64,
    pool_rent_floor: u64,
    xmatch_lamports: u64,
    xmatch_rent_floor: u64,
) -> Result<SettleXMatchPlan, XChainCoreError> {
    let stake = next_match.stake_lamports;
    let tranche = next_match.tranche_lamports;
    let local_is_p1 = flag_is_p1(next_match.flags);

    let split = compute_xleg_payoff(outcome, local_is_p1, stake, tranche, treasury_split_bps)?;

    let next_locked = pool
        .locked_lamports
        .checked_sub(tranche)
        .ok_or(XChainCoreError::ArithmeticOverflow)?;
    let back_to_free = split
        .tranche_released
        .checked_add(split.to_pool_reimburse)
        .ok_or(XChainCoreError::ArithmeticOverflow)?;
    let next_free = pool
        .free_lamports
        .checked_add(back_to_free)
        .ok_or(XChainCoreError::ArithmeticOverflow)?;

    let (effective_to_treasury, effective_to_prize) =
        route_xleg_prize_for_tournament(split.to_treasury, split.to_prize, tournament_finalized)?;

    let tranche_consumed = tranche
        .checked_sub(split.tranche_released)
        .ok_or(XChainCoreError::ArithmeticOverflow)?;
    let from_match_to_player = split
        .to_player
        .checked_sub(tranche_consumed)
        .ok_or(XChainCoreError::ArithmeticOverflow)?;
    let fm1 = effective_to_treasury
        .checked_add(split.to_pool_reimburse)
        .ok_or(XChainCoreError::ArithmeticOverflow)?;
    let fm2 = fm1
        .checked_add(effective_to_prize)
        .ok_or(XChainCoreError::ArithmeticOverflow)?;
    let from_match_total = fm2
        .checked_add(from_match_to_player)
        .ok_or(XChainCoreError::ArithmeticOverflow)?;
    if from_match_total != stake {
        return Err(XChainCoreError::ArithmeticOverflow);
    }

    if pool_lamports.saturating_sub(tranche_consumed) < pool_rent_floor {
        return Err(XChainCoreError::PoolInsufficient);
    }
    if xmatch_lamports.saturating_sub(from_match_total) < xmatch_rent_floor {
        return Err(XChainCoreError::InsufficientLamports);
    }

    let next_pool = CoreXPool {
        free_lamports: next_free,
        locked_lamports: next_locked,
        max_tranche_lamports: pool.max_tranche_lamports,
        max_claim_window_secs: pool.max_claim_window_secs,
        skew_margin_secs: pool.skew_margin_secs,
    };

    Ok(SettleXMatchPlan {
        xmatch: next_match,
        pool: next_pool,
        outcome,
        split,
        effective_to_treasury,
        effective_to_prize,
        tranche_consumed,
        from_match_to_player,
        from_match_total,
        local_player_won: outcome_local_won(outcome, local_is_p1),
    })
}

/// Non-terminal post-rebuttal downgrade of `Claiming(WinAll) -> Claiming(!WinAll)`
/// using a verified 3-of-3 non-`WinAll`, non-`LoseAll` `OutcomeCert` (Conjecture-1
/// Attack 1C' / F-1 closure).
///
/// Leaving the match in `Claiming` (instead of terminating early into `Settled`)
/// guarantees:
/// 1. Watchtowers can ALWAYS neutralize a post-`D+6W` `submit_equivocation_proof`
///    (`best_step_count == 255`) or un-superseded `Claiming(WinAll)` during
///    `[D + 7*W, D + 8*W]` before `settle_xclaim` opens.
/// 2. `prove_local_equivocation` stays open on the downgraded leg until
///    `settle_xclaim`, preventing any early-termination race on the opposite leg.
/// 3. `best_step_count` stays `255` when equivocated or bumps `< 4` to `4`
///    (`TERMINAL_STEP_COUNT`), blocking further checkpoint supersedes while
///    preserving `best_step_count == 255 <-> (local_equivocated || counter_equivocated)`.
pub fn plan_downgrade_xclaim_with_cert(
    m: CoreXMatch,
    outcome_kind: u8,
    step_count: u8,
) -> Result<CoreXMatch, XChainCoreError> {
    if !matches!(m.status, XMatchStatusCore::Claiming) || m.local_equivocated {
        return Err(XChainCoreError::DeadlinePassed);
    }
    let outcome = validate_terminal_outcome(outcome_kind, step_count)?;
    let local_is_p1 = flag_is_p1(m.flags);
    if is_xleg_lose_all(outcome, local_is_p1) || is_xleg_win_all(outcome, local_is_p1) {
        return Err(XChainCoreError::DeadlinePassed);
    }
    let prev = outcome_from_u8(m.best_outcome_kind).ok_or(XChainCoreError::InvalidGameState)?;
    if !is_xleg_win_all(prev, local_is_p1) {
        return Err(XChainCoreError::DeadlinePassed);
    }
    let mut next = m;
    next.best_outcome_kind = outcome_to_u8(outcome);
    if next.best_step_count < TERMINAL_STEP_COUNT {
        next.best_step_count = TERMINAL_STEP_COUNT;
    }
    Ok(next)
}

/// Plans terminal-certificate settlement (`Locked | Claiming -> Settled`),
/// computing exact pool `locked`/`free` deltas, transfer legs, rent-floor guards,
/// tournament finalization routing, and lamport conservation.
///
/// CRIT-1 / CHAIN-1 invariants:
/// - `counter_equivocated` never blocks 3-of-3 `OutcomeCert` settlement.
/// - Even when `local_equivocated`, a 3-of-3 `LoseAll` `OutcomeCert` is still accepted
///   so the operator float pool is guaranteed 100% stake reimbursement.
/// - ALL non-`LoseAll` terminal certs (`WinAll`, `KeepStake`, `HalfBack`,
///   `ForfeitToTreasury`) are gated to `now <= effective_rebuttal_close_deadline(m)`
///   (`min(effective_dispute_close_deadline(m) - W, D + 6*W)` = `D + 6*W` on fresh
///   8-window matches), guaranteeing a full `W` gap `[D + 6*W, D + 7*W]` before
///   dispute close so colluding non-`LoseAll` settlements can never race with
///   `counter_equivocation` or `Claiming(WinAll)` on the opposite leg, while
///   keeping `LoseAll` reimbursement open past `D + 6*W`.
#[allow(clippy::too_many_arguments)]
pub fn plan_settle_xmatch(
    m: CoreXMatch,
    pool: CoreXPool,
    outcome_kind: u8,
    step_count: u8,
    now: i64,
    treasury_split_bps: u16,
    tournament_finalized: bool,
    pool_lamports: u64,
    pool_rent_floor: u64,
    xmatch_lamports: u64,
    xmatch_rent_floor: u64,
) -> Result<SettleXMatchPlan, XChainCoreError> {
    let status_eligible = matches!(
        m.status,
        XMatchStatusCore::Locked | XMatchStatusCore::Claiming
    );
    if !status_eligible {
        return Err(XChainCoreError::InvalidStatus);
    }
    let outcome = validate_terminal_outcome(outcome_kind, step_count)?;
    let local_is_p1 = flag_is_p1(m.flags);
    if !can_settle_xmatch(m) && !is_xleg_lose_all(outcome, local_is_p1) {
        return Err(XChainCoreError::InvalidStatus);
    }
    if !is_xleg_lose_all(outcome, local_is_p1) {
        let settle_end = effective_rebuttal_close_deadline(m)?;
        if now > settle_end {
            return Err(XChainCoreError::DeadlinePassed);
        }
    }
    let mut next_match = m;
    next_match.status = XMatchStatusCore::Settled;
    plan_execute_settlement(
        next_match,
        pool,
        outcome,
        treasury_split_bps,
        tournament_finalized,
        pool_lamports,
        pool_rent_floor,
        xmatch_lamports,
        xmatch_rent_floor,
    )
}

/// Plans optimistic-claim settlement (`Claiming -> ClaimSettled`) once `now > claim_window_end`
/// (or immediately when `local_equivocated && !counter_equivocated`, CRIT-1), using the exact
/// same pool accounting and conservation checks as `plan_settle_xmatch`.
#[allow(clippy::too_many_arguments)]
pub fn plan_settle_xclaim(
    m: CoreXMatch,
    pool: CoreXPool,
    now: i64,
    treasury_split_bps: u16,
    tournament_finalized: bool,
    pool_lamports: u64,
    pool_rent_floor: u64,
    xmatch_lamports: u64,
    xmatch_rent_floor: u64,
) -> Result<SettleXMatchPlan, XChainCoreError> {
    if !matches!(m.status, XMatchStatusCore::Claiming) {
        return Err(XChainCoreError::InvalidStatus);
    }
    let immediate_local_slash = m.local_equivocated && !m.counter_equivocated;
    if !immediate_local_slash && now <= m.claim_window_end {
        return Err(XChainCoreError::DeadlineNotReached);
    }
    let outcome = outcome_from_u8(m.best_outcome_kind).ok_or(XChainCoreError::InvalidGameState)?;
    let mut next_match = m;
    next_match.status = XMatchStatusCore::ClaimSettled;
    plan_execute_settlement(
        next_match,
        pool,
        outcome,
        treasury_split_bps,
        tournament_finalized,
        pool_lamports,
        pool_rent_floor,
        xmatch_lamports,
        xmatch_rent_floor,
    )
}

/// Plans a non-happy-path refund:
/// - `RefundKindCore::NoCert`: `Funded -> RefundedNoCert` strictly after
///   `fund_deadline + 2 * pool.skew_margin_secs` (100% parity with EVM
///   `CrossChainGame.refundNoCert`, W2-CRIT-1; stake returned, pool untouched).
/// - `RefundKindCore::Timeout`: `Locked -> RefundedTimeout` strictly after
///   `compute_refund_timeout_opens_at(...)` (stake returned, locked tranche unlocked back to
///   `pool.free_lamports`).
#[allow(clippy::too_many_arguments)]
pub fn plan_refund_xmatch(
    m: CoreXMatch,
    pool: CoreXPool,
    kind: RefundKindCore,
    now: i64,
    pool_lamports: u64,
    pool_rent_floor: u64,
    xmatch_lamports: u64,
    xmatch_rent_floor: u64,
) -> Result<RefundXMatchPlan, XChainCoreError> {
    match kind {
        RefundKindCore::NoCert => {
            if !matches!(m.status, XMatchStatusCore::Funded) {
                return Err(XChainCoreError::InvalidStatus);
            }
            let two_skew = 2i128
                .checked_mul(pool.skew_margin_secs as i128)
                .ok_or(XChainCoreError::ArithmeticOverflow)?;
            let opens_at = (m.fund_deadline as i128)
                .checked_add(two_skew)
                .ok_or(XChainCoreError::ArithmeticOverflow)?;
            if (now as i128) <= opens_at {
                return Err(XChainCoreError::DeadlineNotReached);
            }
            let amount = m.stake_lamports;
            if xmatch_lamports.saturating_sub(amount) < xmatch_rent_floor {
                return Err(XChainCoreError::InsufficientLamports);
            }
            let mut next_match = m;
            next_match.status = XMatchStatusCore::RefundedNoCert;
            Ok(RefundXMatchPlan {
                xmatch: next_match,
                pool,
                to_player: amount,
                tranche_released: 0,
            })
        }
        RefundKindCore::Timeout => {
            if !matches!(m.status, XMatchStatusCore::Locked) {
                return Err(XChainCoreError::InvalidStatus);
            }
            let opens_at = compute_refund_timeout_opens_at(
                m.match_deadline,
                pool.max_claim_window_secs,
                pool.skew_margin_secs,
                m.claim_window_end,
            )?;
            if (now as i128) <= opens_at {
                return Err(XChainCoreError::DeadlineNotReached);
            }
            let tranche = m.tranche_lamports;
            let amount = m.stake_lamports;
            if pool_lamports < pool_rent_floor {
                return Err(XChainCoreError::PoolInsufficient);
            }
            if xmatch_lamports.saturating_sub(amount) < xmatch_rent_floor {
                return Err(XChainCoreError::InsufficientLamports);
            }
            let next_locked = pool
                .locked_lamports
                .checked_sub(tranche)
                .ok_or(XChainCoreError::ArithmeticOverflow)?;
            let next_free = pool
                .free_lamports
                .checked_add(tranche)
                .ok_or(XChainCoreError::ArithmeticOverflow)?;
            let mut next_match = m;
            next_match.status = XMatchStatusCore::RefundedTimeout;
            let next_pool = CoreXPool {
                free_lamports: next_free,
                locked_lamports: next_locked,
                max_tranche_lamports: pool.max_tranche_lamports,
                max_claim_window_secs: pool.max_claim_window_secs,
                skew_margin_secs: pool.skew_margin_secs,
            };
            Ok(RefundXMatchPlan {
                xmatch: next_match,
                pool: next_pool,
                to_player: amount,
                tranche_released: tranche,
            })
        }
    }
}

#[cfg(test)]
#[allow(clippy::arithmetic_side_effects)]
mod tests {
    use super::*;

    const ALL_OUTCOMES: [XOutcomeCore; 9] = [
        XOutcomeCore::HomogBothCorrect,
        XOutcomeCore::HomogP1Correct,
        XOutcomeCore::HomogP2Correct,
        XOutcomeCore::BothWrong,
        XOutcomeCore::HeteroP1Wins,
        XOutcomeCore::HeteroP2Wins,
        XOutcomeCore::TimeoutP1Wins,
        XOutcomeCore::TimeoutP2Wins,
        XOutcomeCore::TimeoutBothForfeit,
    ];

    const RENT_FLOOR: u64 = 2_000_000;

    fn sample_pool() -> CoreXPool {
        let p = plan_initialize_xpool(100_000_000, 3_600, 900).unwrap();
        plan_pool_deposit(p, 500_000_000).unwrap()
    }

    fn funded_match(player_is_p1: bool) -> CoreXMatch {
        plan_create_xmatch(player_is_p1, 50_000_000, 3_700, 4_000, 50).unwrap()
    }

    fn locked_match_and_pool(player_is_p1: bool) -> (CoreXMatch, CoreXPool) {
        let m = funded_match(player_is_p1);
        let p = sample_pool();
        let plan = plan_lock_tranche(m, p, None, 40_000_000, 3_600, 100, 600, 100, false).unwrap();
        (plan.xmatch, plan.pool)
    }

    fn cp(step: u8, p1: u8, p2: u8, first: u8, matchup: u8) -> CoreCheckpoint {
        CoreCheckpoint {
            step_count: step,
            p1_guess: p1,
            p2_guess: p2,
            first_committer: first,
            matchup_type: matchup,
        }
    }

    fn assert_split_conserved(s: XLegSplitCore, stake: u64, tranche: u64) {
        let total_out = s
            .to_player
            .checked_add(s.to_treasury)
            .unwrap()
            .checked_add(s.to_prize)
            .unwrap()
            .checked_add(s.to_pool_reimburse)
            .unwrap()
            .checked_add(s.tranche_released)
            .unwrap();
        assert_eq!(total_out, stake.checked_add(tranche).unwrap());
    }

    #[test]
    fn bit_packed_flags_preserve_independent_bits() {
        for p1 in [false, true] {
            let f0 = pack_initial_flags(p1);
            assert_eq!(flag_is_p1(f0), p1);
            assert!(!flag_claim_extended(f0));
            assert!(!flag_is_late_mirror_claim(f0));

            let f1 = set_claim_extended_flag(f0);
            assert_eq!(flag_is_p1(f1), p1);
            assert!(flag_claim_extended(f1));
            assert!(!flag_is_late_mirror_claim(f1));

            let f2 = set_late_mirror_claim_flag(f1);
            assert_eq!(flag_is_p1(f2), p1);
            assert!(flag_claim_extended(f2));
            assert!(flag_is_late_mirror_claim(f2));

            // Idempotency
            assert_eq!(set_claim_extended_flag(f2), f2);
            assert_eq!(set_late_mirror_claim_flag(f2), f2);
        }
    }

    #[test]
    fn outcome_u8_roundtrip_and_bounds() {
        for (idx, outcome) in ALL_OUTCOMES.iter().enumerate() {
            let code = outcome_to_u8(*outcome);
            assert_eq!(code as usize, idx);
            assert_eq!(outcome_from_u8(code), Some(*outcome));
        }
        assert_eq!(outcome_from_u8(9), None);
        assert_eq!(outcome_from_u8(255), None);
    }

    #[test]
    fn all_nine_outcomes_conserve_lamports_and_have_zero_net_float_drift() {
        for stake in [1u64, 3, 999, 1_000_001, 50_000_000, 10_000_000_000] {
            for tranche in [0u64, 1, 40_000_000] {
                for bps in [MIN_TREASURY_SPLIT_BPS, 5_000, MAX_TREASURY_SPLIT_BPS] {
                    for local_is_p1 in [true, false] {
                        for outcome in ALL_OUTCOMES {
                            let s = compute_xleg_payoff(outcome, local_is_p1, stake, tranche, bps)
                                .unwrap();
                            assert_split_conserved(s, stake, tranche);
                        }
                    }
                }
            }
        }

        // WinAll + LoseAll across opposite legs yields 0-net float drift across all bps.
        let stake = 50_000_000u64;
        let tranche = stake;
        for outcome in [
            XOutcomeCore::HeteroP1Wins,
            XOutcomeCore::HeteroP2Wins,
            XOutcomeCore::TimeoutP1Wins,
            XOutcomeCore::TimeoutP2Wins,
        ] {
            for bps in [MIN_TREASURY_SPLIT_BPS, 5_000, MAX_TREASURY_SPLIT_BPS] {
                let p1 = compute_xleg_payoff(outcome, true, stake, tranche, bps).unwrap();
                let p2 = compute_xleg_payoff(outcome, false, stake, tranche, bps).unwrap();
                let consumed = (tranche - p1.tranche_released) + (tranche - p2.tranche_released);
                let reimbursed = p1.to_pool_reimburse + p2.to_pool_reimburse;
                assert_eq!(reimbursed, consumed);
                assert_eq!(p1.to_treasury, 0);
                assert_eq!(p2.to_treasury, 0);
            }
        }

        // Odd-stake HalfBack puts truncation dust into forfeit -> prize.
        let hb = compute_xleg_payoff(
            XOutcomeCore::HomogP1Correct,
            true,
            1_000_001,
            7_000_000,
            5_000,
        )
        .unwrap();
        assert_eq!(hb.to_player, 500_000);
        assert_eq!(hb.to_treasury, 250_000);
        assert_eq!(hb.to_prize, 250_001);
        assert_eq!(hb.to_pool_reimburse, 0);
        assert_eq!(hb.tranche_released, 7_000_000);

        // Invalid inputs fail closed with exact error codes.
        assert_eq!(
            compute_xleg_payoff(XOutcomeCore::HomogBothCorrect, true, 0, 1, 5_000),
            Err(XChainCoreError::ArithmeticOverflow)
        );
        assert_eq!(
            compute_xleg_payoff(XOutcomeCore::HomogBothCorrect, true, 1, 1, 1_999),
            Err(XChainCoreError::InvalidGameState)
        );
        assert_eq!(
            compute_xleg_payoff(XOutcomeCore::HomogBothCorrect, true, 1, 1, 8_001),
            Err(XChainCoreError::InvalidGameState)
        );
        assert_eq!(
            compute_xleg_payoff(XOutcomeCore::HeteroP1Wins, true, u64::MAX, 1, 5_000),
            Err(XChainCoreError::ArithmeticOverflow)
        );
    }

    #[test]
    fn pool_init_deposit_withdraw_and_solvency_guards() {
        assert_eq!(
            plan_initialize_xpool(100, 3_600, 0),
            Err(XChainCoreError::BadConfig)
        );
        // F3-5 parity: max_claim_window_secs <= 2 * skew_margin_secs rejected.
        assert_eq!(
            plan_initialize_xpool(100, 1_800, 900),
            Err(XChainCoreError::BadConfig)
        );
        assert_eq!(
            plan_initialize_xpool(100, 1_799, 900),
            Err(XChainCoreError::BadConfig)
        );
        let p0 = plan_initialize_xpool(100_000_000, 3_600, 900).unwrap();
        assert_eq!(p0.free_lamports, 0);
        assert_eq!(p0.locked_lamports, 0);

        assert_eq!(plan_pool_deposit(p0, 0), Err(XChainCoreError::BadConfig));
        let p1 = plan_pool_deposit(p0, 100_000_000).unwrap();
        assert_eq!(p1.free_lamports, 100_000_000);
        assert_eq!(
            plan_pool_deposit(p1, u64::MAX),
            Err(XChainCoreError::ArithmeticOverflow)
        );

        // Lock 40M -> free = 60M, locked = 40M.
        let m = funded_match(true);
        let lock = plan_lock_tranche(m, p1, None, 40_000_000, 3_600, 100, 600, 100, false).unwrap();
        assert_eq!(lock.pool.free_lamports, 60_000_000);
        assert_eq!(lock.pool.locked_lamports, 40_000_000);

        // Cannot withdraw more than free (locked collateral protected).
        assert_eq!(
            plan_pool_withdraw(lock.pool, 60_000_001, 100_000_000 + RENT_FLOOR, RENT_FLOOR),
            Err(XChainCoreError::PoolInsufficient)
        );
        // Rent floor respected.
        assert_eq!(
            plan_pool_withdraw(lock.pool, 60_000_000, 60_000_000, RENT_FLOOR),
            Err(XChainCoreError::PoolInsufficient)
        );
        // Valid withdrawal leaves locked untouched.
        let p_after =
            plan_pool_withdraw(lock.pool, 60_000_000, 100_000_000 + RENT_FLOOR, RENT_FLOOR)
                .unwrap();
        assert_eq!(p_after.free_lamports, 0);
        assert_eq!(p_after.locked_lamports, 40_000_000);
    }

    #[test]
    fn create_and_lock_tranche_with_daily_cap_and_window_rollover() {
        // Invalid create configs
        assert_eq!(
            plan_create_xmatch(true, 0, 1_000, 2_000, 500),
            Err(XChainCoreError::BadConfig)
        );
        assert_eq!(
            plan_create_xmatch(true, 100, 500, 2_000, 500),
            Err(XChainCoreError::DeadlinePassed)
        );
        assert_eq!(
            plan_create_xmatch(true, 100, 1_000, 1_000, 500),
            Err(XChainCoreError::DeadlinePassed)
        );

        // Quote freshness & tranche u128 bounds
        assert_eq!(check_quote_freshness(1_000, 300, 1_300), Ok(()));
        assert_eq!(
            check_quote_freshness(1_000, 300, 1_301),
            Err(XChainCoreError::StaleQuote)
        );
        assert_eq!(check_quote_freshness(0, 0, -5), Ok(()));
        assert_eq!(checked_tranche_u64(u64::MAX as u128), Ok(u64::MAX));
        assert_eq!(
            checked_tranche_u64((u64::MAX as u128) + 1),
            Err(XChainCoreError::TrancheTooLarge)
        );

        let pool = sample_pool(); // free = 500M, max_tranche = 100M
        let m1 = funded_match(true);

        // Reject > max_tranche_lamports and > free_lamports and > max_claim_window_secs
        assert_eq!(
            plan_lock_tranche(m1, pool, None, 100_000_001, 3_600, 100, 600, 100, false),
            Err(XChainCoreError::TrancheTooLarge)
        );
        let tiny_pool = CoreXPool {
            free_lamports: 10_000_000,
            ..pool
        };
        assert_eq!(
            plan_lock_tranche(m1, tiny_pool, None, 20_000_000, 3_600, 100, 600, 100, false),
            Err(XChainCoreError::PoolInsufficient)
        );
        assert_eq!(
            plan_lock_tranche(m1, pool, None, 40_000_000, 3_601, 100, 600, 100, false),
            Err(XChainCoreError::BadConfig)
        );

        // Matches with future deadlines covering the 24h rolling window timestamps
        let m_d1 = plan_create_xmatch(true, 50_000_000, 300_000, 400_000, 50).unwrap();
        let m_d2 = plan_create_xmatch(false, 50_000_000, 300_000, 400_000, 50).unwrap();
        let m_d3 = plan_create_xmatch(true, 50_000_000, 300_000, 400_000, 50).unwrap();

        // Rolling 24h daily cap = 100M
        let w0 = DailyTrancheWindow {
            daily_tranche_cap: 100_000_000,
            window_start: 100_000,
            locked_in_window: 0,
            window_secs: TRANCHE_WINDOW_SECS,
        };
        // Lock 1 (60M at t=100_500) -> window_locked = 60M
        let l1 = plan_lock_tranche(
            m_d1,
            pool,
            Some(w0),
            60_000_000,
            3_600,
            100_500,
            600,
            100_500,
            false,
        )
        .unwrap();
        let w1 = l1.daily_window.unwrap();
        assert_eq!(w1.window_start, 100_000);
        assert_eq!(w1.locked_in_window, 60_000_000);
        assert_eq!(l1.pool.locked_lamports, 60_000_000);
        assert_eq!(l1.pool.free_lamports, 440_000_000);

        // Lock 2 (50M at t=100_000 + 86_399) -> 60M + 50M > 100M -> rejected
        let t2 = 100_000 + TRANCHE_WINDOW_SECS - 1;
        assert_eq!(
            plan_lock_tranche(
                m_d2,
                l1.pool,
                Some(w1),
                50_000_000,
                3_600,
                t2 as u64,
                600,
                t2,
                false,
            ),
            Err(XChainCoreError::DailyTrancheCapExceeded)
        );

        // Lock 2 (40M in same window) -> fills daily cap exactly to 100M
        let l2 = plan_lock_tranche(
            m_d2,
            l1.pool,
            Some(w1),
            40_000_000,
            3_600,
            t2 as u64,
            600,
            t2,
            false,
        )
        .unwrap();
        let w2 = l2.daily_window.unwrap();
        assert_eq!(w2.locked_in_window, 100_000_000);
        assert_eq!(l2.pool.locked_lamports, 100_000_000);

        // Lock 3 at rollover boundary t = 100_000 + 86_400 -> resets window!
        let rollover_ts = 100_000 + TRANCHE_WINDOW_SECS;
        let l3 = plan_lock_tranche(
            m_d3,
            l2.pool,
            Some(w2),
            80_000_000,
            3_600,
            rollover_ts as u64,
            600,
            rollover_ts,
            false,
        )
        .unwrap();
        let w3 = l3.daily_window.unwrap();
        assert_eq!(w3.window_start, rollover_ts);
        assert_eq!(w3.locked_in_window, 80_000_000);
        assert_eq!(l3.pool.locked_lamports, 180_000_000);
        assert_eq!(l3.pool.free_lamports + l3.pool.locked_lamports, 500_000_000);

        // Double-locking an already-Locked match is rejected.
        assert_eq!(
            plan_lock_tranche(
                l1.xmatch,
                l3.pool,
                None,
                10_000_000,
                3_600,
                rollover_ts as u64,
                600,
                rollover_ts,
                false,
            ),
            Err(XChainCoreError::InvalidStatus)
        );

        // Zero or negative window_secs rejected.
        let bad_w = DailyTrancheWindow {
            window_secs: 0,
            ..w0
        };
        assert_eq!(
            plan_daily_tranche_rollover(bad_w, 1, 100_000),
            Err(XChainCoreError::BadConfig)
        );
    }

    #[test]
    fn settle_xmatch_all_outcomes_and_finalized_tournament_redirect() {
        for outcome in ALL_OUTCOMES {
            for local_is_p1 in [true, false] {
                for finalized in [false, true] {
                    let (m, p) = locked_match_and_pool(local_is_p1);
                    let step = if is_timeout_outcome(outcome) {
                        1
                    } else {
                        TERMINAL_STEP_COUNT
                    };
                    let pool_bal = p.free_lamports + p.locked_lamports + RENT_FLOOR;
                    let match_bal = m.stake_lamports + RENT_FLOOR;
                    let plan = plan_settle_xmatch(
                        m,
                        p,
                        outcome_to_u8(outcome),
                        step,
                        2_000,
                        5_000,
                        finalized,
                        pool_bal,
                        RENT_FLOOR,
                        match_bal,
                        RENT_FLOOR,
                    )
                    .unwrap();

                    assert_eq!(plan.xmatch.status, XMatchStatusCore::Settled);
                    assert!(can_close_xmatch(plan.xmatch.status));
                    // Locked tranche fully released from pool.locked_lamports.
                    assert_eq!(plan.pool.locked_lamports, 0);
                    assert_eq!(plan.from_match_total, m.stake_lamports);
                    if finalized {
                        assert_eq!(plan.effective_to_prize, 0);
                        assert_eq!(
                            plan.effective_to_treasury,
                            plan.split.to_treasury + plan.split.to_prize
                        );
                    } else {
                        assert_eq!(plan.effective_to_treasury, plan.split.to_treasury);
                        assert_eq!(plan.effective_to_prize, plan.split.to_prize);
                    }
                    // Exact pool balance delta matches transfers.
                    let expected_pool_free = p.free_lamports
                        + plan.split.tranche_released
                        + plan.split.to_pool_reimburse;
                    assert_eq!(plan.pool.free_lamports, expected_pool_free);
                    // Total player payout = from_match_to_player + tranche_consumed.
                    assert_eq!(
                        plan.from_match_to_player + plan.tranche_consumed,
                        plan.split.to_player
                    );
                }
            }
        }

        // Non-timeout outcome with step_count != 4 is rejected.
        let (m, p) = locked_match_and_pool(true);
        assert_eq!(
            plan_settle_xmatch(
                m,
                p,
                outcome_to_u8(XOutcomeCore::HeteroP1Wins),
                3,
                2_000,
                5_000,
                false,
                600_000_000,
                RENT_FLOOR,
                60_000_000,
                RENT_FLOOR
            ),
            Err(XChainCoreError::BadOutcome)
        );
    }

    #[test]
    fn open_supersede_equivocation_and_worst_case_no_race_with_refund_timeout() {
        let (leg_a, pool) = locked_match_and_pool(true);
        let d = leg_a.match_deadline;
        let w = leg_a.claim_window_secs as i64;
        // match_deadline = 4000, claim_window_secs = 3600 -> fixed global claim_window_end = d + 8*w = 32800.
        assert_eq!(leg_a.claim_window_end, d + 8 * w);
        assert_eq!(step_claim_deadline(d, 3_600, 0).unwrap(), d + w);
        assert_eq!(step_claim_deadline(d, 3_600, 4).unwrap(), d + 5 * w);
        assert_eq!(late_mirror_rebuttal_deadline(d, 3_600).unwrap(), d + 6 * w);
        assert_eq!(dispute_close_deadline(d, 3_600).unwrap(), d + 7 * w);

        // 1) open_xclaim(step 0) right at step-0 deadline t = d + w -> keeps fixed global claim_window_end.
        let mut cur = plan_open_xclaim(leg_a, pool, cp(0, 255, 255, 255, 255), d + w).unwrap();
        assert_eq!(cur.status, XMatchStatusCore::Claiming);
        assert_eq!(cur.claim_window_end, d + 8 * w);
        assert!(!flag_is_late_mirror_claim(cur.flags));
        assert_eq!(cur.best_step_count, 0);
        assert_eq!(
            cur.best_outcome_kind,
            outcome_to_u8(XOutcomeCore::TimeoutBothForfeit)
        );

        // Cannot settle_xclaim before fixed global claim_window_end closes.
        assert_eq!(
            plan_settle_xclaim(
                cur,
                pool,
                cur.claim_window_end,
                5_000,
                false,
                600_000_000,
                RENT_FLOOR,
                60_000_000,
                RENT_FLOOR
            ),
            Err(XChainCoreError::DeadlineNotReached)
        );

        // 2..5) supersede steps 1..=4 right at each fixed step deadline (9200, 12800, 16400, 20000).
        // Each step strictly guarantees a full W = 3600s response window after the previous step (P0-01).
        let steps = [
            cp(1, 255, 255, 1, 255),
            cp(2, 255, 255, 1, 255),
            cp(3, 1, 255, 1, 255),
            cp(4, 1, 0, 1, 1),
        ];
        for c in steps {
            let step_end =
                step_claim_deadline(cur.match_deadline, cur.claim_window_secs, c.step_count)
                    .unwrap();
            // Non-increasing step fails.
            assert_eq!(
                plan_supersede_xclaim(cur, cp(cur.best_step_count, 1, 0, 1, 1), step_end),
                Err(XChainCoreError::BadOutcome)
            );
            cur = plan_supersede_xclaim(cur, c, step_end).unwrap();
            assert_eq!(cur.claim_window_end, d + 8 * w);
        }
        assert_eq!(cur.best_step_count, 4);
        assert_eq!(
            cur.best_outcome_kind,
            outcome_to_u8(XOutcomeCore::HeteroP1Wins)
        );
        assert_eq!(cur.claim_window_end, d + 8 * w);

        // Un-equivocated Claiming can still settle via terminal cert.
        assert!(can_settle_xmatch(cur));

        // 6) Counterparty equivocation right at dispute_close = d + 7*w succeeds (full W = 3600s after
        // late_mirror_rebuttal_deadline = d + 6*w, and leaves a full W = 3600s > 2*skew before settle opens at d + 8*w).
        let dispute_end =
            dispute_close_deadline(cur.match_deadline, cur.claim_window_secs).unwrap();
        assert_eq!(
            plan_counter_equivocation(cur, 2, 2, true, dispute_end + 1),
            Err(XChainCoreError::DeadlinePassed)
        );
        let after_eq = plan_counter_equivocation(cur, 2, 2, true, dispute_end).unwrap();
        assert!(after_eq.counter_equivocated);
        assert_eq!(after_eq.best_step_count, EQUIVOCATION_FINAL_STEP);
        assert_eq!(
            after_eq.best_outcome_kind,
            outcome_to_u8(XOutcomeCore::TimeoutP1Wins)
        );
        assert_eq!(after_eq.claim_window_end, d + 8 * w);
        // CRIT-1: counter_equivocated no longer blocks 3-of-3 terminal OutcomeCert settlement.
        assert!(can_settle_xmatch(after_eq));
        // Repeated counter-equivocation or further supersede rejected.
        assert_eq!(
            plan_counter_equivocation(after_eq, 2, 2, true, dispute_end),
            Err(XChainCoreError::InvalidStatus)
        );
        assert_eq!(
            plan_supersede_xclaim(after_eq, cp(4, 1, 0, 1, 1), dispute_end),
            Err(XChainCoreError::BadOutcome)
        );

        // Untouched Locked Leg B's timeout refund opens strictly AFTER Leg A's settlement + 2*skew.
        let opens_at = compute_refund_timeout_opens_at(
            leg_a.match_deadline,
            pool.max_claim_window_secs,
            pool.skew_margin_secs,
            leg_a.claim_window_end,
        )
        .unwrap();
        assert_eq!(opens_at, (after_eq.claim_window_end as i128) + 2 * 900);

        // Settle claim succeeds strictly after fixed global claim_window_end = 30800.
        let settled = plan_settle_xclaim(
            after_eq,
            pool,
            after_eq.claim_window_end + 1,
            5_000,
            false,
            600_000_000,
            RENT_FLOOR,
            60_000_000,
            RENT_FLOOR,
        )
        .unwrap();
        assert_eq!(settled.xmatch.status, XMatchStatusCore::ClaimSettled);
        assert_eq!(settled.pool.locked_lamports, 0);
        assert_eq!(settled.split.to_player, 90_000_000);
        assert!(settled.local_player_won);
    }

    #[test]
    fn late_mirror_claim_restricts_open_to_lose_all_and_caps_supersede_and_equivocation() {
        let (m, pool) = locked_match_and_pool(true); // local is P1
        let d = m.match_deadline;
        let w = m.claim_window_secs as i64;
        let late_step1_ts = d + 2 * w + 1;

        // WinAll (step 1) or BothForfeit (step 0) cannot open past their fixed step deadline.
        assert_eq!(
            plan_open_xclaim(m, pool, cp(1, 255, 255, 1, 255), late_step1_ts),
            Err(XChainCoreError::DeadlinePassed)
        );
        assert_eq!(
            plan_open_xclaim(m, pool, cp(0, 255, 255, 255, 255), d + w + 1),
            Err(XChainCoreError::DeadlinePassed)
        );

        // LoseAll (TimeoutP2Wins when local is P1) opens a late-mirror claim past step-1 deadline.
        let opened = plan_open_xclaim(m, pool, cp(1, 255, 255, 2, 255), late_step1_ts).unwrap();
        assert!(flag_is_late_mirror_claim(opened.flags));
        assert_eq!(
            opened.best_outcome_kind,
            outcome_to_u8(XOutcomeCore::TimeoutP2Wins)
        );

        // ISA-CHAIN-1: Superseding with a terminal WinAll (HeteroP1Wins) WITHIN step 4's
        // normal window (`now <= step_claim_deadline(d, w, 4) = d + 5*w`) MUST NOT
        // be capped and MUST clear `LATE_MIRROR_CLAIM_FLAG`, so a lower-step late-mirror
        // claim cannot poison an honest in-window winner.
        let sup_in_window =
            plan_supersede_xclaim(opened, cp(4, 1, 0, 1, 1), late_step1_ts + 10).unwrap();
        assert_eq!(
            sup_in_window.best_outcome_kind,
            outcome_to_u8(XOutcomeCore::HeteroP1Wins)
        );
        assert!(!flag_is_late_mirror_claim(sup_in_window.flags));

        // Past step 4's normal window (`now > d + 5*w`), Branch C rebuttal on a late-mirror
        // claim STILL caps WinAll to HomogBothCorrect (0 float drawn), preserves
        // `LATE_MIRROR_CLAIM_FLAG`, is accepted up to `late_mirror_rebuttal_deadline`
        // (d + 6*w, F-03), and is rejected at d + 6*w + 1!
        let sup_rebuttal_start =
            plan_supersede_xclaim(opened, cp(4, 1, 0, 1, 1), d + 5 * w + 1).unwrap();
        assert_eq!(
            sup_rebuttal_start.best_outcome_kind,
            outcome_to_u8(XOutcomeCore::HomogBothCorrect)
        );
        assert!(flag_is_late_mirror_claim(sup_rebuttal_start.flags));
        let sup_rebuttal = plan_supersede_xclaim(opened, cp(4, 1, 0, 1, 1), d + 6 * w).unwrap();
        assert_eq!(
            sup_rebuttal.best_outcome_kind,
            outcome_to_u8(XOutcomeCore::HomogBothCorrect)
        );
        assert!(flag_is_late_mirror_claim(sup_rebuttal.flags));
        assert_eq!(
            plan_supersede_xclaim(opened, cp(4, 1, 0, 1, 1), d + 6 * w + 1),
            Err(XChainCoreError::DeadlinePassed)
        );

        // ISA-CHAIN-1: Counter-equivocation (bounded by effective_dispute_close_deadline = 27_200)
        // clears `LATE_MIRROR_CLAIM_FLAG` and preserves uncapped WinAll (`TimeoutP1Wins`).
        let eq = plan_counter_equivocation(opened, 1, 1, true, late_step1_ts + 10).unwrap();
        assert_eq!(
            eq.best_outcome_kind,
            outcome_to_u8(XOutcomeCore::TimeoutP1Wins)
        );
        assert!(!flag_is_late_mirror_claim(eq.flags));

        // Past refund timeout opens_at, even LoseAll cannot open a late-mirror claim.
        let opens_at = compute_refund_timeout_opens_at(
            m.match_deadline,
            pool.max_claim_window_secs,
            pool.skew_margin_secs,
            m.claim_window_end,
        )
        .unwrap();
        assert_eq!(
            plan_open_xclaim(m, pool, cp(1, 255, 255, 2, 255), (opens_at as i64) + 1),
            Err(XChainCoreError::DeadlinePassed)
        );
    }

    #[test]
    fn colluding_non_equivocating_step_escalation_cannot_desync_legs_or_drain_float() {
        // Reproduces private security report: colluding P1 (Leg 1) and P2 (Leg 2) hold
        // valid non-equivocating cp1 (step=1 -> TimeoutP1Wins) and cp3 (step=3 -> TimeoutP2Wins).
        // Under any cross-chain relay latency delta > 0, BOTH legs share the identical immutable
        // settlement boundary D + 8*W = 32800, dispute close D + 7*W = 29200, late-mirror rebuttal
        // close D + 6*W = 25600, and step-3 non-LoseAll close D + 4*W = 18400 (D = 4000, W = 3600).
        let (leg1, pool1) = locked_match_and_pool(true); // P1
        let (leg2, pool2) = locked_match_and_pool(false); // P2
        assert_eq!(leg1.claim_window_end, leg2.claim_window_end);
        assert_eq!(leg1.claim_window_end, 32_800);

        let cp1 = cp(1, 255, 255, 1, 255); // TimeoutP1Wins: WinAll on Leg 1, LoseAll on Leg 2
        let cp3 = cp(3, 255, 0, 1, 255); // TimeoutP2Wins: LoseAll on Leg 1, WinAll on Leg 2

        // Attack trace A (normal window + relay latency delta = 5s):
        // Leg 1 opens cp1 at t1 = 7600; watchtower mirrors cp1 to Leg 2 at t2 = 7605.
        let l1_open = plan_open_xclaim(leg1, pool1, cp1, 7_600).unwrap();
        let l2_open = plan_open_xclaim(leg2, pool2, cp1, 7_605).unwrap();
        assert_eq!(l1_open.claim_window_end, 32_800);
        assert_eq!(l2_open.claim_window_end, 32_800);

        // Even at t = 18401 (after step-3 window), Leg 1 STILL cannot settle before 32800,
        // and Leg 2 REJECTS withheld cp3 (WinAll) after step-3 deadline 18400.
        assert_eq!(
            plan_settle_xclaim(
                l1_open,
                pool1,
                18_401,
                5_000,
                false,
                600_000_000,
                RENT_FLOOR,
                60_000_000,
                RENT_FLOOR
            ),
            Err(XChainCoreError::DeadlineNotReached)
        );
        assert_eq!(
            plan_supersede_xclaim(l2_open, cp3, 18_401),
            Err(XChainCoreError::DeadlinePassed)
        );

        // If colluders instead file cp3 on Leg 2 at the very last second of step 3 (t = 18400),
        // watchtower has a full 3*W - S margin (until dispute_close = 29200) to mirror cp3 (LoseAll)
        // onto Leg 1 BEFORE Leg 1 can settle at 32800!
        let l2_sup = plan_supersede_xclaim(l2_open, cp3, 18_400).unwrap();
        assert_eq!(
            l2_sup.best_outcome_kind,
            outcome_to_u8(XOutcomeCore::TimeoutP2Wins)
        );
        let l1_mirrored = plan_supersede_xclaim(l1_open, cp3, 18_400 + 900 + 60).unwrap();
        assert_eq!(
            l1_mirrored.best_outcome_kind,
            outcome_to_u8(XOutcomeCore::TimeoutP2Wins) // LoseAll on Leg 1 -> pool reimbursed!
        );

        // Attack trace B (late_mirror on Leg 2 at t2 = 11205 > step-1 deadline 11200):
        // Withheld cp3 (capped WinAll -> KeepStake) is accepted up to late_mirror_rebuttal_deadline
        // 25600 (NEVER WinAll, zero float drawn), REJECTED at 25601 and 32801, AND whenever Leg 2
        // rebuts at <= 25600 watchtower mirrors cp3 onto Leg 1 via Branch A (`WinAll -> LoseAll`
        // downgrade) up to dispute_close 29200 — guaranteeing zero float drain!
        let l2_late = plan_open_xclaim(leg2, pool2, cp1, 11_205).unwrap();
        assert!(flag_is_late_mirror_claim(l2_late.flags));
        let l2_rebut = plan_supersede_xclaim(l2_late, cp3, 25_600).unwrap();
        assert_eq!(
            l2_rebut.best_outcome_kind,
            outcome_to_u8(XOutcomeCore::HomogBothCorrect)
        );
        let l1_downgraded = plan_supersede_xclaim(l1_open, cp3, 25_600 + 900).unwrap();
        assert_eq!(
            l1_downgraded.best_outcome_kind,
            outcome_to_u8(XOutcomeCore::TimeoutP2Wins)
        );
        assert_eq!(
            plan_supersede_xclaim(l2_late, cp3, 25_601),
            Err(XChainCoreError::DeadlinePassed)
        );
        assert_eq!(
            plan_supersede_xclaim(l2_late, cp3, 32_801),
            Err(XChainCoreError::DeadlinePassed)
        );

        // Also verify lock_tranche rejects claim_window_secs <= 2 * skew_margin_secs (W > 2*S invariant).
        let funded = funded_match(true);
        let pool_fresh = sample_pool(); // skew = 900 -> 2*skew = 1800
        assert_eq!(
            plan_lock_tranche(funded, pool_fresh, None, 40_000_000, 1_800, 100, 600, 100, false),
            Err(XChainCoreError::BadConfig)
        );
    }

    #[test]
    fn local_equivocation_slashes_immediately_and_combines_symmetrically_with_counter() {
        let (m, pool) = locked_match_and_pool(true);

        // Local equivocation only -> P2 wins (local forfeits), immediate settle_xclaim allowed.
        let leq = plan_local_equivocation(m, 2, 2, true).unwrap();
        assert!(leq.local_equivocated);
        assert_eq!(leq.status, XMatchStatusCore::Claiming);
        assert_eq!(leq.best_step_count, EQUIVOCATION_FINAL_STEP);
        assert_eq!(
            leq.best_outcome_kind,
            outcome_to_u8(XOutcomeCore::TimeoutP2Wins)
        );
        assert!(!can_settle_xmatch(leq));
        // F3-7 parity: duplicate local equivocation proof rejected.
        assert_eq!(
            plan_local_equivocation(leq, 2, 2, true),
            Err(XChainCoreError::InvalidStatus)
        );

        // Immediate settle_xclaim BEFORE claim_window_end succeeds when local_equivocated && !counter_equivocated!
        let settled = plan_settle_xclaim(
            leq,
            pool,
            m.locked_at + 1,
            5_000,
            false,
            600_000_000,
            RENT_FLOOR,
            60_000_000,
            RENT_FLOOR,
        )
        .unwrap();
        assert_eq!(settled.split.to_player, 0);
        assert_eq!(settled.split.to_pool_reimburse, m.stake_lamports);
        assert_eq!(settled.split.tranche_released, m.tranche_lamports);
        assert_eq!(settled.pool.locked_lamports, 0);
        assert!(!settled.local_player_won);

        // Order-independence: counter then local == local then counter == TimeoutBothForfeit.
        let ceq_first = plan_counter_equivocation(m, 2, 2, true, 3_000).unwrap();
        let both_1 = plan_local_equivocation(ceq_first, 2, 2, true).unwrap();
        let both_2 = plan_counter_equivocation(leq, 2, 2, true, 3_000).unwrap();
        assert_eq!(
            both_1.best_outcome_kind,
            outcome_to_u8(XOutcomeCore::TimeoutBothForfeit)
        );
        assert_eq!(
            both_2.best_outcome_kind,
            outcome_to_u8(XOutcomeCore::TimeoutBothForfeit)
        );
    }

    #[test]
    fn refund_nocert_and_refund_timeout_conserve_stake_and_unlock_pool() {
        let m_funded = funded_match(true);
        let pool = sample_pool();
        let nocert_opens_at = m_funded.fund_deadline + 2 * (pool.skew_margin_secs as i64);

        // W2-CRIT-1: No-cert refund rejected at fund_deadline and at fund_deadline + 2*skew.
        assert_eq!(
            plan_refund_xmatch(
                m_funded,
                pool,
                RefundKindCore::NoCert,
                m_funded.fund_deadline + 1,
                0,
                0,
                m_funded.stake_lamports + RENT_FLOOR,
                RENT_FLOOR
            ),
            Err(XChainCoreError::DeadlineNotReached)
        );
        assert_eq!(
            plan_refund_xmatch(
                m_funded,
                pool,
                RefundKindCore::NoCert,
                nocert_opens_at,
                0,
                0,
                m_funded.stake_lamports + RENT_FLOOR,
                RENT_FLOOR
            ),
            Err(XChainCoreError::DeadlineNotReached)
        );
        // No-cert refund succeeds strictly after fund_deadline + 2*skew, pool untouched.
        let r_nc = plan_refund_xmatch(
            m_funded,
            pool,
            RefundKindCore::NoCert,
            nocert_opens_at + 1,
            0,
            0,
            m_funded.stake_lamports + RENT_FLOOR,
            RENT_FLOOR,
        )
        .unwrap();
        assert_eq!(r_nc.xmatch.status, XMatchStatusCore::RefundedNoCert);
        assert_eq!(r_nc.to_player, m_funded.stake_lamports);
        assert_eq!(r_nc.tranche_released, 0);
        assert_eq!(r_nc.pool, pool);
        assert!(can_close_xmatch(r_nc.xmatch.status));

        // Timeout refund on Locked match
        let (m_locked, p_locked) = locked_match_and_pool(false);
        let opens_at = compute_refund_timeout_opens_at(
            m_locked.match_deadline,
            p_locked.max_claim_window_secs,
            p_locked.skew_margin_secs,
            m_locked.claim_window_end,
        )
        .unwrap() as i64;

        // Rejected at opens_at (strict > required).
        assert_eq!(
            plan_refund_xmatch(
                m_locked,
                p_locked,
                RefundKindCore::Timeout,
                opens_at,
                500_000_000 + RENT_FLOOR,
                RENT_FLOOR,
                m_locked.stake_lamports + RENT_FLOOR,
                RENT_FLOOR
            ),
            Err(XChainCoreError::DeadlineNotReached)
        );

        // Succeeds at opens_at + 1, unlocking full tranche back to free.
        let r_to = plan_refund_xmatch(
            m_locked,
            p_locked,
            RefundKindCore::Timeout,
            opens_at + 1,
            500_000_000 + RENT_FLOOR,
            RENT_FLOOR,
            m_locked.stake_lamports + RENT_FLOOR,
            RENT_FLOOR,
        )
        .unwrap();
        assert_eq!(r_to.xmatch.status, XMatchStatusCore::RefundedTimeout);
        assert_eq!(r_to.to_player, m_locked.stake_lamports);
        assert_eq!(r_to.tranche_released, m_locked.tranche_lamports);
        assert_eq!(r_to.pool.locked_lamports, 0);
        assert_eq!(r_to.pool.free_lamports, 500_000_000);
        assert!(can_close_xmatch(r_to.xmatch.status));

        // Claiming match cannot flat-refund via Timeout.
        let claiming =
            plan_open_xclaim(m_locked, p_locked, cp(0, 255, 255, 255, 255), 3_000).unwrap();
        assert_eq!(
            plan_refund_xmatch(
                claiming,
                p_locked,
                RefundKindCore::Timeout,
                opens_at + 10_000,
                500_000_000 + RENT_FLOOR,
                RENT_FLOOR,
                claiming.stake_lamports + RENT_FLOOR,
                RENT_FLOOR
            ),
            Err(XChainCoreError::InvalidStatus)
        );
    }

    #[test]
    fn derive_claim_outcome_covers_every_step_and_defensive_guard() {
        // step 0 and 2 -> both forfeit
        assert_eq!(
            derive_claim_outcome(0, 255, 255, 255, 255),
            XOutcomeCore::TimeoutBothForfeit
        );
        assert_eq!(
            derive_claim_outcome(2, 255, 255, 1, 255),
            XOutcomeCore::TimeoutBothForfeit
        );
        // step 1 -> committer wins; invalid committer -> both forfeit
        assert_eq!(
            derive_claim_outcome(1, 255, 255, 1, 255),
            XOutcomeCore::TimeoutP1Wins
        );
        assert_eq!(
            derive_claim_outcome(1, 255, 255, 2, 255),
            XOutcomeCore::TimeoutP2Wins
        );
        assert_eq!(
            derive_claim_outcome(1, 255, 255, 0, 255),
            XOutcomeCore::TimeoutBothForfeit
        );
        // step 3 -> sole revealer wins; both or neither revealed -> both forfeit
        assert_eq!(
            derive_claim_outcome(3, 0, 255, 1, 255),
            XOutcomeCore::TimeoutP1Wins
        );
        assert_eq!(
            derive_claim_outcome(3, 255, 1, 1, 255),
            XOutcomeCore::TimeoutP2Wins
        );
        assert_eq!(
            derive_claim_outcome(3, 0, 1, 1, 255),
            XOutcomeCore::TimeoutBothForfeit
        );
        assert_eq!(
            derive_claim_outcome(3, 255, 255, 1, 255),
            XOutcomeCore::TimeoutBothForfeit
        );
        // step 4 -> full terminal payoff matrix
        assert_eq!(
            derive_claim_outcome(4, 0, 0, 1, 0),
            XOutcomeCore::HomogBothCorrect
        );
        assert_eq!(
            derive_claim_outcome(4, 0, 1, 1, 0),
            XOutcomeCore::HomogP1Correct
        );
        assert_eq!(
            derive_claim_outcome(4, 1, 0, 1, 0),
            XOutcomeCore::HomogP2Correct
        );
        assert_eq!(derive_claim_outcome(4, 1, 1, 1, 0), XOutcomeCore::BothWrong);
        assert_eq!(
            derive_claim_outcome(4, 1, 1, 1, 1),
            XOutcomeCore::HeteroP1Wins
        );
        assert_eq!(
            derive_claim_outcome(4, 1, 1, 2, 1),
            XOutcomeCore::HeteroP2Wins
        );
        assert_eq!(
            derive_claim_outcome(4, 1, 0, 2, 1),
            XOutcomeCore::HeteroP1Wins
        );
        assert_eq!(
            derive_claim_outcome(4, 0, 1, 1, 1),
            XOutcomeCore::HeteroP2Wins
        );
        assert_eq!(derive_claim_outcome(4, 0, 0, 1, 1), XOutcomeCore::BothWrong);
    }

    #[test]
    fn multi_match_pool_solvency_invariant_holds_across_interleaved_lifecycle() {
        // Track active locked tranches across 4 interleaved matches (settle, claim settle,
        // timeout refund, no-cert refund) and assert pool.locked_lamports == sum(active_tranches).
        let mut pool = sample_pool(); // 500M free, 0 locked
        let m1 = funded_match(true);
        let m2 = funded_match(false);
        let m3 = funded_match(true);
        let m4 = funded_match(false);

        let l1 =
            plan_lock_tranche(m1, pool, None, 40_000_000, 3_600, 100, 600, 100, false).unwrap();
        pool = l1.pool;
        let l2 =
            plan_lock_tranche(m2, pool, None, 30_000_000, 3_600, 100, 600, 100, false).unwrap();
        pool = l2.pool;
        let l3 =
            plan_lock_tranche(m3, pool, None, 25_000_000, 3_600, 100, 600, 100, false).unwrap();
        pool = l3.pool;
        assert_eq!(pool.locked_lamports, 95_000_000);
        assert_eq!(pool.free_lamports, 405_000_000);

        // m4 refunds no-cert (was never locked) after fund_deadline + 2*skew -> locked stays 95M.
        let r4 = plan_refund_xmatch(
            m4,
            pool,
            RefundKindCore::NoCert,
            m4.fund_deadline + 2 * (pool.skew_margin_secs as i64) + 1,
            0,
            0,
            m4.stake_lamports + RENT_FLOOR,
            RENT_FLOOR,
        )
        .unwrap();
        pool = r4.pool;
        assert_eq!(pool.locked_lamports, 95_000_000);

        // m1 settles as local WinAll -> consumes 40M tranche; locked drops to 55M.
        let s1 = plan_settle_xmatch(
            l1.xmatch,
            pool,
            outcome_to_u8(XOutcomeCore::HeteroP1Wins),
            4,
            2_000,
            5_000,
            false,
            pool.free_lamports + pool.locked_lamports + RENT_FLOOR,
            RENT_FLOOR,
            l1.xmatch.stake_lamports + RENT_FLOOR,
            RENT_FLOOR,
        )
        .unwrap();
        pool = s1.pool;
        assert_eq!(pool.locked_lamports, 55_000_000);
        assert_eq!(pool.free_lamports, 405_000_000);

        // m2 settles via claim as local LoseAll -> releases 30M tranche + reimburses 50M stake; locked drops to 25M.
        let c2 = plan_open_xclaim(l2.xmatch, pool, cp(1, 255, 255, 1, 255), 3_000).unwrap();
        let s2 = plan_settle_xclaim(
            c2,
            pool,
            c2.claim_window_end + 1,
            5_000,
            false,
            pool.free_lamports + pool.locked_lamports + RENT_FLOOR,
            RENT_FLOOR,
            c2.stake_lamports + RENT_FLOOR,
            RENT_FLOOR,
        )
        .unwrap();
        pool = s2.pool;
        assert_eq!(pool.locked_lamports, 25_000_000);
        assert_eq!(pool.free_lamports, 405_000_000 + 30_000_000 + 50_000_000);

        // m3 timeout refunds -> releases 25M tranche; locked drops to 0.
        let opens_at = compute_refund_timeout_opens_at(
            l3.xmatch.match_deadline,
            pool.max_claim_window_secs,
            pool.skew_margin_secs,
            l3.xmatch.claim_window_end,
        )
        .unwrap() as i64;
        let r3 = plan_refund_xmatch(
            l3.xmatch,
            pool,
            RefundKindCore::Timeout,
            opens_at + 1,
            pool.free_lamports + pool.locked_lamports + RENT_FLOOR,
            RENT_FLOOR,
            l3.xmatch.stake_lamports + RENT_FLOOR,
            RENT_FLOOR,
        )
        .unwrap();
        pool = r3.pool;
        assert_eq!(pool.locked_lamports, 0);
        assert_eq!(pool.free_lamports, 510_000_000); // 500M - 40M (m1 win) + 50M (m2 lose reimburse)
    }

    #[test]
    fn mul_div_u64_and_refund_timeout_snapshotted_branch_edge_cases() {
        assert_eq!(mul_div_u64(1, 1, 0), None);
        assert_eq!(mul_div_u64(u64::MAX, 1, 1), Some(u64::MAX));
        assert_eq!(mul_div_u64(u64::MAX, 2, 2), Some(u64::MAX));
        assert_eq!(mul_div_u64(u64::MAX, 2, 1), None);
        assert_eq!(mul_div_u64(u64::MAX, u64::MAX, 1), None);

        // When snapshotted claim_window_end exceeds match_deadline + 7 * max_claim_window_secs,
        // compute_refund_timeout_opens_at returns claim_window_end + 2 * skew.
        let opens = compute_refund_timeout_opens_at(2_000, 100, 50, 50_000).unwrap();
        assert_eq!(opens, 50_100);
    }

    #[test]
    fn outcome_local_won_and_can_close_xmatch_exhaustive() {
        let expected_wins = [
            (XOutcomeCore::HomogBothCorrect, true, true),
            (XOutcomeCore::HomogP1Correct, true, false),
            (XOutcomeCore::HomogP2Correct, false, true),
            (XOutcomeCore::BothWrong, false, false),
            (XOutcomeCore::HeteroP1Wins, true, false),
            (XOutcomeCore::HeteroP2Wins, false, true),
            (XOutcomeCore::TimeoutP1Wins, true, false),
            (XOutcomeCore::TimeoutP2Wins, false, true),
            (XOutcomeCore::TimeoutBothForfeit, false, false),
        ];
        for (outcome, p1_won, p2_won) in expected_wins {
            assert_eq!(outcome_local_won(outcome, true), p1_won);
            assert_eq!(outcome_local_won(outcome, false), p2_won);
        }

        assert!(!can_close_xmatch(XMatchStatusCore::None));
        assert!(!can_close_xmatch(XMatchStatusCore::Funded));
        assert!(!can_close_xmatch(XMatchStatusCore::Locked));
        assert!(!can_close_xmatch(XMatchStatusCore::Claiming));
        assert!(can_close_xmatch(XMatchStatusCore::Settled));
        assert!(can_close_xmatch(XMatchStatusCore::ClaimSettled));
        assert!(can_close_xmatch(XMatchStatusCore::RefundedNoCert));
        assert!(can_close_xmatch(XMatchStatusCore::RefundedTimeout));
    }

    #[test]
    fn error_paths_across_settle_claim_equivocation_refund_and_rollover() {
        let (m_locked, pool) = locked_match_and_pool(true);
        let m_funded = funded_match(true);

        // Rent-floor guards on settle_xmatch (WinAll draws tranche from pool; stake from match).
        assert_eq!(
            plan_settle_xmatch(
                m_locked,
                pool,
                outcome_to_u8(XOutcomeCore::HeteroP1Wins),
                4,
                2_000,
                5_000,
                false,
                m_locked.tranche_lamports + RENT_FLOOR - 1,
                RENT_FLOOR,
                m_locked.stake_lamports + RENT_FLOOR,
                RENT_FLOOR
            ),
            Err(XChainCoreError::PoolInsufficient)
        );
        assert_eq!(
            plan_settle_xmatch(
                m_locked,
                pool,
                outcome_to_u8(XOutcomeCore::HeteroP1Wins),
                4,
                2_000,
                5_000,
                false,
                m_locked.tranche_lamports + RENT_FLOOR,
                RENT_FLOOR,
                m_locked.stake_lamports + RENT_FLOOR - 1,
                RENT_FLOOR
            ),
            Err(XChainCoreError::InsufficientLamports)
        );

        // Wrong statuses rejected by settle_xmatch, settle_xclaim, open_xclaim, supersede, equivocation, refund.
        assert_eq!(
            plan_settle_xmatch(
                m_funded,
                pool,
                0,
                4,
                2_000,
                5_000,
                false,
                600_000_000,
                RENT_FLOOR,
                60_000_000,
                RENT_FLOOR
            ),
            Err(XChainCoreError::InvalidStatus)
        );
        assert_eq!(
            plan_settle_xclaim(
                m_locked,
                pool,
                99_999,
                5_000,
                false,
                600_000_000,
                RENT_FLOOR,
                60_000_000,
                RENT_FLOOR
            ),
            Err(XChainCoreError::InvalidStatus)
        );
        assert_eq!(
            plan_open_xclaim(m_funded, pool, cp(0, 255, 255, 255, 255), 900),
            Err(XChainCoreError::InvalidStatus)
        );
        assert_eq!(
            plan_open_xclaim(m_locked, pool, cp(5, 255, 255, 255, 255), 3_000),
            Err(XChainCoreError::BadOutcome)
        );
        assert_eq!(
            plan_supersede_xclaim(m_locked, cp(1, 255, 255, 1, 255), 3_000),
            Err(XChainCoreError::InvalidStatus)
        );
        assert_eq!(
            plan_counter_equivocation(m_locked, 1, 2, true, 3_000),
            Err(XChainCoreError::BadOutcome)
        );
        assert_eq!(
            plan_counter_equivocation(m_locked, 1, 1, false, 3_000),
            Err(XChainCoreError::BadOutcome)
        );
        assert_eq!(
            plan_counter_equivocation(m_locked, 1, 1, true, m_locked.claim_window_end + 1),
            Err(XChainCoreError::DeadlinePassed)
        );
        assert_eq!(
            plan_local_equivocation(m_funded, 1, 1, true),
            Err(XChainCoreError::InvalidStatus)
        );
        assert_eq!(
            plan_local_equivocation(m_locked, 1, 2, true),
            Err(XChainCoreError::BadOutcome)
        );
        assert_eq!(
            plan_local_equivocation(m_locked, 1, 1, false),
            Err(XChainCoreError::BadOutcome)
        );

        // Refund rent-floor and status rejections.
        assert_eq!(
            plan_refund_xmatch(
                m_locked,
                pool,
                RefundKindCore::NoCert,
                99_999,
                0,
                0,
                60_000_000,
                RENT_FLOOR
            ),
            Err(XChainCoreError::InvalidStatus)
        );
        assert_eq!(
            plan_refund_xmatch(
                m_funded,
                pool,
                RefundKindCore::NoCert,
                m_funded.fund_deadline + 2 * (pool.skew_margin_secs as i64) + 1,
                0,
                0,
                m_funded.stake_lamports + RENT_FLOOR - 1,
                RENT_FLOOR
            ),
            Err(XChainCoreError::InsufficientLamports)
        );
        let opens_at = compute_refund_timeout_opens_at(
            m_locked.match_deadline,
            pool.max_claim_window_secs,
            pool.skew_margin_secs,
            m_locked.claim_window_end,
        )
        .unwrap() as i64;
        assert_eq!(
            plan_refund_xmatch(
                m_locked,
                pool,
                RefundKindCore::Timeout,
                opens_at + 1,
                RENT_FLOOR - 1,
                RENT_FLOOR,
                m_locked.stake_lamports + RENT_FLOOR,
                RENT_FLOOR
            ),
            Err(XChainCoreError::PoolInsufficient)
        );
        assert_eq!(
            plan_refund_xmatch(
                m_locked,
                pool,
                RefundKindCore::Timeout,
                opens_at + 1,
                500_000_000 + RENT_FLOOR,
                RENT_FLOOR,
                m_locked.stake_lamports + RENT_FLOOR - 1,
                RENT_FLOOR
            ),
            Err(XChainCoreError::InsufficientLamports)
        );

        // Daily tranche rollover overflow edge cases.
        let overflow_w = DailyTrancheWindow {
            daily_tranche_cap: u64::MAX,
            window_start: 100,
            locked_in_window: u64::MAX,
            window_secs: TRANCHE_WINDOW_SECS,
        };
        assert_eq!(
            plan_daily_tranche_rollover(overflow_w, 1, 200),
            Err(XChainCoreError::DailyTrancheCapExceeded)
        );
        let i64_ov_w = DailyTrancheWindow {
            daily_tranche_cap: 100,
            window_start: i64::MAX,
            locked_in_window: 0,
            window_secs: 1,
        };
        assert_eq!(
            plan_daily_tranche_rollover(i64_ov_w, 1, i64::MAX),
            Err(XChainCoreError::ArithmeticOverflow)
        );
    }

    #[test]
    fn crit1_equivocation_settle_override_win_deadline_dual_eq_and_step_bounds() {
        let (m, pool) = locked_match_and_pool(true); // P1 local, D = 2000, W = 3600, dispute_close = 27200
        let pool_bal = pool.free_lamports + pool.locked_lamports + RENT_FLOOR;
        let match_bal = m.stake_lamports + RENT_FLOOR;

        // 1) Out-of-range equivocation step counts (> 4) are rejected.
        assert_eq!(
            plan_counter_equivocation(
                m,
                TERMINAL_STEP_COUNT + 1,
                TERMINAL_STEP_COUNT + 1,
                true,
                3_000
            ),
            Err(XChainCoreError::BadOutcome)
        );
        assert_eq!(
            plan_local_equivocation(m, TERMINAL_STEP_COUNT + 1, TERMINAL_STEP_COUNT + 1, true),
            Err(XChainCoreError::BadOutcome)
        );

        // 2) Counter-equivocation does NOT block 3-of-3 terminal OutcomeCert settle.
        let ceq = plan_counter_equivocation(m, 2, 2, true, 3_000).unwrap();
        assert!(can_settle_xmatch(ceq));
        let settled_ceq = plan_settle_xmatch(
            ceq,
            pool,
            outcome_to_u8(XOutcomeCore::HeteroP2Wins),
            4,
            3_001,
            5_000,
            false,
            pool_bal,
            RENT_FLOOR,
            match_bal,
            RENT_FLOOR,
        )
        .unwrap();
        assert_eq!(settled_ceq.xmatch.status, XMatchStatusCore::Settled);
        assert_eq!(settled_ceq.split.to_pool_reimburse, m.stake_lamports);

        // 3) Dual equivocation blocks immediate pre-window settle_xclaim, blocks WinAll/KeepStake
        //    settle_xmatch, and STILL permits LoseAll 3-of-3 OutcomeCert settle_xmatch.
        let dual = plan_local_equivocation(ceq, 2, 2, true).unwrap();
        assert!(!can_settle_xmatch(dual));
        assert_eq!(
            plan_settle_xclaim(
                dual,
                pool,
                dual.claim_window_end,
                5_000,
                false,
                pool_bal,
                RENT_FLOOR,
                match_bal,
                RENT_FLOOR,
            ),
            Err(XChainCoreError::DeadlineNotReached)
        );
        assert_eq!(
            plan_settle_xmatch(
                dual,
                pool,
                outcome_to_u8(XOutcomeCore::HeteroP1Wins),
                4,
                3_001,
                5_000,
                false,
                pool_bal,
                RENT_FLOOR,
                match_bal,
                RENT_FLOOR,
            ),
            Err(XChainCoreError::InvalidStatus)
        );
        assert_eq!(
            plan_settle_xmatch(
                dual,
                pool,
                outcome_to_u8(XOutcomeCore::HomogBothCorrect),
                4,
                3_001,
                5_000,
                false,
                pool_bal,
                RENT_FLOOR,
                match_bal,
                RENT_FLOOR,
            ),
            Err(XChainCoreError::InvalidStatus)
        );
        let settled_dual_lose = plan_settle_xmatch(
            dual,
            pool,
            outcome_to_u8(XOutcomeCore::HeteroP2Wins),
            4,
            3_001,
            5_000,
            false,
            pool_bal,
            RENT_FLOOR,
            match_bal,
            RENT_FLOOR,
        )
        .unwrap();
        assert_eq!(settled_dual_lose.xmatch.status, XMatchStatusCore::Settled);
        assert_eq!(settled_dual_lose.split.to_pool_reimburse, m.stake_lamports);

        // 4) WinAll settle_xmatch gated to effective_rebuttal_close_deadline (D + 6*W, Bug #1 fix);
        //    LoseAll still allowed at D + 6*W + 1 and past D + 7*W.
        let settle_end = effective_rebuttal_close_deadline(m).unwrap();
        assert!(plan_settle_xmatch(
            m,
            pool,
            outcome_to_u8(XOutcomeCore::HeteroP1Wins),
            4,
            settle_end,
            5_000,
            false,
            pool_bal,
            RENT_FLOOR,
            match_bal,
            RENT_FLOOR,
        )
        .is_ok());
        assert_eq!(
            plan_settle_xmatch(
                m,
                pool,
                outcome_to_u8(XOutcomeCore::HeteroP1Wins),
                4,
                settle_end + 1,
                5_000,
                false,
                pool_bal,
                RENT_FLOOR,
                match_bal,
                RENT_FLOOR,
            ),
            Err(XChainCoreError::DeadlinePassed)
        );
        assert!(plan_settle_xmatch(
            m,
            pool,
            outcome_to_u8(XOutcomeCore::HeteroP2Wins),
            4,
            settle_end + 1,
            5_000,
            false,
            pool_bal,
            RENT_FLOOR,
            match_bal,
            RENT_FLOOR,
        )
        .is_ok());
    }

    #[test]
    fn crit2_lock_tranche_enforces_quote_and_two_skew_fund_deadline_separation() {
        let pool = sample_pool(); // skew = 900, max_claim_window = 3600 (W = 3600 > 2*skew = 1800)
        let m = plan_create_xmatch(true, 50_000_000, 10_000, 20_000, 1_000).unwrap();

        // Non-operator: stale quote rejected.
        assert_eq!(
            plan_lock_tranche(m, pool, None, 40_000_000, 3_600, 1_000, 500, 1_501, false),
            Err(XChainCoreError::StaleQuote)
        );
        // Non-operator: quote_timestamp + quote_max_age_secs > fund_deadline rejected.
        assert_eq!(
            plan_lock_tranche(m, pool, None, 40_000_000, 3_600, 5_000, 5_001, 5_000, false),
            Err(XChainCoreError::DeadlinePassed)
        );
        // Conjecture-1 Bug #2 fix: non-operator now + W > fund_deadline rejected
        // (6401 + 3600 = 10001 > 10000; old F - 2*S = 8200 is now inside exclusive operator window).
        assert_eq!(
            plan_lock_tranche(m, pool, None, 40_000_000, 3_600, 6_401, 60, 6_401, false),
            Err(XChainCoreError::DeadlinePassed)
        );
        assert_eq!(
            plan_lock_tranche(m, pool, None, 40_000_000, 3_600, 8_200, 60, 8_200, false),
            Err(XChainCoreError::DeadlinePassed)
        );
        // Non-operator: exact boundary now + W == fund_deadline (6400 + 3600 == 10000) succeeds.
        assert!(
            plan_lock_tranche(m, pool, None, 40_000_000, 3_600, 6_400, 60, 6_400, false).is_ok()
        );

        // W2-CRIT-1 / Bug #2: operator succeeds inside exclusive grace window (6400, 10000] EVEN AFTER
        // quote_valid_until (1_000 + 60 = 1_060 << 10_000).
        assert!(
            plan_lock_tranche(m, pool, None, 40_000_000, 3_600, 1_000, 60, 6_401, true).is_ok()
        );
        assert!(
            plan_lock_tranche(m, pool, None, 40_000_000, 3_600, 1_000, 60, 10_000, true).is_ok()
        );
        // W2-CRIT-1: operator rejected strictly after fund_deadline (10_001).
        assert_eq!(
            plan_lock_tranche(m, pool, None, 40_000_000, 3_600, 1_000, 60, 10_001, true),
            Err(XChainCoreError::DeadlinePassed)
        );
        // W2-CRIT-1: NoCert refund rejected up to fund_deadline + 2*skew (11_800), succeeds at 11_801.
        assert_eq!(
            plan_refund_xmatch(
                m,
                pool,
                RefundKindCore::NoCert,
                11_800,
                0,
                0,
                m.stake_lamports + RENT_FLOOR,
                RENT_FLOOR,
            ),
            Err(XChainCoreError::DeadlineNotReached)
        );
        assert!(plan_refund_xmatch(
            m,
            pool,
            RefundKindCore::NoCert,
            11_801,
            0,
            0,
            m.stake_lamports + RENT_FLOOR,
            RENT_FLOOR,
        )
        .is_ok());
    }

    #[test]
    fn high01_late_mirror_open_claim_capped_at_step_plus_two_and_dispute_close() {
        let (m, pool) = locked_match_and_pool(true); // P1 local, D = 4000, W = 3600
                                                     // Step 1: normal deadline = 11200, late-mirror deadline = 14800 (D + 3*W).
        assert_eq!(late_mirror_open_deadline(4_000, 3_600, 1).unwrap(), 14_800);
        let cp1_lose = cp(1, 255, 255, 2, 255); // TimeoutP2Wins = LoseAll for P1
        assert!(plan_open_xclaim(m, pool, cp1_lose, 14_800).is_ok());
        assert_eq!(
            plan_open_xclaim(m, pool, cp1_lose, 14_801),
            Err(XChainCoreError::DeadlinePassed)
        );

        // Step 3: normal deadline = 18400, late-mirror deadline = 22000 (D + 5*W), leaving full W for rebuttal.
        assert_eq!(late_mirror_open_deadline(4_000, 3_600, 3).unwrap(), 22_000);
        // Step 4: normal deadline = 22000, late-mirror deadline caps at late_mirror_rebuttal_deadline = 25600 (D + 6*W).
        assert_eq!(late_mirror_open_deadline(4_000, 3_600, 4).unwrap(), 25_600);
        let cp4_lose = cp(4, 0, 1, 1, 1); // HeteroP2Wins = LoseAll for P1
        assert!(plan_open_xclaim(m, pool, cp4_lose, 25_600).is_ok());
        assert_eq!(
            plan_open_xclaim(m, pool, cp4_lose, 25_601),
            Err(XChainCoreError::DeadlinePassed)
        );
    }

    #[test]
    fn f_p0_02_operator_mirror_lock_exempts_daily_cap_and_clamps_pool_free_with_solvency_conservation(
    ) {
        let mut pool = sample_pool();
        pool.free_lamports = 15_000_000; // strictly less than requested tranche 40_000_000
        pool.locked_lamports = 5_000_000;
        let total_pool_before = pool
            .free_lamports
            .checked_add(pool.locked_lamports)
            .unwrap();

        let m = plan_create_xmatch(true, 20_000_000, 10_000, 20_000, 5_000).unwrap();
        // Exhausted daily cap window (`locked_in_window == daily_tranche_cap`).
        let capped_window = DailyTrancheWindow {
            daily_tranche_cap: 40_000_000,
            window_start: 5_000,
            locked_in_window: 40_000_000,
            window_secs: 86_400,
        };

        // Non-operator reverts PoolInsufficient when free < tranche.
        assert_eq!(
            plan_lock_tranche(
                m,
                pool,
                Some(capped_window),
                40_000_000,
                3_600,
                5_000,
                60,
                5_000,
                false,
            ),
            Err(XChainCoreError::PoolInsufficient)
        );
        // Non-operator reverts DailyTrancheCapExceeded even when pool has ample free lamports.
        let mut ample_pool = pool;
        ample_pool.free_lamports = 100_000_000;
        assert_eq!(
            plan_lock_tranche(
                m,
                ample_pool,
                Some(capped_window),
                40_000_000,
                3_600,
                5_000,
                60,
                5_000,
                false,
            ),
            Err(XChainCoreError::DailyTrancheCapExceeded)
        );

        // Operator mirror-lock SUCCEEDS even with exhausted daily cap AND insufficient free pool:
        // clamps tranche to pool.free_lamports, sets MIRROR_LOCK_CLAMPED_FLAG, and preserves
        // pool.free + pool.locked exactly!
        let locked = plan_lock_tranche(
            m,
            pool,
            Some(capped_window),
            40_000_000,
            3_600,
            1_000,
            60,
            9_500,
            true,
        )
        .unwrap();
        assert_eq!(locked.xmatch.status, XMatchStatusCore::Locked);
        assert_eq!(locked.xmatch.tranche_lamports, 15_000_000);
        assert!(flag_is_mirror_lock_clamped(locked.xmatch.flags));
        assert_eq!(locked.pool.free_lamports, 0);
        assert_eq!(locked.pool.locked_lamports, 20_000_000);
        assert_eq!(
            locked
                .pool
                .free_lamports
                .checked_add(locked.pool.locked_lamports)
                .unwrap(),
            total_pool_before
        );
        assert_eq!(locked.daily_window.unwrap().locked_in_window, 55_000_000);

        // Settling LoseAll (P2 wins when local is P1) reimburses stake to pool AND releases
        // exact clamped tranche back to free_lamports -> zero insolvency!
        let settled = plan_settle_xmatch(
            locked.xmatch,
            locked.pool,
            outcome_to_u8(XOutcomeCore::HeteroP2Wins),
            TERMINAL_STEP_COUNT,
            10_000,
            5_000,
            false,
            20_000_000u64.checked_add(RENT_FLOOR).unwrap(),
            RENT_FLOOR,
            locked
                .xmatch
                .stake_lamports
                .checked_add(RENT_FLOOR)
                .unwrap(),
            RENT_FLOOR,
        )
        .unwrap();
        assert_eq!(settled.pool.locked_lamports, 5_000_000);
        assert_eq!(
            settled.pool.free_lamports,
            15_000_000u64
                .checked_add(locked.xmatch.stake_lamports)
                .unwrap()
        );
        assert_eq!(
            settled.split.to_pool_reimburse,
            locked.xmatch.stake_lamports
        );
        assert_eq!(settled.tranche_consumed, 0);

        // Edge case: pool.free_lamports == 0 -> operator still locks with 0 tranche (blocks refundNoCert!).
        let mut zero_pool = pool;
        zero_pool.free_lamports = 0;
        let locked_zero = plan_lock_tranche(
            m,
            zero_pool,
            Some(capped_window),
            40_000_000,
            3_600,
            1_000,
            60,
            9_500,
            true,
        )
        .unwrap();
        assert_eq!(locked_zero.xmatch.tranche_lamports, 0);
        assert!(flag_is_mirror_lock_clamped(locked_zero.xmatch.flags));
        assert_eq!(locked_zero.pool.free_lamports, 0);
        assert_eq!(locked_zero.pool.locked_lamports, 5_000_000);
    }

    #[test]
    fn s06_p1_01_derive_terminal_outcome_fails_closed_on_invalid_first_committer_and_sentinels() {
        // Hetero tie with invalid first_committer (0, 3, 255) MUST fail closed to TimeoutBothForfeit,
        // never silently awarding HeteroP2Wins.
        assert_eq!(
            derive_terminal_outcome(1, 1, 0, 1),
            XOutcomeCore::TimeoutBothForfeit
        );
        assert_eq!(
            derive_terminal_outcome(1, 1, 3, 1),
            XOutcomeCore::TimeoutBothForfeit
        );
        assert_eq!(
            derive_terminal_outcome(1, 1, 255, 1),
            XOutcomeCore::TimeoutBothForfeit
        );
        // Unrevealed sentinel (255) or out-of-range guesses/matchup MUST fail closed to TimeoutBothForfeit.
        assert_eq!(
            derive_terminal_outcome(255, 1, 1, 1),
            XOutcomeCore::TimeoutBothForfeit
        );
        assert_eq!(
            derive_terminal_outcome(1, 255, 1, 1),
            XOutcomeCore::TimeoutBothForfeit
        );
        assert_eq!(
            derive_terminal_outcome(0, 0, 1, 2),
            XOutcomeCore::TimeoutBothForfeit
        );
        assert_eq!(
            derive_terminal_outcome(255, 255, 1, 255),
            XOutcomeCore::TimeoutBothForfeit
        );
        // Valid hetero ties still route deterministically to first_committer.
        assert_eq!(
            derive_terminal_outcome(1, 1, 1, 1),
            XOutcomeCore::HeteroP1Wins
        );
        assert_eq!(
            derive_terminal_outcome(1, 1, 2, 1),
            XOutcomeCore::HeteroP2Wins
        );
    }

    #[test]
    fn p0_06_p2_06_mirror_lock_clamp_restricted_to_exclusive_window_and_fx_band_300() {
        assert_eq!(FX_BAND_BPS, 300);
        let mut pool = sample_pool();
        pool.free_lamports = 15_000_000;
        pool.skew_margin_secs = 900; // 2*skew = 1_800
        let m = plan_create_xmatch(true, 20_000_000, 10_000, 20_000, 5_000).unwrap();

        // At now = 6_400 (exact boundary fund_deadline - W = 10_000 - 3_600), NOT in exclusive mirror window:
        // even is_operator == true MUST revert PoolInsufficient instead of clamping.
        assert_eq!(
            plan_lock_tranche(m, pool, None, 40_000_000, 3_600, 5_000, 60, 6_400, true),
            Err(XChainCoreError::PoolInsufficient)
        );
        assert_eq!(
            plan_lock_tranche(m, pool, None, 40_000_000, 3_600, 5_000, 60, 5_000, true),
            Err(XChainCoreError::PoolInsufficient)
        );
        // Passing an invalid oversized claim_window_secs > max_claim_window_secs MUST revert
        // BadConfig BEFORE entering in_exclusive_mirror_window!
        assert_eq!(
            plan_lock_tranche(m, pool, None, 40_000_000, 9_000, 5_000, 60, 5_000, true),
            Err(XChainCoreError::BadConfig)
        );

        // At now = 6_401 (inside exclusive mirror window (6_400, 10_000]), operator may clamp.
        let clamped =
            plan_lock_tranche(m, pool, None, 40_000_000, 3_600, 5_000, 60, 6_401, true).unwrap();
        assert_eq!(clamped.xmatch.tranche_lamports, 15_000_000);
        assert!(flag_is_mirror_lock_clamped(clamped.xmatch.flags));
    }

    #[test]
    fn chain1_non_lose_all_settle_xmatch_reverts_past_dispute_close_while_lose_all_succeeds() {
        let (m, pool) = locked_match_and_pool(true); // local is P1
        let settle_end = effective_rebuttal_close_deadline(m).unwrap(); // D + 6*W (Conjecture-1 Bug #1 fix)
        let pool_bal = pool.free_lamports + pool.locked_lamports + RENT_FLOOR;
        let match_bal = m.stake_lamports + RENT_FLOOR;

        // Every non-LoseAll outcome for P1 (WinAll, KeepStake, HalfBack, ForfeitToTreasury)
        // MUST succeed at `settle_end` (D + 6*W) and FAIL with `DeadlinePassed` at `settle_end + 1`.
        let non_lose_outcomes = [
            XOutcomeCore::HeteroP1Wins,       // WinAll
            XOutcomeCore::TimeoutP1Wins,      // WinAll
            XOutcomeCore::HomogBothCorrect,   // KeepStake
            XOutcomeCore::HomogP1Correct,     // HalfBack
            XOutcomeCore::HomogP2Correct,     // ForfeitToTreasury
            XOutcomeCore::BothWrong,          // ForfeitToTreasury
            XOutcomeCore::TimeoutBothForfeit, // ForfeitToTreasury
        ];
        for outcome in non_lose_outcomes {
            let step = if is_timeout_outcome(outcome) { 1 } else { 4 };
            assert!(
                plan_settle_xmatch(
                    m,
                    pool,
                    outcome_to_u8(outcome),
                    step,
                    settle_end,
                    5_000,
                    false,
                    pool_bal,
                    RENT_FLOOR,
                    match_bal,
                    RENT_FLOOR,
                )
                .is_ok(),
                "outcome {outcome:?} should succeed at D + 6*W"
            );
            assert_eq!(
                plan_settle_xmatch(
                    m,
                    pool,
                    outcome_to_u8(outcome),
                    step,
                    settle_end + 1,
                    5_000,
                    false,
                    pool_bal,
                    RENT_FLOOR,
                    match_bal,
                    RENT_FLOOR,
                ),
                Err(XChainCoreError::DeadlinePassed),
                "CHAIN-1 / Bug #1: outcome {outcome:?} MUST revert DeadlinePassed past D + 6*W"
            );
        }

        // Strict LoseAll outcomes for P1 STILL succeed past D + 6*W and past D + 7*W!
        for lose_outcome in [XOutcomeCore::HeteroP2Wins, XOutcomeCore::TimeoutP2Wins] {
            let step = if is_timeout_outcome(lose_outcome) {
                1
            } else {
                4
            };
            let settled = plan_settle_xmatch(
                m,
                pool,
                outcome_to_u8(lose_outcome),
                step,
                settle_end + (m.claim_window_secs as i64) + 1,
                5_000,
                false,
                pool_bal,
                RENT_FLOOR,
                match_bal,
                RENT_FLOOR,
            )
            .unwrap();
            assert_eq!(settled.split.to_pool_reimburse, m.stake_lamports);
        }
    }

    #[test]
    fn chain2_shortfall_lifecycle_blocks_withdraw_enforces_seniority_and_supports_partial_claims() {
        let mut pool = sample_pool();
        pool.free_lamports = 15_000_000;
        let sf0 = CoreXPoolShortfall {
            total_shortfall_lamports: 0,
            total_pending_shortfall_lamports: 0,
        };
        assert!(check_pool_withdraw_shortfall_clear(sf0).is_ok());

        // Clamped mirror-lock: signed 40M, locked 15M -> pending shortfall = 25M.
        let (sf1, msf1, delta) =
            plan_accrue_pending_shortfall(sf0, 40_000_000, 15_000_000).unwrap();
        assert_eq!(delta, 25_000_000);
        assert_eq!(sf1.total_pending_shortfall_lamports, 25_000_000);
        assert_eq!(msf1.pending_shortfall_lamports, 25_000_000);
        assert_eq!(
            check_pool_withdraw_shortfall_clear(sf1),
            Err(XChainCoreError::ShortfallOutstanding)
        );

        // Non-WinAll settlement clears pending shortfall -> zero owed, withdraw unblocked.
        let (sf_clear, msf_clear, newly_owed) =
            plan_settle_shortfall(sf1, msf1, XOutcomeCore::HomogBothCorrect, true).unwrap();
        assert_eq!(newly_owed, 0);
        assert_eq!(sf_clear.total_pending_shortfall_lamports, 0);
        assert_eq!(sf_clear.total_shortfall_lamports, 0);
        assert_eq!(msf_clear.owed_shortfall_lamports, 0);
        assert!(check_pool_withdraw_shortfall_clear(sf_clear).is_ok());

        // Timeout refund also clears pending shortfall.
        let (sf_to, msf_to) = plan_clear_pending_shortfall(sf1, msf1);
        assert_eq!(sf_to.total_pending_shortfall_lamports, 0);
        assert_eq!(msf_to.pending_shortfall_lamports, 0);

        // WinAll settlement promotes 25M pending -> 25M owed; pool_withdraw remains blocked!
        let (sf2, msf2, newly_owed) =
            plan_settle_shortfall(sf1, msf1, XOutcomeCore::HeteroP1Wins, true).unwrap();
        assert_eq!(newly_owed, 25_000_000);
        assert_eq!(sf2.total_pending_shortfall_lamports, 0);
        assert_eq!(sf2.total_shortfall_lamports, 25_000_000);
        assert_eq!(msf2.owed_shortfall_lamports, 25_000_000);
        assert_eq!(
            check_pool_withdraw_shortfall_clear(sf2),
            Err(XChainCoreError::ShortfallOutstanding)
        );

        // Shortfall seniority: pool has 10M free (< 25M owed), so non-operator lock reverts
        // PoolInsufficient and operator avail_for_lock is 0.
        let mut refilled = pool;
        refilled.free_lamports = 10_000_000;
        assert_eq!(
            available_pool_free_for_lock(refilled, sf2, false),
            Err(XChainCoreError::PoolInsufficient)
        );
        assert_eq!(
            available_pool_free_for_lock(refilled, sf2, true).unwrap(),
            0
        );

        // Sub-rent partial claim (890_879 lamports into a 0-lamport EOA) MUST fail closed
        // with PoolInsufficient instead of allowing treasury diversion / senior debt erasure.
        let mut dust_pool = pool;
        dust_pool.free_lamports = 890_879;
        assert_eq!(
            plan_claim_xshortfall(
                dust_pool,
                sf2,
                msf2,
                890_879 + RENT_FLOOR,
                RENT_FLOOR,
                0,
                890_880,
            ),
            Err(XChainCoreError::PoolInsufficient)
        );
        // Same sub-rent payout into an already-rent-exempt EOA (or executable account with
        // min_player_post_balance == 0) succeeds cleanly.
        assert!(plan_claim_xshortfall(
            dust_pool,
            sf2,
            msf2,
            890_879 + RENT_FLOOR,
            RENT_FLOOR,
            890_880,
            890_880,
        )
        .is_ok());

        // Partial claim #1: pays 10M, leaves 15M owed.
        let c1 = plan_claim_xshortfall(
            refilled,
            sf2,
            msf2,
            10_000_000 + RENT_FLOOR,
            RENT_FLOOR,
            0,
            890_880,
        )
        .unwrap();
        assert_eq!(c1.paid_lamports, 10_000_000);
        assert_eq!(c1.pool.free_lamports, 0);
        assert_eq!(c1.pool_shortfall.total_shortfall_lamports, 15_000_000);
        assert_eq!(c1.match_shortfall.owed_shortfall_lamports, 15_000_000);
        assert_eq!(
            check_pool_withdraw_shortfall_clear(c1.pool_shortfall),
            Err(XChainCoreError::ShortfallOutstanding)
        );

        // Refill 20M and claim remaining 15M -> leaves 5M free, shortfall cleared, withdraw unblocked!
        let mut refilled2 = c1.pool;
        refilled2.free_lamports = 20_000_000;
        assert_eq!(
            available_pool_free_for_lock(refilled2, c1.pool_shortfall, false).unwrap(),
            5_000_000
        );
        let c2 = plan_claim_xshortfall(
            refilled2,
            c1.pool_shortfall,
            c1.match_shortfall,
            20_000_000 + RENT_FLOOR,
            RENT_FLOOR,
            10_000_000,
            890_880,
        )
        .unwrap();
        assert_eq!(c2.paid_lamports, 15_000_000);
        assert_eq!(c2.pool.free_lamports, 5_000_000);
        assert_eq!(c2.pool_shortfall.total_shortfall_lamports, 0);
        assert_eq!(c2.match_shortfall.owed_shortfall_lamports, 0);
        assert!(check_pool_withdraw_shortfall_clear(c2.pool_shortfall).is_ok());

        // Second claim when owed == 0 fails NothingToClaim.
        assert_eq!(
            plan_claim_xshortfall(
                c2.pool,
                c2.pool_shortfall,
                c2.match_shortfall,
                5_000_000 + RENT_FLOOR,
                RENT_FLOOR,
                25_000_000,
                890_880,
            ),
            Err(XChainCoreError::NothingToClaim)
        );
    }

    #[test]
    fn chain6_plan_update_xpool_config_enforces_timing_immutability_and_quiescence() {
        let mut pool = plan_initialize_xpool(100_000_000, 3_600, 900).unwrap();
        pool.free_lamports = 500_000_000;
        let sf_clear = CoreXPoolShortfall {
            total_shortfall_lamports: 0,
            total_pending_shortfall_lamports: 0,
        };
        let dw = DailyTrancheWindow {
            daily_tranche_cap: 250_000_000,
            window_start: 1_000,
            locked_in_window: 0,
            window_secs: TRANCHE_WINDOW_SECS,
        };

        // Mutating max_claim_window_secs or skew_margin_secs is ALWAYS rejected (even when quiet)
        // to preserve CRIT-2 / CHAIN-4 / SF1 invariants across live matches.
        assert_eq!(
            plan_update_xpool_config(pool, sf_clear, Some(dw), 0, false, 100_000_000, 3_500, 900),
            Err(XChainCoreError::BadConfig)
        );
        assert_eq!(
            plan_update_xpool_config(pool, sf_clear, Some(dw), 0, false, 100_000_000, 3_600, 800),
            Err(XChainCoreError::BadConfig)
        );
        assert_eq!(
            plan_update_xpool_config(pool, sf_clear, Some(dw), 0, false, 100_000_000, 7_200, 900),
            Err(XChainCoreError::BadConfig)
        );
        assert_eq!(
            plan_update_xpool_config(
                pool,
                sf_clear,
                Some(dw),
                0,
                false,
                100_000_000,
                3_600,
                1_200
            ),
            Err(XChainCoreError::BadConfig)
        );

        // With locked_lamports > 0: operator_signer rotation and lowering max_tranche_lamports
        // are rejected, while raising max_tranche_lamports (within daily_tranche_cap) succeeds.
        let mut busy = pool;
        busy.locked_lamports = 20_000_000;
        assert_eq!(
            plan_update_xpool_config(busy, sf_clear, Some(dw), 0, true, 100_000_000, 3_600, 900),
            Err(XChainCoreError::BadConfig)
        );
        assert_eq!(
            plan_update_xpool_config(busy, sf_clear, Some(dw), 0, false, 50_000_000, 3_600, 900),
            Err(XChainCoreError::BadConfig)
        );
        let raised =
            plan_update_xpool_config(busy, sf_clear, Some(dw), 0, false, 200_000_000, 3_600, 900)
                .expect("raising max_tranche within daily_tranche_cap while busy is monotone-safe");
        assert_eq!(raised.max_tranche_lamports, 200_000_000);
        assert_eq!(raised.locked_lamports, 20_000_000);

        // ISA-CHAIN-5: raising max_tranche_lamports above daily_tranche_cap is rejected.
        assert_eq!(
            plan_update_xpool_config(busy, sf_clear, Some(dw), 0, false, 250_000_001, 3_600, 900),
            Err(XChainCoreError::BadConfig)
        );

        // With pending clamped shortfall > 0 (even if locked_lamports == 0): quiescence still blocks.
        let sf_pending = CoreXPoolShortfall {
            total_shortfall_lamports: 0,
            total_pending_shortfall_lamports: 10_000_000,
        };
        assert_eq!(
            plan_update_xpool_config(pool, sf_pending, Some(dw), 0, true, 100_000_000, 3_600, 900),
            Err(XChainCoreError::BadConfig)
        );
        assert_eq!(
            plan_update_xpool_config(pool, sf_pending, Some(dw), 0, false, 50_000_000, 3_600, 900),
            Err(XChainCoreError::BadConfig)
        );

        // ISA-CHAIN-5: live Funded matches (`funded_match_count > 0`) block signer rotation
        // and max_tranche reduction even when locked_lamports == 0 and pending_shortfall == 0!
        assert_eq!(
            plan_update_xpool_config(pool, sf_clear, Some(dw), 1, true, 100_000_000, 3_600, 900),
            Err(XChainCoreError::BadConfig)
        );
        assert_eq!(
            plan_update_xpool_config(pool, sf_clear, Some(dw), 1, false, 50_000_000, 3_600, 900),
            Err(XChainCoreError::BadConfig)
        );
        // Raising max_tranche within daily cap remains monotone-safe even with Funded matches.
        assert!(plan_update_xpool_config(
            pool,
            sf_clear,
            Some(dw),
            1,
            false,
            200_000_000,
            3_600,
            900
        )
        .is_ok());

        // When fully quiet (`locked == 0 && pending_shortfall == 0 && funded_match_count == 0`):
        // both signer rotation and lowering max_tranche succeed while preserving free_lamports.
        let rotated =
            plan_update_xpool_config(pool, sf_clear, Some(dw), 0, true, 50_000_000, 3_600, 900)
                .expect("quiet rotation succeeds");
        assert_eq!(rotated.max_tranche_lamports, 50_000_000);
        assert_eq!(rotated.free_lamports, 500_000_000);
        assert_eq!(rotated.max_claim_window_secs, 3_600);
        assert_eq!(rotated.skew_margin_secs, 900);
    }

    #[test]
    fn f01_win_all_downgrade_supersede_blocks_cross_chain_float_drain_traces_a_and_b() {
        // D = 2000, W = 3600, S = 900:
        // step 1 end = 9200 (D+2W), step 2 end = 12800 (D+3W), step 3 end = 16400 (D+4W),
        // step 4 end = 20000 (D+5W), late_mirror_rebuttal = 23600 (D+6W),
        // dispute_close = 27200 (D+7W), settle_open = 30800 (D+8W).
        let (leg_a, pool_a) = locked_match_and_pool(true); // P1
        let (leg_b, pool_b) = locked_match_and_pool(false); // P2
        let d = leg_a.match_deadline;
        let w = leg_a.claim_window_secs as i64;
        let s = pool_a.skew_margin_secs as i64;

        let cp3_p1_wins = cp(3, 0, 255, 1, 0); // TimeoutP1Wins -> WinAll on Leg A, LoseAll on Leg B
        let cp4_keep_stake = cp(4, 0, 0, 1, 0); // HomogBothCorrect -> KeepStake on both legs

        // --- Trace A: Leg A opens cp3 (WinAll) at D+4W; Leg B opens cp3 (LoseAll) at D+4W+100
        // and submits cp4 (KeepStake) at the very last second D+5W = 20000.
        // Watchtower mirrors cp4 onto Leg A at D+5W+1 AND at D+6W+S AND up to D+7W! ---
        let a_open = plan_open_xclaim(leg_a, pool_a, cp3_p1_wins, d + 4 * w).unwrap();
        let b_open = plan_open_xclaim(leg_b, pool_b, cp3_p1_wins, d + 4 * w + 100).unwrap();
        assert!(flag_is_late_mirror_claim(b_open.flags));
        let b_keep = plan_supersede_xclaim(b_open, cp4_keep_stake, d + 5 * w).unwrap();
        assert_eq!(
            b_keep.best_outcome_kind,
            outcome_to_u8(XOutcomeCore::HomogBothCorrect)
        );

        // Leg A ACCEPTS cp4 downgrade (WinAll -> KeepStake) at D+5W+1, D+6W+S, and D+7W!
        let a_down_1 = plan_supersede_xclaim(a_open, cp4_keep_stake, d + 5 * w + 1).unwrap();
        assert_eq!(
            a_down_1.best_outcome_kind,
            outcome_to_u8(XOutcomeCore::HomogBothCorrect)
        );
        let a_down_2 = plan_supersede_xclaim(a_open, cp4_keep_stake, d + 6 * w + s).unwrap();
        assert_eq!(
            a_down_2.best_outcome_kind,
            outcome_to_u8(XOutcomeCore::HomogBothCorrect)
        );
        let a_down_3 = plan_supersede_xclaim(a_open, cp4_keep_stake, d + 7 * w).unwrap();
        assert_eq!(
            a_down_3.best_outcome_kind,
            outcome_to_u8(XOutcomeCore::HomogBothCorrect)
        );
        // Rejected past dispute_close (D + 7*W + 1).
        assert_eq!(
            plan_supersede_xclaim(a_open, cp4_keep_stake, d + 7 * w + 1),
            Err(XChainCoreError::DeadlinePassed)
        );

        // --- Trace B: Leg B late-mirror rebuts with cp4 at D+6W = 23600;
        // watchtower STILL has full [D+6W, D+7W] to downgrade Leg A (WinAll -> KeepStake) at D+6W+S! ---
        let b_late_rebut = plan_supersede_xclaim(b_open, cp4_keep_stake, d + 6 * w).unwrap();
        assert_eq!(
            b_late_rebut.best_outcome_kind,
            outcome_to_u8(XOutcomeCore::HomogBothCorrect)
        );
        let a_down_after_late_rebut =
            plan_supersede_xclaim(a_open, cp4_keep_stake, d + 6 * w + s).unwrap();
        assert_eq!(
            a_down_after_late_rebut.best_outcome_kind,
            outcome_to_u8(XOutcomeCore::HomogBothCorrect)
        );

        // --- Same F-01 downgrade check for cp1 (TimeoutP1Wins = WinAll) -> cp2 (TimeoutBothForfeit)! ---
        let cp1_p1_wins = cp(1, 255, 255, 1, 255); // TimeoutP1Wins (WinAll for P1)
        let cp2_forfeit = cp(2, 255, 255, 1, 255); // TimeoutBothForfeit (non-WinAll)
        let a_cp1 = plan_open_xclaim(leg_a, pool_a, cp1_p1_wins, d + 2 * w).unwrap();
        let a_cp2_late = plan_supersede_xclaim(a_cp1, cp2_forfeit, d + 3 * w + 1).unwrap();
        assert_eq!(
            a_cp2_late.best_outcome_kind,
            outcome_to_u8(XOutcomeCore::TimeoutBothForfeit)
        );
        let a_cp2_dispute_end = plan_supersede_xclaim(a_cp1, cp2_forfeit, d + 7 * w).unwrap();
        assert_eq!(
            a_cp2_dispute_end.best_outcome_kind,
            outcome_to_u8(XOutcomeCore::TimeoutBothForfeit)
        );
        assert_eq!(
            plan_supersede_xclaim(a_cp1, cp2_forfeit, d + 7 * w + 1),
            Err(XChainCoreError::DeadlinePassed)
        );
    }

    #[test]
    fn f03_late_mirror_step3_open_and_supersede_guarantee_full_rebuttal_window_and_no_late_win_all()
    {
        let (leg_b, pool_b) = locked_match_and_pool(false); // local is P2
        let d = leg_b.match_deadline;
        let w = leg_b.claim_window_secs as i64;

        let cp2_forfeit = cp(2, 255, 255, 1, 255); // TimeoutBothForfeit (non-WinAll, non-LoseAll)
        let cp3_lose_b = cp(3, 0, 255, 1, 0); // TimeoutP1Wins -> LoseAll for P2
        let cp4_keep = cp(4, 0, 0, 1, 0); // HomogBothCorrect -> KeepStake
        let cp4_win_b = cp(4, 0, 1, 2, 1); // HeteroP2Wins -> WinAll for P2 (capped on late_mirror!)

        // 1) Late-mirror open_xclaim(cp3, LoseAll) right at D + 5*W succeeds (and rejected at D + 5*W + 1).
        assert_eq!(
            plan_open_xclaim(leg_b, pool_b, cp3_lose_b, d + 5 * w + 1),
            Err(XChainCoreError::DeadlinePassed)
        );
        let b_late_open = plan_open_xclaim(leg_b, pool_b, cp3_lose_b, d + 5 * w).unwrap();
        assert!(flag_is_late_mirror_claim(b_late_open.flags));

        // Honest P2 gets a FULL W rebuttal window [D + 5*W, D + 6*W] via Branch C:
        // accepted at D + 5*W + 1 and D + 6*W, rejected at D + 6*W + 1.
        let b_rebut_start = plan_supersede_xclaim(b_late_open, cp4_keep, d + 5 * w + 1).unwrap();
        assert_eq!(
            b_rebut_start.best_outcome_kind,
            outcome_to_u8(XOutcomeCore::HomogBothCorrect)
        );
        let b_rebut_end = plan_supersede_xclaim(b_late_open, cp4_keep, d + 6 * w).unwrap();
        assert_eq!(
            b_rebut_end.best_outcome_kind,
            outcome_to_u8(XOutcomeCore::HomogBothCorrect)
        );
        // Even if cp4 would be WinAll (HeteroP2Wins), late_mirror_claim caps it to HomogBothCorrect!
        let b_rebut_capped = plan_supersede_xclaim(b_late_open, cp4_win_b, d + 6 * w).unwrap();
        assert_eq!(
            b_rebut_capped.best_outcome_kind,
            outcome_to_u8(XOutcomeCore::HomogBothCorrect)
        );
        assert_eq!(
            plan_supersede_xclaim(b_late_open, cp4_keep, d + 6 * w + 1),
            Err(XChainCoreError::DeadlinePassed)
        );

        // 2) Late-mirror supersede(cp2 -> cp3, LoseAll) via Branch B:
        // Rejected at D + 5*W + 1 (prevents 0-second defense griefing!).
        // Accepted at D + 5*W, sets late_mirror_claim = true, so cp4 rebuttal succeeds up to D + 6*W!
        let b_cp2 = plan_open_xclaim(leg_b, pool_b, cp2_forfeit, d + 3 * w).unwrap();
        assert!(!flag_is_late_mirror_claim(b_cp2.flags));
        assert_eq!(
            plan_supersede_xclaim(b_cp2, cp3_lose_b, d + 5 * w + 1),
            Err(XChainCoreError::DeadlinePassed)
        );
        let b_sup_cp3 = plan_supersede_xclaim(b_cp2, cp3_lose_b, d + 5 * w).unwrap();
        assert!(
            flag_is_late_mirror_claim(b_sup_cp3.flags),
            "Branch B late-mirror LoseAll supersede MUST set LATE_MIRROR_CLAIM_FLAG"
        );
        let b_sup_rebut = plan_supersede_xclaim(b_sup_cp3, cp4_keep, d + 6 * w).unwrap();
        assert_eq!(
            b_sup_rebut.best_outcome_kind,
            outcome_to_u8(XOutcomeCore::HomogBothCorrect)
        );
        let b_sup_rebut_capped = plan_supersede_xclaim(b_sup_cp3, cp4_win_b, d + 6 * w).unwrap();
        assert_eq!(
            b_sup_rebut_capped.best_outcome_kind,
            outcome_to_u8(XOutcomeCore::HomogBothCorrect)
        );
        assert_eq!(
            plan_supersede_xclaim(b_sup_cp3, cp4_keep, d + 6 * w + 1),
            Err(XChainCoreError::DeadlinePassed)
        );

        // 3) Exhaustive safety check: NO path can EVER open or supersede to WinAll past D + (k + 1) * W!
        let (leg_a, pool_a) = locked_match_and_pool(true); // P1
        let win_all_checkpoints = [
            cp(1, 255, 255, 1, 255), // step 1: TimeoutP1Wins
            cp(3, 0, 255, 1, 1),     // step 3: TimeoutP1Wins
            cp(4, 1, 0, 1, 1),       // step 4: HeteroP1Wins
        ];
        // Normal Claiming starting at step 0 (TimeoutBothForfeit), step 1 (WinAll), or step 1 (LoseAll).
        let a_step0 = plan_open_xclaim(leg_a, pool_a, cp(0, 255, 255, 255, 255), d + w).unwrap();
        let a_step1_win =
            plan_open_xclaim(leg_a, pool_a, cp(1, 255, 255, 1, 255), d + 2 * w).unwrap();
        let a_step1_lose =
            plan_open_xclaim(leg_a, pool_a, cp(1, 255, 255, 2, 255), d + 2 * w).unwrap();
        let a_step1_late =
            plan_open_xclaim(leg_a, pool_a, cp(1, 255, 255, 2, 255), d + 2 * w + 1).unwrap();

        for win_cp in win_all_checkpoints {
            let past_step =
                step_claim_deadline(d, leg_a.claim_window_secs, win_cp.step_count).unwrap() + 1;
            // open_xclaim past step_end MUST reject WinAll.
            assert_eq!(
                plan_open_xclaim(leg_a, pool_a, win_cp, past_step),
                Err(XChainCoreError::DeadlinePassed)
            );
            // supersede_xclaim past step_end on ANY active state can NEVER yield WinAll!
            for base in [a_step0, a_step1_win, a_step1_lose, a_step1_late] {
                if win_cp.step_count <= base.best_step_count {
                    continue;
                }
                if let Ok(next) = plan_supersede_xclaim(base, win_cp, past_step) {
                    let out = outcome_from_u8(next.best_outcome_kind).unwrap();
                    assert!(
                        !is_xleg_win_all(out, true),
                        "WinAll MUST NEVER be reachable past D + (k+1)*W (got {out:?} from step {} -> {})",
                        base.best_step_count,
                        win_cp.step_count
                    );
                }
            }
        }
    }

    #[test]
    fn l01_zero_tranche_rejected_on_pool_init_and_lock_while_clamped_zero_preserved() {
        // plan_initialize_xpool rejects max_tranche_lamports == 0.
        assert_eq!(
            plan_initialize_xpool(0, 3_600, 900),
            Err(XChainCoreError::BadConfig)
        );

        // plan_lock_tranche rejects signed tranche_lamports == 0 for both permissionless & operator.
        let pool = sample_pool();
        let m = plan_create_xmatch(true, 50_000_000, 10_000, 20_000, 5_000).unwrap();
        assert_eq!(
            plan_lock_tranche(m, pool, None, 0, 3_600, 5_000, 600, 5_000, false),
            Err(XChainCoreError::BadConfig)
        );
        assert_eq!(
            plan_lock_tranche(m, pool, None, 0, 3_600, 5_000, 600, 9_500, true),
            Err(XChainCoreError::BadConfig)
        );

        // Operator mirror-lock clamping a positive signed tranche (> 0) down to 0 when
        // pool.free_lamports == 0 STILL succeeds (preserves F-P0-02 shortfall accounting).
        let mut empty_pool = pool;
        empty_pool.free_lamports = 0;
        let clamped = plan_lock_tranche(
            m, empty_pool, None, 40_000_000, 3_600, 5_000, 600, 9_500, true,
        )
        .unwrap();
        assert_eq!(clamped.xmatch.tranche_lamports, 0);
        assert!(flag_is_mirror_lock_clamped(clamped.xmatch.flags));
    }

    #[test]
    fn n2_pre_upgrade_in_flight_match_preserves_dispute_to_settlement_gap() {
        let (fresh_m, pool) = locked_match_and_pool(true); // P1 local, D = 2000, W = 3600
        let d = fresh_m.match_deadline;
        let w = fresh_m.claim_window_secs as i64;
        assert_eq!(fresh_m.claim_window_end, d + 8 * w);

        // Pre-upgrade in-flight match snapshotted claim_window_end = D + 7 * W.
        let mut pre_m = fresh_m;
        pre_m.claim_window_end = d + 7 * w;

        // Effective deadlines preserve full W dispute-to-settlement gap on BOTH legs:
        // - Fresh (8*W): dispute_close = D+7*W, rebuttal = D+6*W, settle opens > D+8*W.
        // - Pre-upgrade (7*W): dispute_close = D+6*W, rebuttal = D+5*W, settle opens > D+7*W.
        assert_eq!(
            effective_dispute_close_deadline(fresh_m).unwrap(),
            d + 7 * w
        );
        assert_eq!(
            effective_rebuttal_close_deadline(fresh_m).unwrap(),
            d + 6 * w
        );
        assert_eq!(
            effective_late_mirror_open_deadline(fresh_m, 3).unwrap(),
            d + 5 * w
        );
        assert_eq!(
            effective_late_mirror_open_deadline(fresh_m, 4).unwrap(),
            d + 6 * w
        );

        assert_eq!(effective_dispute_close_deadline(pre_m).unwrap(), d + 6 * w);
        assert_eq!(effective_rebuttal_close_deadline(pre_m).unwrap(), d + 5 * w);
        assert_eq!(
            effective_late_mirror_open_deadline(pre_m, 3).unwrap(),
            d + 5 * w
        );
        assert_eq!(
            effective_late_mirror_open_deadline(pre_m, 4).unwrap(),
            d + 6 * w
        );
        // Even tighter hypothetical snapshotted window (6*W) still caps late_mirror_open at eff_dispute (5*W).
        let mut tight_m = fresh_m;
        tight_m.claim_window_end = d + 6 * w;
        assert_eq!(
            effective_dispute_close_deadline(tight_m).unwrap(),
            d + 5 * w
        );
        assert_eq!(
            effective_late_mirror_open_deadline(tight_m, 4).unwrap(),
            d + 5 * w
        );

        let pool_bal = pool.free_lamports + pool.locked_lamports + RENT_FLOOR;
        let match_bal = fresh_m.stake_lamports + RENT_FLOOR;
        let cp1_win = cp(1, 255, 255, 1, 255); // TimeoutP1Wins (WinAll for P1)
        let cp1_lose = cp(1, 255, 255, 2, 255); // TimeoutP2Wins (LoseAll for P1)
        let cp4_keep = cp(4, 0, 0, 1, 0); // HomogBothCorrect (KeepStake)
        let cp4_lose = cp(4, 0, 1, 1, 1); // HeteroP2Wins (LoseAll for P1)

        // --- Pre-upgrade match (claim_window_end = D + 7*W): ---
        // 1) plan_counter_equivocation allowed at D + 6*W, rejected at D + 6*W + 1 and D + 7*W.
        assert!(plan_counter_equivocation(pre_m, 1, 1, true, d + 6 * w).is_ok());
        assert_eq!(
            plan_counter_equivocation(pre_m, 1, 1, true, d + 6 * w + 1),
            Err(XChainCoreError::DeadlinePassed)
        );
        assert_eq!(
            plan_counter_equivocation(pre_m, 1, 1, true, d + 7 * w),
            Err(XChainCoreError::DeadlinePassed)
        );

        // 2) plan_supersede_xclaim Branch A (WinAll -> KeepStake) allowed at D + 6*W,
        //    rejected at D + 6*W + 1 and D + 7*W.
        let pre_win = plan_open_xclaim(pre_m, pool, cp1_win, d + 2 * w).unwrap();
        assert!(plan_supersede_xclaim(pre_win, cp4_keep, d + 6 * w).is_ok());
        assert_eq!(
            plan_supersede_xclaim(pre_win, cp4_keep, d + 6 * w + 1),
            Err(XChainCoreError::DeadlinePassed)
        );
        assert_eq!(
            plan_supersede_xclaim(pre_win, cp4_keep, d + 7 * w),
            Err(XChainCoreError::DeadlinePassed)
        );

        // 3) plan_supersede_xclaim Branch C (rebuttal on late_mirror_claim == true) allowed up to
        //    effective_rebuttal_close_deadline = D + 5*W, rejected at D + 5*W + 1 and D + 6*W.
        let pre_late = plan_open_xclaim(pre_m, pool, cp1_lose, d + 2 * w + 1).unwrap();
        assert!(flag_is_late_mirror_claim(pre_late.flags));
        assert!(plan_supersede_xclaim(pre_late, cp4_keep, d + 5 * w).is_ok());
        assert_eq!(
            plan_supersede_xclaim(pre_late, cp4_keep, d + 5 * w + 1),
            Err(XChainCoreError::DeadlinePassed)
        );
        assert_eq!(
            plan_supersede_xclaim(pre_late, cp4_keep, d + 6 * w),
            Err(XChainCoreError::DeadlinePassed)
        );

        // 4) plan_open_xclaim / Branch B late-mirror LoseAll at step 4 closes at D + 6*W,
        //    rejected at D + 6*W + 1 and D + 7*W.
        assert!(plan_open_xclaim(pre_m, pool, cp4_lose, d + 6 * w).is_ok());
        assert_eq!(
            plan_open_xclaim(pre_m, pool, cp4_lose, d + 6 * w + 1),
            Err(XChainCoreError::DeadlinePassed)
        );
        assert_eq!(
            plan_open_xclaim(pre_m, pool, cp4_lose, d + 7 * w),
            Err(XChainCoreError::DeadlinePassed)
        );

        // 5) Non-LoseAll plan_settle_xmatch allowed at D + 5*W (effective_rebuttal_close_deadline on 7W pre-upgrade),
        //    rejected at D + 5*W + 1, D + 6*W, and D + 7*W; LoseAll remains allowed past D + 6*W.
        for outcome in [XOutcomeCore::HeteroP1Wins, XOutcomeCore::HomogBothCorrect] {
            assert!(plan_settle_xmatch(
                pre_m,
                pool,
                outcome_to_u8(outcome),
                TERMINAL_STEP_COUNT,
                d + 5 * w,
                5_000,
                false,
                pool_bal,
                RENT_FLOOR,
                match_bal,
                RENT_FLOOR,
            )
            .is_ok());
            assert_eq!(
                plan_settle_xmatch(
                    pre_m,
                    pool,
                    outcome_to_u8(outcome),
                    TERMINAL_STEP_COUNT,
                    d + 5 * w + 1,
                    5_000,
                    false,
                    pool_bal,
                    RENT_FLOOR,
                    match_bal,
                    RENT_FLOOR,
                ),
                Err(XChainCoreError::DeadlinePassed)
            );
            assert_eq!(
                plan_settle_xmatch(
                    pre_m,
                    pool,
                    outcome_to_u8(outcome),
                    TERMINAL_STEP_COUNT,
                    d + 6 * w,
                    5_000,
                    false,
                    pool_bal,
                    RENT_FLOOR,
                    match_bal,
                    RENT_FLOOR,
                ),
                Err(XChainCoreError::DeadlinePassed)
            );
        }
        assert!(plan_settle_xmatch(
            pre_m,
            pool,
            outcome_to_u8(XOutcomeCore::HeteroP2Wins),
            TERMINAL_STEP_COUNT,
            d + 7 * w,
            5_000,
            false,
            pool_bal,
            RENT_FLOOR,
            match_bal,
            RENT_FLOOR,
        )
        .is_ok());

        // Pre-upgrade claim settlement still opens strictly after D + 7*W (preserving full W gap [D+6*W, D+7*W]).
        assert_eq!(
            plan_settle_xclaim(
                pre_win,
                pool,
                d + 7 * w,
                5_000,
                false,
                pool_bal,
                RENT_FLOOR,
                match_bal,
                RENT_FLOOR,
            ),
            Err(XChainCoreError::DeadlineNotReached)
        );
        assert!(plan_settle_xclaim(
            pre_win,
            pool,
            d + 7 * w + 1,
            5_000,
            false,
            pool_bal,
            RENT_FLOOR,
            match_bal,
            RENT_FLOOR,
        )
        .is_ok());

        // --- Post-upgrade match (claim_window_end = D + 8*W): ---
        // Allows counter-equivocation and supersede up to D + 7*W, caps non-LoseAll
        // settle_xmatch at effective_rebuttal_close_deadline (D + 6*W, Conjecture-1 Bug #1),
        // and opens settlement strictly after D + 8*W.
        let fresh_win = plan_open_xclaim(fresh_m, pool, cp1_win, d + 2 * w).unwrap();
        assert!(plan_counter_equivocation(fresh_m, 1, 1, true, d + 7 * w).is_ok());
        assert_eq!(
            plan_counter_equivocation(fresh_m, 1, 1, true, d + 7 * w + 1),
            Err(XChainCoreError::DeadlinePassed)
        );
        assert!(plan_supersede_xclaim(fresh_win, cp4_keep, d + 7 * w).is_ok());
        assert_eq!(
            plan_supersede_xclaim(fresh_win, cp4_keep, d + 7 * w + 1),
            Err(XChainCoreError::DeadlinePassed)
        );
        assert!(plan_settle_xmatch(
            fresh_m,
            pool,
            outcome_to_u8(XOutcomeCore::HeteroP1Wins),
            TERMINAL_STEP_COUNT,
            d + 6 * w,
            5_000,
            false,
            pool_bal,
            RENT_FLOOR,
            match_bal,
            RENT_FLOOR,
        )
        .is_ok());
        assert_eq!(
            plan_settle_xmatch(
                fresh_m,
                pool,
                outcome_to_u8(XOutcomeCore::HeteroP1Wins),
                TERMINAL_STEP_COUNT,
                d + 6 * w + 1,
                5_000,
                false,
                pool_bal,
                RENT_FLOOR,
                match_bal,
                RENT_FLOOR,
            ),
            Err(XChainCoreError::DeadlinePassed)
        );
        assert_eq!(
            plan_settle_xmatch(
                fresh_m,
                pool,
                outcome_to_u8(XOutcomeCore::HeteroP1Wins),
                TERMINAL_STEP_COUNT,
                d + 7 * w,
                5_000,
                false,
                pool_bal,
                RENT_FLOOR,
                match_bal,
                RENT_FLOOR,
            ),
            Err(XChainCoreError::DeadlinePassed)
        );
        assert!(plan_settle_xmatch(
            fresh_m,
            pool,
            outcome_to_u8(XOutcomeCore::HeteroP2Wins),
            TERMINAL_STEP_COUNT,
            d + 7 * w + 1,
            5_000,
            false,
            pool_bal,
            RENT_FLOOR,
            match_bal,
            RENT_FLOOR,
        )
        .is_ok());
        assert_eq!(
            plan_settle_xclaim(
                fresh_win,
                pool,
                d + 8 * w,
                5_000,
                false,
                pool_bal,
                RENT_FLOOR,
                match_bal,
                RENT_FLOOR,
            ),
            Err(XChainCoreError::DeadlineNotReached)
        );
        assert!(plan_settle_xclaim(
            fresh_win,
            pool,
            d + 8 * w + 1,
            5_000,
            false,
            pool_bal,
            RENT_FLOOR,
            match_bal,
            RENT_FLOOR,
        )
        .is_ok());
    }

    #[test]
    fn n1_plan_create_xmatch_enforces_fund_window_and_match_duration_upper_bounds() {
        assert_eq!(MAX_FUND_WINDOW_SECS, 604_800);
        assert_eq!(MAX_MATCH_DURATION_SECS, 1_209_600);

        let now = 1_700_000_000i64;
        let max_fund = now + MAX_FUND_WINDOW_SECS;
        let max_match = now + MAX_MATCH_DURATION_SECS;

        // Exact upper bounds succeed.
        let ok_match = plan_create_xmatch(true, 50_000_000, max_fund, max_match, now).unwrap();
        assert_eq!(ok_match.fund_deadline, max_fund);
        assert_eq!(ok_match.match_deadline, max_match);
        assert_eq!(ok_match.status, XMatchStatusCore::Funded);

        // Exceeding MAX_FUND_WINDOW_SECS by 1s is rejected even if match_deadline is within 14d.
        assert_eq!(
            plan_create_xmatch(true, 50_000_000, max_fund + 1, max_match, now),
            Err(XChainCoreError::BadConfig)
        );

        // Exceeding MAX_MATCH_DURATION_SECS by 1s is rejected even if fund_deadline is within 7d.
        assert_eq!(
            plan_create_xmatch(true, 50_000_000, max_fund, max_match + 1, now),
            Err(XChainCoreError::BadConfig)
        );

        // Century-scale and i64::MAX deadlines are rejected.
        let century = now + 100 * 365 * 86_400;
        assert_eq!(
            plan_create_xmatch(true, 50_000_000, century, century + 3_600, now),
            Err(XChainCoreError::BadConfig)
        );
        assert_eq!(
            plan_create_xmatch(true, 50_000_000, max_fund, century, now),
            Err(XChainCoreError::BadConfig)
        );
        assert_eq!(
            plan_create_xmatch(true, 50_000_000, i64::MAX - 1, i64::MAX, now),
            Err(XChainCoreError::BadConfig)
        );

        // Near-i64::MAX `now` fails cleanly with ArithmeticOverflow (zero wraparound).
        assert_eq!(
            plan_create_xmatch(true, 50_000_000, i64::MAX - 5, i64::MAX, i64::MAX - 10),
            Err(XChainCoreError::ArithmeticOverflow)
        );
    }

    #[test]
    fn isa_chain_1_late_mirror_poisoning_does_not_strip_in_window_win_all_or_equivocation() {
        // Reproduces ISA-CHAIN-1 attack trace:
        // D = 2000, W = 3600:
        // step 1 ends D+2W=9200, step 2 ends D+3W=12800, step 3 ends D+4W=16400,
        // step 4 ends D+5W=20000, rebuttal closes D+6W=23600, dispute closes D+7W=27200,
        // settle opens > D+8W=30800.
        let (leg_a, pool_a) = locked_match_and_pool(true); // local is P1
        let d = leg_a.match_deadline;
        let w = leg_a.claim_window_secs as i64;
        let pool_bal = pool_a.free_lamports + pool_a.locked_lamports + RENT_FLOOR;
        let match_bal = leg_a.stake_lamports + RENT_FLOOR;

        // 1) Poisoning via Branch B late-mirror supersede (`cp2 -> cp3` LoseAll at D+4W+1)
        //    OR direct late-mirror open (`cp1` LoseAll at D+2W+1):
        let cp1_lose_p1 = cp(1, 255, 255, 2, 255); // TimeoutP2Wins (LoseAll for P1)
        let cp2_forfeit = cp(2, 255, 255, 1, 255); // TimeoutBothForfeit
        let cp3_lose_p1 = cp(3, 255, 1, 1, 255); // TimeoutP2Wins (LoseAll for P1)
        let cp4_win_p1 = cp(4, 1, 0, 1, 1); // HeteroP1Wins (WinAll for P1)

        // Attack A: attacker opens late-mirror cp1 (LoseAll) at D+2W+1 -> sets LATE_MIRROR_CLAIM_FLAG.
        let poisoned_open = plan_open_xclaim(leg_a, pool_a, cp1_lose_p1, d + 2 * w + 1).unwrap();
        assert!(flag_is_late_mirror_claim(poisoned_open.flags));
        assert_eq!(
            poisoned_open.best_outcome_kind,
            outcome_to_u8(XOutcomeCore::TimeoutP2Wins)
        );

        // Honest P1 submits cp4 (WinAll) in-window at D+2W+2 AND at exact boundary D+5W:
        // MUST clear LATE_MIRROR_CLAIM_FLAG, keep HeteroP1Wins uncapped, and pay stake + tranche!
        for ts in [d + 2 * w + 2, d + 5 * w] {
            let rebut = plan_supersede_xclaim(poisoned_open, cp4_win_p1, ts).unwrap();
            assert!(!flag_is_late_mirror_claim(rebut.flags));
            assert_eq!(
                rebut.best_outcome_kind,
                outcome_to_u8(XOutcomeCore::HeteroP1Wins)
            );
            let settled = plan_settle_xclaim(
                rebut,
                pool_a,
                d + 8 * w + 1,
                5_000,
                false,
                pool_bal,
                RENT_FLOOR,
                match_bal,
                RENT_FLOOR,
            )
            .unwrap();
            assert_eq!(
                settled.split.to_player,
                leg_a.stake_lamports + leg_a.tranche_lamports
            );
            assert!(settled.local_player_won);
        }

        // Branch C past step-4 deadline (`D+5W+1` ..= `D+6W`): STILL caps WinAll -> HomogBothCorrect
        // and preserves LATE_MIRROR_CLAIM_FLAG!
        let late_rebut = plan_supersede_xclaim(poisoned_open, cp4_win_p1, d + 5 * w + 1).unwrap();
        assert!(flag_is_late_mirror_claim(late_rebut.flags));
        assert_eq!(
            late_rebut.best_outcome_kind,
            outcome_to_u8(XOutcomeCore::HomogBothCorrect)
        );

        // Attack B: attacker opens cp2 in-window (`D+3W`) then files Branch B late-mirror cp3 (LoseAll)
        // at `D+4W+1` (`<= D+5W`), setting `LATE_MIRROR_CLAIM_FLAG`. Honest P1 files cp4 at `D+4W+2`
        // (`<= D+5W`): MUST clear flag and preserve uncapped `HeteroP1Wins`!
        let open_cp2 = plan_open_xclaim(leg_a, pool_a, cp2_forfeit, d + 3 * w).unwrap();
        let poisoned_branch_b =
            plan_supersede_xclaim(open_cp2, cp3_lose_p1, d + 4 * w + 1).unwrap();
        assert!(flag_is_late_mirror_claim(poisoned_branch_b.flags));
        let rebut_b = plan_supersede_xclaim(poisoned_branch_b, cp4_win_p1, d + 4 * w + 2).unwrap();
        assert!(!flag_is_late_mirror_claim(rebut_b.flags));
        assert_eq!(
            rebut_b.best_outcome_kind,
            outcome_to_u8(XOutcomeCore::HeteroP1Wins)
        );

        // Attack C: attacker poisons via late-mirror cp1 or Branch B cp3, then honest P1 submits
        // counterparty equivocation proof at any `t <= D + 7*W`: MUST clear flag and award uncapped WinAll!
        for poisoned in [poisoned_open, poisoned_branch_b] {
            for eq_ts in [d + 4 * w + 2, d + 7 * w] {
                let eq = plan_counter_equivocation(poisoned, 2, 2, true, eq_ts).unwrap();
                assert!(!flag_is_late_mirror_claim(eq.flags));
                assert_eq!(
                    eq.best_outcome_kind,
                    outcome_to_u8(XOutcomeCore::TimeoutP1Wins)
                );
                let settled = plan_settle_xclaim(
                    eq,
                    pool_a,
                    d + 8 * w + 1,
                    5_000,
                    false,
                    pool_bal,
                    RENT_FLOOR,
                    match_bal,
                    RENT_FLOOR,
                )
                .unwrap();
                assert_eq!(
                    settled.split.to_player,
                    leg_a.stake_lamports + leg_a.tranche_lamports
                );
            }
        }

        // Verify `clear_late_mirror_claim_flag` preserves every other flag bit (p1, extended, clamped, tracked).
        let all_bits = PLAYER_IS_P1_MASK
            | CLAIM_EXTENDED_FLAG
            | LATE_MIRROR_CLAIM_FLAG
            | MIRROR_LOCK_CLAMPED_FLAG
            | FUNDED_COUNT_TRACKED_FLAG;
        let cleared = clear_late_mirror_claim_flag(all_bits);
        assert!(!flag_is_late_mirror_claim(cleared));
        assert!(flag_is_p1(cleared));
        assert!(flag_claim_extended(cleared));
        assert!(flag_is_mirror_lock_clamped(cleared));
        assert!(flag_is_funded_count_tracked(cleared));
    }

    #[test]
    fn isa_chain_2_operator_enforces_daily_tranche_cap_outside_exclusive_mirror_window() {
        let mut pool = sample_pool();
        pool.free_lamports = 500_000_000;
        pool.skew_margin_secs = 900; // 2*skew = 1_800
        let m = plan_create_xmatch(true, 20_000_000, 10_000, 20_000, 5_000).unwrap();

        let tight_window = DailyTrancheWindow {
            daily_tranche_cap: 50_000_000,
            window_start: 5_000,
            locked_in_window: 20_000_000, // 30M remaining headroom
            window_secs: TRANCHE_WINDOW_SECS,
        };

        // Outside exclusive mirror window (`now <= fund_deadline - W = 6_400`):
        // operator requesting 40M (> 30M headroom) MUST fail with DailyTrancheCapExceeded!
        assert_eq!(
            plan_lock_tranche(
                m,
                pool,
                Some(tight_window),
                40_000_000,
                3_600,
                5_000,
                60,
                5_000,
                true,
            ),
            Err(XChainCoreError::DailyTrancheCapExceeded)
        );
        assert_eq!(
            plan_lock_tranche(
                m,
                pool,
                Some(tight_window),
                40_000_000,
                3_600,
                6_400,
                60,
                6_400,
                true,
            ),
            Err(XChainCoreError::DailyTrancheCapExceeded)
        );

        // Within cap outside exclusive mirror window (30M <= 30M headroom): operator succeeds.
        let ok_within_cap = plan_lock_tranche(
            m,
            pool,
            Some(tight_window),
            30_000_000,
            3_600,
            6_400,
            60,
            6_400,
            true,
        )
        .unwrap();
        assert_eq!(
            ok_within_cap.daily_window.unwrap().locked_in_window,
            50_000_000
        );

        // Inside exclusive mirror window (`now = 6_401 > 6_400`): operator mirror-lock is exempt
        // from daily cap and saturating-adds into locked_in_window.
        let ok_mirror = plan_lock_tranche(
            m,
            pool,
            Some(tight_window),
            40_000_000,
            3_600,
            5_000,
            60,
            6_401,
            true,
        )
        .unwrap();
        assert_eq!(ok_mirror.daily_window.unwrap().locked_in_window, 60_000_000);
    }

    #[test]
    fn isa_chain_gap_1_stateful_two_leg_coupled_sequence_fuzzer() {
        // Deterministic SplitMix64 PRNG (zero extra crate deps, --locked safe).
        struct Rng(u64);
        impl Rng {
            fn next_u64(&mut self) -> u64 {
                self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
                let mut z = self.0;
                z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
                z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
                z ^ (z >> 31)
            }
            fn range_u64(&mut self, lo: u64, hi_excl: u64) -> u64 {
                lo + (self.next_u64() % (hi_excl - lo))
            }
            fn range_i64(&mut self, lo: i64, hi_incl: i64) -> i64 {
                let span = (hi_incl - lo + 1) as u64;
                lo + (self.next_u64() % span) as i64
            }
            fn coin(&mut self) -> bool {
                (self.next_u64() & 1) == 1
            }
        }

        let mut rng = Rng(0x15a_c4a1_0001_u64);

        // Part 1: Coupled 2-leg randomized dispute & settlement fuzzer under clock skew ±S.
        // Models honest watchtower mirroring of accepted checkpoints/equivocations within
        // total cross-chain arrival delta <= S < W/2 (on both 8W and 7W pre-upgrade matches).
        for _case in 0..300 {
            let skew = [300u32, 600, 900][rng.range_u64(0, 3) as usize];
            let w_secs = 2 * skew + [60u32, 600, 1_800, 3_600][rng.range_u64(0, 4) as usize];
            let max_w = w_secs + [0u32, 1_200][rng.range_u64(0, 2) as usize];
            let stake = rng.range_u64(10_000_000, 50_000_001);
            let tranche = rng.range_u64(5_000_000, 40_000_001);
            let max_tranche = tranche + rng.range_u64(0, 40_000_001);
            let daily_cap = max_tranche + rng.range_u64(0, 50_000_001);

            let mut pool_a = plan_initialize_xpool(max_tranche, max_w, skew).unwrap();
            pool_a = plan_pool_deposit(pool_a, 500_000_000).unwrap();
            let mut pool_b = plan_initialize_xpool(max_tranche, max_w, skew).unwrap();
            pool_b = plan_pool_deposit(pool_b, 500_000_000).unwrap();
            let sf_clear = CoreXPoolShortfall {
                total_shortfall_lamports: 0,
                total_pending_shortfall_lamports: 0,
            };

            let t0 = 10_000i64;
            let fund_deadline = t0 + (w_secs as i64) + 600;
            let match_deadline = fund_deadline + 600;
            let mut leg_a =
                plan_create_xmatch(true, stake, fund_deadline, match_deadline, t0).unwrap();
            let mut leg_b =
                plan_create_xmatch(false, stake, fund_deadline, match_deadline, t0).unwrap();
            let mut funded_count_a = 1u64;

            // ISA-CHAIN-5 check: while Funded match exists, rotating signer or lowering max_tranche MUST fail.
            let dw_a = DailyTrancheWindow {
                daily_tranche_cap: daily_cap,
                window_start: t0,
                locked_in_window: 0,
                window_secs: TRANCHE_WINDOW_SECS,
            };
            assert_eq!(
                plan_update_xpool_config(
                    pool_a,
                    sf_clear,
                    Some(dw_a),
                    funded_count_a,
                    true,
                    max_tranche,
                    max_w,
                    skew,
                ),
                Err(XChainCoreError::BadConfig)
            );
            if max_tranche > 1 {
                assert_eq!(
                    plan_update_xpool_config(
                        pool_a,
                        sf_clear,
                        Some(dw_a),
                        funded_count_a,
                        false,
                        max_tranche - 1,
                        max_w,
                        skew,
                    ),
                    Err(XChainCoreError::BadConfig)
                );
            }
            // Raising max_tranche above daily_cap MUST fail.
            assert_eq!(
                plan_update_xpool_config(
                    pool_a,
                    sf_clear,
                    Some(dw_a),
                    funded_count_a,
                    false,
                    daily_cap + 1,
                    max_w,
                    skew,
                ),
                Err(XChainCoreError::BadConfig)
            );

            // ISA-CHAIN-2 check: operator outside exclusive mirror window MUST enforce daily_tranche_cap.
            let exhausted_dw = DailyTrancheWindow {
                daily_tranche_cap: max_tranche,
                window_start: t0,
                locked_in_window: max_tranche.saturating_sub(tranche).saturating_add(1),
                window_secs: TRANCHE_WINDOW_SECS,
            };
            let outside_mirror_ts = fund_deadline - (w_secs as i64);
            assert_eq!(
                plan_lock_tranche(
                    leg_a,
                    pool_a,
                    Some(exhausted_dw),
                    tranche,
                    w_secs,
                    t0 as u64,
                    (fund_deadline - t0) as u32,
                    outside_mirror_ts,
                    true,
                ),
                Err(XChainCoreError::DailyTrancheCapExceeded)
            );

            // Lock both legs cleanly.
            let lock_a = plan_lock_tranche(
                leg_a,
                pool_a,
                Some(dw_a),
                tranche,
                w_secs,
                t0 as u64,
                (fund_deadline - t0) as u32,
                t0 + 10,
                rng.coin(),
            )
            .unwrap();
            leg_a = lock_a.xmatch;
            pool_a = lock_a.pool;
            funded_count_a -= 1;
            assert_eq!(funded_count_a, 0);

            let lock_b = plan_lock_tranche(
                leg_b,
                pool_b,
                Some(dw_a),
                tranche,
                w_secs,
                t0 as u64,
                (fund_deadline - t0) as u32,
                t0 + 10,
                rng.coin(),
            )
            .unwrap();
            leg_b = lock_b.xmatch;
            pool_b = lock_b.pool;

            // Exercise both 8W post-upgrade and 7W pre-upgrade matches.
            let legacy_7w = rng.coin();
            if legacy_7w {
                let cwe = match_deadline + 7 * (w_secs as i64);
                leg_a.claim_window_end = cwe;
                leg_b.claim_window_end = cwe;
            }

            // Build a single consistent game transcript (steps 0..=4).
            let first = if rng.coin() { 1u8 } else { 2u8 };
            let p1_g = rng.range_u64(0, 2) as u8;
            let p2_g = rng.range_u64(0, 2) as u8;
            let matchup = rng.range_u64(0, 2) as u8;
            let p1_reveals_first = rng.coin();
            let transcript = [
                cp(0, GUESS_UNREVEALED, GUESS_UNREVEALED, 255, 255),
                cp(1, GUESS_UNREVEALED, GUESS_UNREVEALED, first, 255),
                cp(2, GUESS_UNREVEALED, GUESS_UNREVEALED, first, 255),
                if p1_reveals_first {
                    cp(3, p1_g, GUESS_UNREVEALED, first, matchup)
                } else {
                    cp(3, GUESS_UNREVEALED, p2_g, first, matchup)
                },
                cp(4, p1_g, p2_g, first, matchup),
            ];
            let p1_equivocated = rng.range_u64(0, 5) == 0;
            let p2_equivocated = rng.range_u64(0, 5) == 0;
            let clock_delta_b = rng.range_i64(-(skew as i64), skew as i64);
            let mut t_a = match_deadline;
            let mut leg_a_win_all_settled = false;
            let mut leg_b_win_all_settled = false;
            let mut leg_a_lose_all_settled = false;
            let mut leg_b_lose_all_settled = false;

            let mirror_cp_to_leg =
                |target: &mut CoreXMatch, pool: CoreXPool, c: CoreCheckpoint, ts: i64| {
                    if matches!(target.status, XMatchStatusCore::Locked) {
                        if let Ok(n) = plan_open_xclaim(*target, pool, c, ts) {
                            *target = n;
                        }
                    } else if matches!(target.status, XMatchStatusCore::Claiming) {
                        if let Ok(n) = plan_supersede_xclaim(*target, c, ts) {
                            *target = n;
                        }
                    }
                };

            let max_end = leg_a.claim_window_end + 3 * (skew as i64) + 100;
            for _step in 0..24 {
                t_a = (t_a + rng.range_i64(0, (w_secs as i64) / 2 + 10)).min(max_end);
                let t_b = t_a + clock_delta_b;
                let mirror_delay = rng.range_i64(0, (skew as i64).min((w_secs as i64) / 2 - 1));

                let act = rng.range_u64(0, 8);
                let on_a = rng.coin();
                let k = rng.range_u64(0, 5) as usize;
                let c = transcript[k];

                match act {
                    0 | 1 => {
                        // open_xclaim on chosen leg, mirrored to opposite leg by honest watchtower
                        if on_a {
                            if let Ok(n) = plan_open_xclaim(leg_a, pool_a, c, t_a) {
                                leg_a = n;
                                mirror_cp_to_leg(&mut leg_b, pool_b, c, t_b + mirror_delay);
                            }
                        } else if let Ok(n) = plan_open_xclaim(leg_b, pool_b, c, t_b) {
                            leg_b = n;
                            mirror_cp_to_leg(&mut leg_a, pool_a, c, t_a + mirror_delay);
                        }
                    }
                    2 | 3 => {
                        // supersede_xclaim on chosen leg, mirrored to opposite leg
                        if on_a {
                            if let Ok(n) = plan_supersede_xclaim(leg_a, c, t_a) {
                                leg_a = n;
                                mirror_cp_to_leg(&mut leg_b, pool_b, c, t_b + mirror_delay);
                            }
                        } else if let Ok(n) = plan_supersede_xclaim(leg_b, c, t_b) {
                            leg_b = n;
                            mirror_cp_to_leg(&mut leg_a, pool_a, c, t_a + mirror_delay);
                        }
                    }
                    4 => {
                        // counterparty equivocation (only if counterparty actually equivocated),
                        // mirrored as deadline-free local equivocation on the opposite leg!
                        if on_a && p2_equivocated {
                            if let Ok(n) = plan_counter_equivocation(leg_a, 2, 2, true, t_a) {
                                leg_a = n;
                                if let Ok(nb) = plan_local_equivocation(leg_b, 2, 2, true) {
                                    leg_b = nb;
                                }
                            }
                        } else if !on_a && p1_equivocated {
                            if let Ok(n) = plan_counter_equivocation(leg_b, 2, 2, true, t_b) {
                                leg_b = n;
                                if let Ok(na) = plan_local_equivocation(leg_a, 2, 2, true) {
                                    leg_a = na;
                                }
                            }
                        }
                    }
                    5 => {
                        // terminal settle_xmatch on chosen leg, mirrored via cp4/terminal to opposite
                        let term_out = derive_claim_outcome(
                            4,
                            transcript[4].p1_guess,
                            transcript[4].p2_guess,
                            transcript[4].first_committer,
                            transcript[4].matchup_type,
                        );
                        let term_u8 = outcome_to_u8(term_out);
                        if on_a {
                            if let Ok(s) = plan_settle_xmatch(
                                leg_a,
                                pool_a,
                                term_u8,
                                4,
                                t_a,
                                5_000,
                                false,
                                pool_a.free_lamports + pool_a.locked_lamports + RENT_FLOOR,
                                RENT_FLOOR,
                                stake + RENT_FLOOR,
                                RENT_FLOOR,
                            ) {
                                leg_a = s.xmatch;
                                pool_a = s.pool;
                                leg_a_win_all_settled = is_xleg_win_all(s.outcome, true);
                                leg_a_lose_all_settled = is_xleg_lose_all(s.outcome, true);
                                if let Ok(sb) = plan_settle_xmatch(
                                    leg_b,
                                    pool_b,
                                    term_u8,
                                    4,
                                    t_b + mirror_delay,
                                    5_000,
                                    false,
                                    pool_b.free_lamports + pool_b.locked_lamports + RENT_FLOOR,
                                    RENT_FLOOR,
                                    stake + RENT_FLOOR,
                                    RENT_FLOOR,
                                ) {
                                    leg_b = sb.xmatch;
                                    pool_b = sb.pool;
                                    leg_b_win_all_settled = is_xleg_win_all(sb.outcome, false);
                                    leg_b_lose_all_settled = is_xleg_lose_all(sb.outcome, false);
                                } else {
                                    mirror_cp_to_leg(
                                        &mut leg_b,
                                        pool_b,
                                        transcript[4],
                                        t_b + mirror_delay,
                                    );
                                }
                            }
                        } else if let Ok(s) = plan_settle_xmatch(
                            leg_b,
                            pool_b,
                            term_u8,
                            4,
                            t_b,
                            5_000,
                            false,
                            pool_b.free_lamports + pool_b.locked_lamports + RENT_FLOOR,
                            RENT_FLOOR,
                            stake + RENT_FLOOR,
                            RENT_FLOOR,
                        ) {
                            leg_b = s.xmatch;
                            pool_b = s.pool;
                            leg_b_win_all_settled = is_xleg_win_all(s.outcome, false);
                            leg_b_lose_all_settled = is_xleg_lose_all(s.outcome, false);
                            if let Ok(sa) = plan_settle_xmatch(
                                leg_a,
                                pool_a,
                                term_u8,
                                4,
                                t_a + mirror_delay,
                                5_000,
                                false,
                                pool_a.free_lamports + pool_a.locked_lamports + RENT_FLOOR,
                                RENT_FLOOR,
                                stake + RENT_FLOOR,
                                RENT_FLOOR,
                            ) {
                                leg_a = sa.xmatch;
                                pool_a = sa.pool;
                                leg_a_win_all_settled = is_xleg_win_all(sa.outcome, true);
                                leg_a_lose_all_settled = is_xleg_lose_all(sa.outcome, true);
                            } else {
                                mirror_cp_to_leg(
                                    &mut leg_a,
                                    pool_a,
                                    transcript[4],
                                    t_a + mirror_delay,
                                );
                            }
                        }
                    }
                    6 => {
                        // settle_xclaim on chosen leg
                        if on_a {
                            if let Ok(s) = plan_settle_xclaim(
                                leg_a,
                                pool_a,
                                t_a,
                                5_000,
                                false,
                                pool_a.free_lamports + pool_a.locked_lamports + RENT_FLOOR,
                                RENT_FLOOR,
                                stake + RENT_FLOOR,
                                RENT_FLOOR,
                            ) {
                                leg_a = s.xmatch;
                                pool_a = s.pool;
                                leg_a_win_all_settled = is_xleg_win_all(s.outcome, true);
                                leg_a_lose_all_settled = is_xleg_lose_all(s.outcome, true);
                            }
                        } else if let Ok(s) = plan_settle_xclaim(
                            leg_b,
                            pool_b,
                            t_b,
                            5_000,
                            false,
                            pool_b.free_lamports + pool_b.locked_lamports + RENT_FLOOR,
                            RENT_FLOOR,
                            stake + RENT_FLOOR,
                            RENT_FLOOR,
                        ) {
                            leg_b = s.xmatch;
                            pool_b = s.pool;
                            leg_b_win_all_settled = is_xleg_win_all(s.outcome, false);
                            leg_b_lose_all_settled = is_xleg_lose_all(s.outcome, false);
                        }
                    }
                    _ => {
                        // refund_xmatch(Timeout) on chosen leg
                        if on_a {
                            if let Ok(r) = plan_refund_xmatch(
                                leg_a,
                                pool_a,
                                RefundKindCore::Timeout,
                                t_a,
                                pool_a.free_lamports + pool_a.locked_lamports + RENT_FLOOR,
                                RENT_FLOOR,
                                stake + RENT_FLOOR,
                                RENT_FLOOR,
                            ) {
                                leg_a = r.xmatch;
                                pool_a = r.pool;
                            }
                        } else if let Ok(r) = plan_refund_xmatch(
                            leg_b,
                            pool_b,
                            RefundKindCore::Timeout,
                            t_b,
                            pool_b.free_lamports + pool_b.locked_lamports + RENT_FLOOR,
                            RENT_FLOOR,
                            stake + RENT_FLOOR,
                            RENT_FLOOR,
                        ) {
                            leg_b = r.xmatch;
                            pool_b = r.pool;
                        }
                    }
                }

                // Invariant (1): `LATE_MIRROR_CLAIM_FLAG == true` NEVER holds a `WinAll` outcome!
                if matches!(leg_a.status, XMatchStatusCore::Claiming)
                    && flag_is_late_mirror_claim(leg_a.flags)
                {
                    let out = outcome_from_u8(leg_a.best_outcome_kind).unwrap();
                    assert!(
                        !is_xleg_win_all(out, true),
                        "late_mirror_claim leg A must never hold WinAll"
                    );
                }
                if matches!(leg_b.status, XMatchStatusCore::Claiming)
                    && flag_is_late_mirror_claim(leg_b.flags)
                {
                    let out = outcome_from_u8(leg_b.best_outcome_kind).unwrap();
                    assert!(
                        !is_xleg_win_all(out, false),
                        "late_mirror_claim leg B must never hold WinAll"
                    );
                }
                // Invariant (2): BOTH legs can NEVER settle WinAll simultaneously!
                assert!(
                    !(leg_a_win_all_settled && leg_b_win_all_settled),
                    "2-leg float conservation violated: both legs settled WinAll!"
                );
            }

            // Force final settlement of any still-Claiming legs at t_final > claim_window_end.
            let t_final = leg_a.claim_window_end + 10;
            if matches!(leg_a.status, XMatchStatusCore::Claiming) {
                let s = plan_settle_xclaim(
                    leg_a,
                    pool_a,
                    t_final,
                    5_000,
                    false,
                    pool_a.free_lamports + pool_a.locked_lamports + RENT_FLOOR,
                    RENT_FLOOR,
                    stake + RENT_FLOOR,
                    RENT_FLOOR,
                )
                .unwrap();
                leg_a = s.xmatch;
                pool_a = s.pool;
                leg_a_win_all_settled = is_xleg_win_all(s.outcome, true);
                leg_a_lose_all_settled = is_xleg_lose_all(s.outcome, true);
            }
            if matches!(leg_b.status, XMatchStatusCore::Claiming) {
                let s = plan_settle_xclaim(
                    leg_b,
                    pool_b,
                    t_final,
                    5_000,
                    false,
                    pool_b.free_lamports + pool_b.locked_lamports + RENT_FLOOR,
                    RENT_FLOOR,
                    stake + RENT_FLOOR,
                    RENT_FLOOR,
                )
                .unwrap();
                leg_b = s.xmatch;
                pool_b = s.pool;
                leg_b_win_all_settled = is_xleg_win_all(s.outcome, false);
                leg_b_lose_all_settled = is_xleg_lose_all(s.outcome, false);
            }

            // Final coupled float-conservation check:
            if can_close_xmatch(leg_a.status) {
                assert_eq!(pool_a.locked_lamports, 0);
            }
            if can_close_xmatch(leg_b.status) {
                assert_eq!(pool_b.locked_lamports, 0);
            }
            assert!(!(leg_a_win_all_settled && leg_b_win_all_settled));
            if leg_a_win_all_settled {
                assert!(
                    leg_b_lose_all_settled,
                    "Leg A WinAll MUST pair with Leg B LoseAll under honest mirroring (status_b={:?}, best_b={})",
                    leg_b.status,
                    leg_b.best_outcome_kind
                );
            }
            if leg_b_win_all_settled {
                assert!(
                    leg_a_lose_all_settled,
                    "Leg B WinAll MUST pair with Leg A LoseAll under honest mirroring (status_a={:?}, best_a={})",
                    leg_a.status,
                    leg_a.best_outcome_kind
                );
            }
        }

        // Part 2: Randomized ISA-CHAIN-1 honest-winner liveness fuzzer across all
        // k_poison < k_rebut pairs in 0..=4 for both P1 and P2.
        for _ in 0..200 {
            let local_is_p1 = rng.coin();
            let (m, pool) = locked_match_and_pool(local_is_p1);
            let d = m.match_deadline;

            // Choose poisoning step k_poison in {1, 3} (the LoseAll non-terminal steps).
            let poison_step = if rng.coin() { 1u8 } else { 3u8 };
            let poison_cp = if poison_step == 1 {
                cp(1, 255, 255, if local_is_p1 { 2 } else { 1 }, 255)
            } else if local_is_p1 {
                cp(3, 255, 1, 1, 255)
            } else {
                cp(3, 1, 255, 1, 255)
            };
            let poison_start =
                step_claim_deadline(d, m.claim_window_secs, poison_step).unwrap() + 1;
            let poison_end = effective_late_mirror_open_deadline(m, poison_step).unwrap();
            let poison_ts = rng.range_i64(poison_start, poison_end);
            let poisoned = plan_open_xclaim(m, pool, poison_cp, poison_ts).unwrap();
            assert!(flag_is_late_mirror_claim(poisoned.flags));

            // Honest rebuttal step k_rebut > poison_step yielding WinAll:
            let rebut_step = if poison_step == 1 && rng.coin() {
                3u8
            } else {
                4u8
            };
            let rebut_cp = if rebut_step == 3 {
                if local_is_p1 {
                    cp(3, 1, 255, 1, 255)
                } else {
                    cp(3, 255, 1, 1, 255)
                }
            } else if local_is_p1 {
                cp(4, 1, 0, 1, 1)
            } else {
                cp(4, 0, 1, 1, 1)
            };
            let rebut_end = step_claim_deadline(d, m.claim_window_secs, rebut_step).unwrap();
            if poison_ts <= rebut_end {
                let in_win_ts = rng.range_i64(poison_ts, rebut_end);
                let res = plan_supersede_xclaim(poisoned, rebut_cp, in_win_ts).unwrap();
                assert!(!flag_is_late_mirror_claim(res.flags));
                let out = outcome_from_u8(res.best_outcome_kind).unwrap();
                assert!(
                    is_xleg_win_all(out, local_is_p1),
                    "in-window supersede MUST yield uncapped WinAll"
                );
            }
            // Past rebut_end up to effective_rebuttal_close_deadline: MUST cap to KeepStake!
            let late_rebut_end = effective_rebuttal_close_deadline(poisoned).unwrap();
            if rebut_end < late_rebut_end {
                let late_ts = rng.range_i64(rebut_end + 1, late_rebut_end);
                let res_late = plan_supersede_xclaim(poisoned, rebut_cp, late_ts).unwrap();
                assert!(flag_is_late_mirror_claim(res_late.flags));
                assert_eq!(
                    res_late.best_outcome_kind,
                    outcome_to_u8(XOutcomeCore::HomogBothCorrect)
                );
            }
            // Counter-equivocation at any ts <= effective_dispute_close_deadline: uncapped WinAll!
            let disp_end = effective_dispute_close_deadline(poisoned).unwrap();
            let eq_ts = rng.range_i64(poison_ts, disp_end);
            let eq = plan_counter_equivocation(poisoned, 2, 2, true, eq_ts).unwrap();
            assert!(!flag_is_late_mirror_claim(eq.flags));
            let eq_out = outcome_from_u8(eq.best_outcome_kind).unwrap();
            assert!(is_xleg_win_all(eq_out, local_is_p1));
        }
    }

    #[test]
    fn conjecture1_bug1a_bug1b_and_bug2a_two_leg_exploit_regressions() {
        // Explicit coupled regression test for the 3 machine-proved exploits discovered by
        // Lean 4 Aeneas formal verification of Conjecture 1 (2026-12-29):
        //   - Bug #1A: Locked leg B settled KeepStake at D + 7*W while leg A claimed WinAll.
        //   - Bug #1B: Claiming(LoseAll) leg B settled KeepStake at D + 7*W while leg A
        //     settled WinAll at D + 8*W + 1 (watchtower missed D + 7*W downgrade deadline).
        //   - Bug #2A: Non-operator locked leg A at F - 2*S while leg B refunded NoCert under
        //     per-chain UTC clock skew S = 900, W = 3600 (now_B + S > F + 2*S when W > 2*S).
        let (leg_a, pool_a) = locked_match_and_pool(true); // P1
        let (leg_b, pool_b) = locked_match_and_pool(false); // P2
        let d = leg_a.match_deadline;
        let w = i64::from(leg_a.claim_window_secs);
        let pool_bal = pool_b.free_lamports + pool_b.locked_lamports + RENT_FLOOR;
        let match_bal = leg_b.stake_lamports + RENT_FLOOR;

        // Bug #1A: Leg A opens cp1 (TimeoutP1Wins = WinAll for P1) at D + 2*W;
        // Leg B (still Locked) attempts non-LoseAll settle_xmatch(HomogBothCorrect) at D + 7*W.
        let cp1 = cp(1, 255, 255, 1, 255);
        let leg_a_claim = plan_open_xclaim(leg_a, pool_a, cp1, d + 2 * w).unwrap();
        assert!(is_xleg_win_all(
            outcome_from_u8(leg_a_claim.best_outcome_kind).unwrap(),
            true
        ));
        assert_eq!(
            plan_settle_xmatch(
                leg_b,
                pool_b,
                outcome_to_u8(XOutcomeCore::HomogBothCorrect),
                TERMINAL_STEP_COUNT,
                d + 7 * w,
                5_000,
                false,
                pool_bal,
                RENT_FLOOR,
                match_bal,
                RENT_FLOOR,
            ),
            Err(XChainCoreError::DeadlinePassed)
        );

        // Bug #1B: Leg B holds late-mirror Claiming(LoseAll) opened at D + 2*W + 1;
        // non-LoseAll settle_xmatch(HomogBothCorrect) MUST fail at D + 6*W + 1 and D + 7*W,
        // while at D + 6*W (exact rebuttal close) it leaves a full W window [D+6W, D+7W]
        // for the watchtower to downgrade Leg A before effective_dispute_close_deadline (D + 7*W).
        let leg_b_late = plan_open_xclaim(leg_b, pool_b, cp1, d + 2 * w + 1).unwrap();
        assert_eq!(
            plan_settle_xmatch(
                leg_b_late,
                pool_b,
                outcome_to_u8(XOutcomeCore::HomogBothCorrect),
                TERMINAL_STEP_COUNT,
                d + 6 * w + 1,
                5_000,
                false,
                pool_bal,
                RENT_FLOOR,
                match_bal,
                RENT_FLOOR,
            ),
            Err(XChainCoreError::DeadlinePassed)
        );
        assert_eq!(
            plan_settle_xmatch(
                leg_b_late,
                pool_b,
                outcome_to_u8(XOutcomeCore::HomogBothCorrect),
                TERMINAL_STEP_COUNT,
                d + 7 * w,
                5_000,
                false,
                pool_bal,
                RENT_FLOOR,
                match_bal,
                RENT_FLOOR,
            ),
            Err(XChainCoreError::DeadlinePassed)
        );
        // At D + 6*W, Leg B settles KeepStake cleanly AND watchtower mirrors cp4 onto Leg A
        // within [D + 6*W, D + 7*W] (t = D + 6*W + 2*S + 100 <= D + 7*W), downgrading Leg A!
        let _leg_b_ok = plan_settle_xmatch(
            leg_b_late,
            pool_b,
            outcome_to_u8(XOutcomeCore::HomogBothCorrect),
            TERMINAL_STEP_COUNT,
            d + 6 * w,
            5_000,
            false,
            pool_bal,
            RENT_FLOOR,
            match_bal,
            RENT_FLOOR,
        )
        .unwrap();
        let cp4_keep = cp(4, 0, 0, 1, 0); // HomogBothCorrect (KeepStake)
        let leg_a_downgraded =
            plan_supersede_xclaim(leg_a_claim, cp4_keep, d + 6 * w + 2 * 900 + 100).unwrap();
        assert_eq!(
            leg_a_downgraded.best_outcome_kind,
            outcome_to_u8(XOutcomeCore::HomogBothCorrect)
        );

        // Bug #2A: Non-operator lock at t_A = F - 2*S (inside (F - W, F]) MUST fail
        // DeadlinePassed, preventing a skewed-clock peer on Leg B from refunding NoCert while
        // Leg A locks permissionlessly.
        let mut funded_a = funded_match(true);
        funded_a.fund_deadline = 10_000;
        funded_a.match_deadline = 15_000;
        let pool_fresh = sample_pool(); // skew = 900, max_claim_window = 3600
        let t_bug2a = funded_a.fund_deadline - 2 * i64::from(pool_fresh.skew_margin_secs); // 8200
        assert_eq!(
            plan_lock_tranche(
                funded_a,
                pool_fresh,
                None,
                40_000_000,
                3_600,
                u64::try_from(t_bug2a).unwrap(),
                60,
                t_bug2a,
                false,
            ),
            Err(XChainCoreError::DeadlinePassed)
        );
        // Exact boundary F - W (6400) succeeds for non-operator.
        let t_ok = funded_a.fund_deadline - 3_600;
        assert!(plan_lock_tranche(
            funded_a,
            pool_fresh,
            None,
            40_000_000,
            3_600,
            u64::try_from(t_ok).unwrap(),
            60,
            t_ok,
            false,
        )
        .is_ok());

        // Attack 1C' (F-1): Leg B settles HomogBothCorrect at exact D + 6*W; Leg A fires
        // counter_equivocation at D + 6*W + 1 (or D + 7*W), setting best_step = 255 & WinAll.
        // Past D + 6*W, `plan_downgrade_xclaim_with_cert` non-terminally downgrades Leg A
        // from Claiming(WinAll, 255) -> Claiming(HomogBothCorrect, 255) so settle_xclaim
        // after D + 8*W releases 100% of tranche while keeping prove_local_equivocation open!
        let leg_a_eq = plan_counter_equivocation(leg_a, 1, 1, true, d + 7 * w).unwrap();
        assert_eq!(leg_a_eq.best_step_count, EQUIVOCATION_FINAL_STEP);
        assert!(is_xleg_win_all(
            outcome_from_u8(leg_a_eq.best_outcome_kind).unwrap(),
            true
        ));
        let leg_a_down = plan_downgrade_xclaim_with_cert(
            leg_a_eq,
            outcome_to_u8(XOutcomeCore::HomogBothCorrect),
            TERMINAL_STEP_COUNT,
        )
        .unwrap();
        assert_eq!(leg_a_down.status, XMatchStatusCore::Claiming);
        assert_eq!(leg_a_down.best_step_count, EQUIVOCATION_FINAL_STEP);
        assert_eq!(
            leg_a_down.best_outcome_kind,
            outcome_to_u8(XOutcomeCore::HomogBothCorrect)
        );
        // Settle claim after D + 8*W pays stake only (0 tranche drained).
        let settled_a = plan_settle_xclaim(
            leg_a_down,
            pool_a,
            d + 8 * w + 1,
            5_000,
            false,
            pool_a.free_lamports + pool_a.locked_lamports + RENT_FLOOR,
            RENT_FLOOR,
            leg_a.stake_lamports + RENT_FLOOR,
            RENT_FLOOR,
        )
        .unwrap();
        assert_eq!(
            settled_a.pool.free_lamports,
            pool_a.free_lamports + leg_a.tranche_lamports
        );
        assert_eq!(settled_a.split.to_player, leg_a.stake_lamports);

        // Non-equivocated Claiming(WinAll, step=1) bumps best_step to TERMINAL_STEP_COUNT (4),
        // blocking checkpoint supersedes while leaving counter_equivocation/local_equivocation open.
        let leg_a_cp1_down = plan_downgrade_xclaim_with_cert(
            leg_a_claim,
            outcome_to_u8(XOutcomeCore::HomogBothCorrect),
            TERMINAL_STEP_COUNT,
        )
        .unwrap();
        assert_eq!(leg_a_cp1_down.status, XMatchStatusCore::Claiming);
        assert_eq!(leg_a_cp1_down.best_step_count, TERMINAL_STEP_COUNT);
        assert_eq!(
            leg_a_cp1_down.best_outcome_kind,
            outcome_to_u8(XOutcomeCore::HomogBothCorrect)
        );
        // Rejects Locked, Claiming(LoseAll), already-downgraded Claiming(KeepStake),
        // WinAll target, LoseAll target, and local_equivocated.
        assert_eq!(
            plan_downgrade_xclaim_with_cert(
                leg_b,
                outcome_to_u8(XOutcomeCore::HomogBothCorrect),
                TERMINAL_STEP_COUNT
            ),
            Err(XChainCoreError::DeadlinePassed)
        );
        assert_eq!(
            plan_downgrade_xclaim_with_cert(
                leg_b_late,
                outcome_to_u8(XOutcomeCore::HomogBothCorrect),
                TERMINAL_STEP_COUNT
            ),
            Err(XChainCoreError::DeadlinePassed)
        );
        assert_eq!(
            plan_downgrade_xclaim_with_cert(
                leg_a_down,
                outcome_to_u8(XOutcomeCore::HomogBothCorrect),
                TERMINAL_STEP_COUNT
            ),
            Err(XChainCoreError::DeadlinePassed)
        );
        assert_eq!(
            plan_downgrade_xclaim_with_cert(
                leg_a_eq,
                outcome_to_u8(XOutcomeCore::HeteroP1Wins),
                TERMINAL_STEP_COUNT
            ),
            Err(XChainCoreError::DeadlinePassed)
        );
        assert_eq!(
            plan_downgrade_xclaim_with_cert(
                leg_a_eq,
                outcome_to_u8(XOutcomeCore::HeteroP2Wins),
                TERMINAL_STEP_COUNT
            ),
            Err(XChainCoreError::DeadlinePassed)
        );
    }
}
