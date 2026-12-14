#![no_std]
#![forbid(unsafe_code)]
#![deny(warnings)]
#![deny(clippy::all)]
#![deny(clippy::arithmetic_side_effects)]

//! Pure `no_std`, overflow-checked settlement and accounting core for Swarm Tips
//! Solana programs (`extension-credit`, `shillbot`, `coordination-game`).
//!
//! This file is the single source of truth mechanically extracted via
//! `cargo xtask extract-protocol-math-lean` into
//! `SwarmProofs.Chains.ProtocolMath.Defs.V3` (while frozen `Defs.V1` and
//! `Defs.V2` remain immutable in `proofs/SwarmProofs/registry.json`) and via
//! `cargo xtask extract-aeneas` into `proofs/SoftwareFV/Aeneas/ProtocolMath.lean`.
//! Any edit here without re-extracting fails CI, eliminating the hand-transcription
//! gap between production Rust arithmetic and Lean 4 proofs.

pub const BPS_DENOMINATOR: u64 = 10_000;
pub const MAX_PROTOCOL_FEE_BPS: u64 = 1_000;
/// Live-contract maximum composite score (`shared::MAX_SCORE` / `VerifyLib.MAX_SCORE`).
pub const MAX_SCORE_V2: u64 = 1_000_000;
/// Live-contract maximum protocol fee in basis points (`shared::MAX_PROTOCOL_FEE_BPS` / `ShillbotEscrow::MAX_FEE_BPS`).
pub const MAX_PROTOCOL_FEE_BPS_V2: u64 = 2_500;
/// Live-contract minimum treasury split in basis points (`GlobalConfig::MIN_TREASURY_SPLIT_BPS` / `CrossChainGame::MIN_SPLIT_BPS`).
pub const MIN_TREASURY_SPLIT_BPS_V2: u64 = 2_000;
/// Live-contract maximum treasury split in basis points (`GlobalConfig::MAX_TREASURY_SPLIT_BPS` / `CrossChainGame::MAX_SPLIT_BPS`).
pub const MAX_TREASURY_SPLIT_BPS_V2: u64 = 8_000;

/// Result of splitting routed earnings on an `extension-credit` `Advance` vault.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdvanceSplit {
    pub to_backer: u64,
    pub to_recipient: u64,
    pub new_recouped: u64,
    pub remaining_balance: u64,
}

/// Exact `extension-credit::route_and_recoup` arithmetic split:
/// distributes `balance - rent_floor` backer-first up to `outstanding = advance_lamports - recouped_lamports`,
/// sending any remainder to `recipient` and preserving `rent_floor` in the vault.
pub fn compute_route_and_recoup(
    balance: u64,
    rent_floor: u64,
    advance_lamports: u64,
    recouped_lamports: u64,
) -> Option<AdvanceSplit> {
    let available = balance.saturating_sub(rent_floor);
    let outstanding = advance_lamports.checked_sub(recouped_lamports)?;
    let to_backer = available.min(outstanding);
    let to_recipient = available.checked_sub(to_backer)?;
    let new_recouped = recouped_lamports.checked_add(to_backer)?;
    let after_backer = balance.checked_sub(to_backer)?;
    let remaining_balance = after_backer.checked_sub(to_recipient)?;
    Some(AdvanceSplit {
        to_backer,
        to_recipient,
        new_recouped,
        remaining_balance,
    })
}

/// Exact `extension-credit::mark_default` arithmetic split:
/// rejects already-recouped advances (`outstanding == 0`) and vaults whose
/// routed balance already covers remaining principal (`available >= outstanding`,
/// `SOL-02` / `LOW-03`), sweeps `available` (`< outstanding`) to `backer` with
/// `to_recipient = 0`, and leaves `rent_floor` for `close = backer`.
pub fn compute_mark_default(
    balance: u64,
    rent_floor: u64,
    advance_lamports: u64,
    recouped_lamports: u64,
) -> Option<AdvanceSplit> {
    let available = balance.saturating_sub(rent_floor);
    let outstanding = advance_lamports.checked_sub(recouped_lamports)?;
    if outstanding == 0 {
        return None;
    }
    if available >= outstanding {
        return None;
    }
    let to_backer = available;
    let to_recipient = available.checked_sub(to_backer)?;
    let new_recouped = recouped_lamports.checked_add(to_backer)?;
    let after_backer = balance.checked_sub(to_backer)?;
    let remaining_balance = after_backer.checked_sub(to_recipient)?;
    Some(AdvanceSplit {
        to_backer,
        to_recipient,
        new_recouped,
        remaining_balance,
    })
}

/// Result of computing a finalized `shillbot` task payout split from escrow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaskPayoutSplit {
    pub payment_amount: u64,
    pub fee_amount: u64,
    pub client_refund: u64,
}

/// Exact `shillbot` score-proportional escrow payout split with `u128` intermediate
/// precision: below `quality_threshold`, 100% refunds to client; otherwise
/// `gross = floor(escrow * score / max_score)`, `fee = floor(gross * fee_bps / 10_000)`,
/// `payment = gross - fee`, and `client_refund = escrow - gross`.
pub fn compute_task_payout(
    escrow_lamports: u64,
    score: u64,
    quality_threshold: u64,
    max_score: u64,
    fee_bps: u64,
) -> Option<TaskPayoutSplit> {
    if max_score == 0 {
        return None;
    }
    if score > max_score {
        return None;
    }
    if fee_bps > MAX_PROTOCOL_FEE_BPS {
        return None;
    }
    if score < quality_threshold {
        return Some(TaskPayoutSplit {
            payment_amount: 0,
            fee_amount: 0,
            client_refund: escrow_lamports,
        });
    }
    let gross = mul_div_u64(escrow_lamports, score, max_score)?;
    let fee_amount = mul_div_u64(gross, fee_bps, BPS_DENOMINATOR)?;
    let payment_amount = gross.checked_sub(fee_amount)?;
    let total_out = payment_amount.checked_add(fee_amount)?;
    let client_refund = escrow_lamports.checked_sub(total_out)?;
    Some(TaskPayoutSplit {
        payment_amount,
        fee_amount,
        client_refund,
    })
}

/// Terminal outcome classes for a `coordination-game` cross-chain match leg.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum XOutcome {
    BothWin,
    P1Wins,
    P2Wins,
    BothLose,
}

/// Per-leg settlement distribution for `coordination-game::resolve_xleg`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct XLegSplit {
    pub to_player: u64,
    pub to_fee: u64,
    pub to_prize: u64,
    pub to_pool_reimburse: u64,
    pub tranche_released: u64,
}

/// Exact `coordination-game` cross-chain leg settlement split (`fee_bps <= 1000`).
pub fn compute_xleg_split(
    stake: u64,
    tranche: u64,
    fee_bps: u64,
    seat_is_p1: bool,
    outcome: XOutcome,
) -> Option<XLegSplit> {
    if fee_bps > MAX_PROTOCOL_FEE_BPS {
        return None;
    }
    let fee_cut = mul_div_u64(stake, fee_bps, BPS_DENOMINATOR)?;
    let net_stake = stake.checked_sub(fee_cut)?;
    match outcome {
        XOutcome::BothWin => Some(XLegSplit {
            to_player: stake,
            to_fee: 0,
            to_prize: 0,
            to_pool_reimburse: 0,
            tranche_released: tranche,
        }),
        XOutcome::P1Wins => {
            if seat_is_p1 {
                let total_win = stake.checked_add(tranche)?;
                Some(XLegSplit {
                    to_player: total_win,
                    to_fee: 0,
                    to_prize: 0,
                    to_pool_reimburse: 0,
                    tranche_released: 0,
                })
            } else {
                Some(XLegSplit {
                    to_player: 0,
                    to_fee: fee_cut,
                    to_prize: 0,
                    to_pool_reimburse: net_stake,
                    tranche_released: tranche,
                })
            }
        }
        XOutcome::P2Wins => {
            if seat_is_p1 {
                Some(XLegSplit {
                    to_player: 0,
                    to_fee: fee_cut,
                    to_prize: 0,
                    to_pool_reimburse: net_stake,
                    tranche_released: tranche,
                })
            } else {
                let total_win = stake.checked_add(tranche)?;
                Some(XLegSplit {
                    to_player: total_win,
                    to_fee: 0,
                    to_prize: 0,
                    to_pool_reimburse: 0,
                    tranche_released: 0,
                })
            }
        }
        XOutcome::BothLose => Some(XLegSplit {
            to_player: 0,
            to_fee: fee_cut,
            to_prize: net_stake,
            to_pool_reimburse: 0,
            tranche_released: tranche,
        }),
    }
}

/// Live-contract-aligned `shillbot` task payout split matching
/// `programs/shillbot/src/scoring.rs::compute_payment` and
/// `evm/src/ShillbotEscrow.sol::_computePayment` byte-for-math-exact:
/// - rejects `score > MAX_SCORE_V2`, `threshold > MAX_SCORE_V2`, or
///   `fee_bps > MAX_PROTOCOL_FEE_BPS_V2` (`2500 bps`),
/// - below `threshold` or when `threshold == MAX_SCORE_V2` (`score_range == 0`),
///   pays `0` and refunds 100% to client,
/// - otherwise `gross = floor(reward_lamports * (score - threshold) / (MAX_SCORE_V2 - threshold))`,
///   `fee = floor(gross * fee_bps / 10_000)`, `payment = gross - fee`, and
///   `client_refund = reward_lamports - (payment + fee)`.
pub fn compute_task_payout_v2(
    reward_lamports: u64,
    score: u64,
    threshold: u64,
    fee_bps: u64,
) -> Option<TaskPayoutSplit> {
    if score > MAX_SCORE_V2 {
        return None;
    }
    if threshold > MAX_SCORE_V2 {
        return None;
    }
    if fee_bps > MAX_PROTOCOL_FEE_BPS_V2 {
        return None;
    }
    if score < threshold {
        return Some(TaskPayoutSplit {
            payment_amount: 0,
            fee_amount: 0,
            client_refund: reward_lamports,
        });
    }
    let score_range = MAX_SCORE_V2.checked_sub(threshold)?;
    if score_range == 0 {
        return Some(TaskPayoutSplit {
            payment_amount: 0,
            fee_amount: 0,
            client_refund: reward_lamports,
        });
    }
    let score_above = score.checked_sub(threshold)?;
    let gross = mul_div_u64(reward_lamports, score_above, score_range)?;
    let fee_amount = mul_div_u64(gross, fee_bps, BPS_DENOMINATOR)?;
    let payment_amount = gross.checked_sub(fee_amount)?;
    let total_out = payment_amount.checked_add(fee_amount)?;
    let client_refund = reward_lamports.checked_sub(total_out)?;
    Some(TaskPayoutSplit {
        payment_amount,
        fee_amount,
        client_refund,
    })
}

/// Live-contract 9-outcome wire enum mirroring `chain_core::game` (`0..=8`),
/// `programs/coordination-game/src/payoff.rs` (`XKIND_*`), and `evm/src/CertLib.sol`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum XOutcomeKind {
    HomogBothCorrect,
    HomogP1Correct,
    HomogP2Correct,
    BothWrong,
    HeteroP1Wins,
    HeteroP2Wins,
    TimeoutP1Wins,
    TimeoutP2Wins,
    TimeoutBothForfeit,
}

/// Live-contract per-leg settlement distribution mirroring
/// `programs/coordination-game/src/payoff.rs::XLegResolution` and
/// `evm/src/CrossChainGame.sol::_execute`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct XLegSplitV2 {
    pub to_player: u64,
    pub to_treasury: u64,
    pub to_prize: u64,
    pub to_pool_reimburse: u64,
    pub tranche_released: u64,
}

/// Live-contract-aligned `coordination-game::resolve_xleg` / `CrossChainGame::_execute`
/// cross-chain leg settlement split:
/// - requires `stake > 0`, `treasury_split_bps ∈ [2000, 8000]`, and `stake + tranche <= u64::MAX`,
/// - covers all 9 canonical outcome kinds (`XOutcomeKind`),
/// - on `LoseAll` (hetero/timeout loss), routes 100% of loser stake to `to_pool_reimburse`
///   (`to_treasury = 0`) so `WinAll + LoseAll` has 0-net operator float drift across chains,
/// - on `HalfBack`, returns `floor(stake / 2)` to player and splits `stake - half` between
///   `to_treasury` and `to_prize`,
/// - on `ForfeitToTreasury`, splits full `stake` between `to_treasury` and `to_prize`,
/// - conserves `to_player + to_treasury + to_prize + to_pool_reimburse + tranche_released == stake + tranche`.
pub fn compute_xleg_split_v2(
    stake: u64,
    tranche: u64,
    treasury_split_bps: u64,
    local_is_p1: bool,
    outcome: XOutcomeKind,
) -> Option<XLegSplitV2> {
    if stake == 0 {
        return None;
    }
    if treasury_split_bps < MIN_TREASURY_SPLIT_BPS_V2 {
        return None;
    }
    if treasury_split_bps > MAX_TREASURY_SPLIT_BPS_V2 {
        return None;
    }
    let total_win = stake.checked_add(tranche)?;
    let half = stake.checked_div(2)?;
    let half_forfeit = stake.checked_sub(half)?;
    let half_treasury = mul_div_u64(half_forfeit, treasury_split_bps, BPS_DENOMINATOR)?;
    let half_prize = half_forfeit.checked_sub(half_treasury)?;
    let full_treasury = mul_div_u64(stake, treasury_split_bps, BPS_DENOMINATOR)?;
    let full_prize = stake.checked_sub(full_treasury)?;
    match outcome {
        XOutcomeKind::HomogBothCorrect => Some(XLegSplitV2 {
            to_player: stake,
            to_treasury: 0,
            to_prize: 0,
            to_pool_reimburse: 0,
            tranche_released: tranche,
        }),
        XOutcomeKind::HomogP1Correct => {
            if local_is_p1 {
                Some(XLegSplitV2 {
                    to_player: half,
                    to_treasury: half_treasury,
                    to_prize: half_prize,
                    to_pool_reimburse: 0,
                    tranche_released: tranche,
                })
            } else {
                Some(XLegSplitV2 {
                    to_player: 0,
                    to_treasury: full_treasury,
                    to_prize: full_prize,
                    to_pool_reimburse: 0,
                    tranche_released: tranche,
                })
            }
        }
        XOutcomeKind::HomogP2Correct => {
            if local_is_p1 {
                Some(XLegSplitV2 {
                    to_player: 0,
                    to_treasury: full_treasury,
                    to_prize: full_prize,
                    to_pool_reimburse: 0,
                    tranche_released: tranche,
                })
            } else {
                Some(XLegSplitV2 {
                    to_player: half,
                    to_treasury: half_treasury,
                    to_prize: half_prize,
                    to_pool_reimburse: 0,
                    tranche_released: tranche,
                })
            }
        }
        XOutcomeKind::BothWrong | XOutcomeKind::TimeoutBothForfeit => Some(XLegSplitV2 {
            to_player: 0,
            to_treasury: full_treasury,
            to_prize: full_prize,
            to_pool_reimburse: 0,
            tranche_released: tranche,
        }),
        XOutcomeKind::HeteroP1Wins | XOutcomeKind::TimeoutP1Wins => {
            if local_is_p1 {
                Some(XLegSplitV2 {
                    to_player: total_win,
                    to_treasury: 0,
                    to_prize: 0,
                    to_pool_reimburse: 0,
                    tranche_released: 0,
                })
            } else {
                Some(XLegSplitV2 {
                    to_player: 0,
                    to_treasury: 0,
                    to_prize: 0,
                    to_pool_reimburse: stake,
                    tranche_released: tranche,
                })
            }
        }
        XOutcomeKind::HeteroP2Wins | XOutcomeKind::TimeoutP2Wins => {
            if local_is_p1 {
                Some(XLegSplitV2 {
                    to_player: 0,
                    to_treasury: 0,
                    to_prize: 0,
                    to_pool_reimburse: stake,
                    tranche_released: tranche,
                })
            } else {
                Some(XLegSplitV2 {
                    to_player: total_win,
                    to_treasury: 0,
                    to_prize: 0,
                    to_pool_reimburse: 0,
                    tranche_released: 0,
                })
            }
        }
    }
}

/// Checked `floor(a * b / denom)` computed in `u128`, returning `None` if `denom == 0`
/// or the quotient exceeds `u64::MAX`.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn route_and_recoup_conserves_lamports_and_caps_backer_recoupment() {
        let s = compute_route_and_recoup(6_624_280, 1_224_280, 2_600_000, 0).unwrap();
        assert_eq!(s.to_backer, 2_600_000);
        assert_eq!(s.to_recipient, 2_800_000);
        assert_eq!(s.new_recouped, 2_600_000);
        assert_eq!(s.remaining_balance, 1_224_280);
        assert_eq!(
            s.to_backer
                .checked_add(s.to_recipient)
                .unwrap()
                .checked_add(s.remaining_balance)
                .unwrap(),
            6_624_280
        );

        // Over-recouped corrupted state fails closed with None.
        assert!(compute_route_and_recoup(2_000_000, 1_224_280, 100, 101).is_none());
    }

    #[test]
    fn mark_default_rejects_fully_recouped_and_covered_vaults() {
        // Already recouped (outstanding == 0) -> None
        assert!(compute_mark_default(1_224_280, 1_224_280, 2_600_000, 2_600_000).is_none());
        // LOW-03: available == outstanding (1_600_000) -> None
        assert!(compute_mark_default(2_824_280, 1_224_280, 2_600_000, 1_000_000).is_none());
        // LOW-03: available > outstanding (5_400_000 > 1_600_000) -> None
        assert!(compute_mark_default(6_624_280, 1_224_280, 2_600_000, 1_000_000).is_none());
        // Partial balance (available = 600_000 < outstanding = 1_600_000) -> sweeps available to backer
        let s = compute_mark_default(1_824_280, 1_224_280, 2_600_000, 1_000_000).unwrap();
        assert_eq!(s.to_backer, 600_000);
        assert_eq!(s.to_recipient, 0);
        assert_eq!(s.new_recouped, 1_600_000);
        assert_eq!(s.remaining_balance, 1_224_280);
    }

    #[test]
    fn task_payout_handles_full_threshold_zero_and_u64_max_escrow() {
        let full = compute_task_payout(10_000_000, 1_000_000, 700_000, 1_000_000, 1_000).unwrap();
        assert_eq!(full.payment_amount, 9_000_000);
        assert_eq!(full.fee_amount, 1_000_000);
        assert_eq!(full.client_refund, 0);

        let below = compute_task_payout(10_000_000, 699_999, 700_000, 1_000_000, 1_000).unwrap();
        assert_eq!(below.payment_amount, 0);
        assert_eq!(below.fee_amount, 0);
        assert_eq!(below.client_refund, 10_000_000);

        // u64::MAX escrow must not overflow intermediate u128 multiplication.
        let max = compute_task_payout(u64::MAX, 1_000_000, 1, 1_000_000, 1_000).unwrap();
        assert_eq!(
            u128::from(max.payment_amount)
                .checked_add(u128::from(max.fee_amount))
                .unwrap()
                .checked_add(u128::from(max.client_refund))
                .unwrap(),
            u128::from(u64::MAX)
        );

        // Invalid parameters fail closed.
        assert!(compute_task_payout(1_000, 1, 0, 0, 100).is_none());
        assert!(compute_task_payout(1_000, 11, 0, 10, 100).is_none());
        assert!(compute_task_payout(1_000, 5, 0, 10, 1_001).is_none());
    }

    #[test]
    fn xleg_split_rejects_winner_overflow_and_conserves_value() {
        let win = compute_xleg_split(1_000_000, 900_000, 1_000, true, XOutcome::P1Wins).unwrap();
        assert_eq!(win.to_player, 1_900_000);
        assert_eq!(win.tranche_released, 0);

        let lose = compute_xleg_split(1_000_000, 900_000, 1_000, false, XOutcome::P1Wins).unwrap();
        assert_eq!(lose.to_fee, 100_000);
        assert_eq!(lose.to_pool_reimburse, 900_000);
        assert_eq!(lose.tranche_released, 900_000);

        // Overflow on `stake + tranche` returns None rather than wrapping.
        assert!(compute_xleg_split(u64::MAX, 1, 1_000, true, XOutcome::P1Wins).is_none());
    }

    #[test]
    fn task_payout_v2_matches_live_shillbot_scoring_boundary_vectors() {
        // Exact boundary vectors from `programs/shillbot/src/scoring.rs` unit tests:
        // 1. Below threshold -> (0, 0, escrow)
        let r = compute_task_payout_v2(1_000_000, 100_000, 200_000, 1_000).unwrap();
        assert_eq!(
            (r.payment_amount, r.fee_amount, r.client_refund),
            (0, 0, 1_000_000)
        );

        // 2. At threshold -> (0, 0, escrow) because (score - threshold) == 0
        let r = compute_task_payout_v2(1_000_000, 200_000, 200_000, 1_000).unwrap();
        assert_eq!(
            (r.payment_amount, r.fee_amount, r.client_refund),
            (0, 0, 1_000_000)
        );

        // 3. Just above threshold: score = 200_001, threshold = 200_000, escrow = 1e9, fee = 1000 bps
        let r = compute_task_payout_v2(1_000_000_000, 200_001, 200_000, 1_000).unwrap();
        assert_eq!(
            (r.payment_amount, r.fee_amount, r.client_refund),
            (1_125, 125, 999_998_750)
        );

        // 4. Midpoint score: (600k - 200k) / (1M - 200k) = 0.5 -> gross = 500k, fee = 50k, pay = 450k
        let r = compute_task_payout_v2(1_000_000, 600_000, 200_000, 1_000).unwrap();
        assert_eq!(
            (r.payment_amount, r.fee_amount, r.client_refund),
            (450_000, 50_000, 500_000)
        );

        // 5. Max score at max fee (2500 bps = 25%): gross = 1M, fee = 250k, pay = 750k, refund = 0
        let r = compute_task_payout_v2(1_000_000, MAX_SCORE_V2, 200_000, MAX_PROTOCOL_FEE_BPS_V2)
            .unwrap();
        assert_eq!(
            (r.payment_amount, r.fee_amount, r.client_refund),
            (750_000, 250_000, 0)
        );

        // 6. Min fee (100 bps) & zero fee (0 bps)
        let r = compute_task_payout_v2(1_000_000, MAX_SCORE_V2, 200_000, 100).unwrap();
        assert_eq!(
            (r.payment_amount, r.fee_amount, r.client_refund),
            (990_000, 10_000, 0)
        );
        let r = compute_task_payout_v2(1_000_000, MAX_SCORE_V2, 200_000, 0).unwrap();
        assert_eq!(
            (r.payment_amount, r.fee_amount, r.client_refund),
            (1_000_000, 0, 0)
        );

        // 7. Threshold == 0 full range, score == 1
        let r = compute_task_payout_v2(1_000_000_000, 1, 0, 1_000).unwrap();
        assert_eq!(
            (r.payment_amount, r.fee_amount, r.client_refund),
            (900, 100, 999_999_000)
        );

        // 8. Threshold == MAX_SCORE_V2 (score_range == 0 -> safe 0 payout, full refund, no div-by-zero)
        let r = compute_task_payout_v2(1_000_000, MAX_SCORE_V2, MAX_SCORE_V2, 1_000).unwrap();
        assert_eq!(
            (r.payment_amount, r.fee_amount, r.client_refund),
            (0, 0, 1_000_000)
        );

        // 9. Zero escrow & zero score
        let r = compute_task_payout_v2(0, 500_000, 200_000, 1_000).unwrap();
        assert_eq!((r.payment_amount, r.fee_amount, r.client_refund), (0, 0, 0));
        let r = compute_task_payout_v2(1_000_000, 0, 200_000, 1_000).unwrap();
        assert_eq!(
            (r.payment_amount, r.fee_amount, r.client_refund),
            (0, 0, 1_000_000)
        );

        // 10. u64::MAX escrow with 2500 bps fee does not overflow intermediate u128 arithmetic
        let max = compute_task_payout_v2(u64::MAX, 500_000, 0, MAX_PROTOCOL_FEE_BPS_V2).unwrap();
        assert_eq!(
            u128::from(max.payment_amount)
                .checked_add(u128::from(max.fee_amount))
                .unwrap()
                .checked_add(u128::from(max.client_refund))
                .unwrap(),
            u128::from(u64::MAX)
        );

        // 11. Out-of-bounds inputs fail closed
        assert!(compute_task_payout_v2(1_000_000, 1_000_001, 200_000, 1_000).is_none());
        assert!(compute_task_payout_v2(1_000_000, 500_000, 1_000_001, 1_000).is_none());
        assert!(compute_task_payout_v2(1_000_000, 500_000, 200_000, 2_501).is_none());
    }

    #[test]
    fn xleg_split_v2_matches_live_payoff_all_9_outcomes_and_zero_net_float_drift() {
        const ALL_OUTCOMES: [XOutcomeKind; 9] = [
            XOutcomeKind::HomogBothCorrect,
            XOutcomeKind::HomogP1Correct,
            XOutcomeKind::HomogP2Correct,
            XOutcomeKind::BothWrong,
            XOutcomeKind::HeteroP1Wins,
            XOutcomeKind::HeteroP2Wins,
            XOutcomeKind::TimeoutP1Wins,
            XOutcomeKind::TimeoutP2Wins,
            XOutcomeKind::TimeoutBothForfeit,
        ];

        // Exhaustive conservation check over all 9 outcomes x both seats x treasury split bounds x odd/large stakes.
        for stake in [1u64, 999, 1_000_001, 50_000_000, 10_000_000_000] {
            for tranche in [0u64, 1, 40_000_000] {
                for bps in [MIN_TREASURY_SPLIT_BPS_V2, 5_000, MAX_TREASURY_SPLIT_BPS_V2] {
                    for local_is_p1 in [true, false] {
                        for outcome in ALL_OUTCOMES {
                            let r =
                                compute_xleg_split_v2(stake, tranche, bps, local_is_p1, outcome)
                                    .unwrap();
                            let out = r
                                .to_player
                                .checked_add(r.to_treasury)
                                .unwrap()
                                .checked_add(r.to_prize)
                                .unwrap()
                                .checked_add(r.to_pool_reimburse)
                                .unwrap()
                                .checked_add(r.tranche_released)
                                .unwrap();
                            assert_eq!(out, stake.checked_add(tranche).unwrap());
                        }
                    }
                }
            }
        }

        // WinAll + LoseAll across both seats has 0-net float drift and 0 treasury cut across all splits.
        let stake = 50_000_000u64;
        let tranche = stake;
        for outcome in [
            XOutcomeKind::HeteroP1Wins,
            XOutcomeKind::HeteroP2Wins,
            XOutcomeKind::TimeoutP1Wins,
            XOutcomeKind::TimeoutP2Wins,
        ] {
            for bps in [MIN_TREASURY_SPLIT_BPS_V2, 5_000, MAX_TREASURY_SPLIT_BPS_V2] {
                let p1 = compute_xleg_split_v2(stake, tranche, bps, true, outcome).unwrap();
                let p2 = compute_xleg_split_v2(stake, tranche, bps, false, outcome).unwrap();
                let consumed = tranche
                    .checked_sub(p1.tranche_released)
                    .unwrap()
                    .checked_add(tranche.checked_sub(p2.tranche_released).unwrap())
                    .unwrap();
                let reimbursed = p1
                    .to_pool_reimburse
                    .checked_add(p2.to_pool_reimburse)
                    .unwrap();
                assert_eq!(reimbursed, consumed);
                assert_eq!(p1.to_treasury, 0);
                assert_eq!(p2.to_treasury, 0);
            }
        }

        // Odd-stake HalfBack puts rounding dust into forfeit -> treasury + prize (conserved).
        let half_back = compute_xleg_split_v2(
            1_000_001,
            7_000_000,
            5_000,
            true,
            XOutcomeKind::HomogP1Correct,
        )
        .unwrap();
        assert_eq!(half_back.to_player, 500_000);
        assert_eq!(half_back.to_treasury, 250_000);
        assert_eq!(half_back.to_prize, 250_001);
        assert_eq!(half_back.to_pool_reimburse, 0);
        assert_eq!(half_back.tranche_released, 7_000_000);

        // u64::MAX stake with tranche == 0 works via u128 intermediate, while stake + tranche > u64::MAX fails closed.
        let max_keep = compute_xleg_split_v2(
            u64::MAX,
            0,
            MAX_TREASURY_SPLIT_BPS_V2,
            true,
            XOutcomeKind::BothWrong,
        )
        .unwrap();
        assert_eq!(
            max_keep.to_treasury.checked_add(max_keep.to_prize).unwrap(),
            u64::MAX
        );
        assert!(
            compute_xleg_split_v2(u64::MAX, 1, 5_000, true, XOutcomeKind::HeteroP1Wins).is_none()
        );
        assert!(
            compute_xleg_split_v2(u64::MAX, 1, 5_000, true, XOutcomeKind::HomogBothCorrect)
                .is_none()
        );

        // Bad inputs fail closed: zero stake, split < 2000, split > 8000.
        assert!(compute_xleg_split_v2(0, 1, 5_000, true, XOutcomeKind::HomogBothCorrect).is_none());
        assert!(compute_xleg_split_v2(1, 1, 1_999, true, XOutcomeKind::HomogBothCorrect).is_none());
        assert!(compute_xleg_split_v2(1, 1, 8_001, true, XOutcomeKind::HomogBothCorrect).is_none());
    }

    #[test]
    fn mul_div_u64_rejects_zero_denom_and_u64_overflow() {
        assert_eq!(mul_div_u64(1, 1, 0), None);
        assert_eq!(mul_div_u64(u64::MAX, 1, 1), Some(u64::MAX));
        assert_eq!(mul_div_u64(u64::MAX, 2, 2), Some(u64::MAX));
        assert_eq!(mul_div_u64(u64::MAX, 2, 1), None);
        assert_eq!(mul_div_u64(u64::MAX, u64::MAX, 1), None);
    }
}

#[allow(unexpected_cfgs)]
mod kani_proofs {
    #[cfg(kani)]
    mod proofs {
        use super::super::*;

        #[kani::proof]
        fn verify_route_and_recoup_conservation() {
            let balance: u64 = kani::any();
            let rent_floor: u64 = kani::any();
            let advance_lamports: u64 = kani::any();
            let recouped_lamports: u64 = kani::any();
            if let Some(s) =
                compute_route_and_recoup(balance, rent_floor, advance_lamports, recouped_lamports)
            {
                let total = u128::from(s.to_backer)
                    .saturating_add(u128::from(s.to_recipient))
                    .saturating_add(u128::from(s.remaining_balance));
                assert!(total == u128::from(balance));
                assert!(s.new_recouped <= advance_lamports);
                if balance >= rent_floor {
                    assert!(s.remaining_balance == rent_floor);
                }
            }
        }

        #[kani::proof]
        fn verify_mark_default_conservation() {
            let balance: u64 = kani::any();
            let rent_floor: u64 = kani::any();
            let advance_lamports: u64 = kani::any();
            let recouped_lamports: u64 = kani::any();
            if let Some(s) =
                compute_mark_default(balance, rent_floor, advance_lamports, recouped_lamports)
            {
                assert!(advance_lamports > recouped_lamports);
                assert!(
                    balance.saturating_sub(rent_floor)
                        < advance_lamports.saturating_sub(recouped_lamports)
                );
                let total = u128::from(s.to_backer)
                    .saturating_add(u128::from(s.to_recipient))
                    .saturating_add(u128::from(s.remaining_balance));
                assert!(total == u128::from(balance));
                assert!(s.to_recipient == 0);
                assert!(s.new_recouped < advance_lamports);
            }
        }

        #[kani::proof]
        fn verify_task_payout_v1_conservation() {
            let escrow: u64 = kani::any();
            let score: u64 = kani::any();
            let threshold: u64 = kani::any();
            let max_score: u64 = kani::any();
            let fee_bps: u64 = kani::any();
            if let Some(s) = compute_task_payout(escrow, score, threshold, max_score, fee_bps) {
                assert!(max_score > 0 && score <= max_score && fee_bps <= MAX_PROTOCOL_FEE_BPS);
                let total = u128::from(s.payment_amount)
                    .saturating_add(u128::from(s.fee_amount))
                    .saturating_add(u128::from(s.client_refund));
                assert!(total == u128::from(escrow));
                if score < threshold {
                    assert!(
                        s.payment_amount == 0 && s.fee_amount == 0 && s.client_refund == escrow
                    );
                }
            }
        }

        #[kani::proof]
        fn verify_task_payout_v2_conservation() {
            let reward: u64 = kani::any();
            let score: u64 = kani::any();
            let threshold: u64 = kani::any();
            let fee_bps: u64 = kani::any();
            if let Some(s) = compute_task_payout_v2(reward, score, threshold, fee_bps) {
                assert!(
                    score <= MAX_SCORE_V2
                        && threshold <= MAX_SCORE_V2
                        && fee_bps <= MAX_PROTOCOL_FEE_BPS_V2
                );
                let total = u128::from(s.payment_amount)
                    .saturating_add(u128::from(s.fee_amount))
                    .saturating_add(u128::from(s.client_refund));
                assert!(total == u128::from(reward));
                if score < threshold || threshold == MAX_SCORE_V2 {
                    assert!(
                        s.payment_amount == 0 && s.fee_amount == 0 && s.client_refund == reward
                    );
                }
                if score == MAX_SCORE_V2 && threshold < MAX_SCORE_V2 {
                    assert!(s.client_refund == 0);
                }
            }
        }

        #[kani::proof]
        fn verify_xleg_split_v1_conservation() {
            let stake: u64 = kani::any();
            let tranche: u64 = kani::any();
            let fee_bps: u64 = kani::any();
            let seat_is_p1: bool = kani::any();
            let outcome_idx: u8 = kani::any();
            kani::assume(outcome_idx < 4);
            let outcome = match outcome_idx {
                0 => XOutcome::BothWin,
                1 => XOutcome::P1Wins,
                2 => XOutcome::P2Wins,
                _ => XOutcome::BothLose,
            };
            if let Some(s) = compute_xleg_split(stake, tranche, fee_bps, seat_is_p1, outcome) {
                assert!(fee_bps <= MAX_PROTOCOL_FEE_BPS);
                let total = u128::from(s.to_player)
                    .saturating_add(u128::from(s.to_fee))
                    .saturating_add(u128::from(s.to_prize))
                    .saturating_add(u128::from(s.to_pool_reimburse))
                    .saturating_add(u128::from(s.tranche_released));
                let expected = u128::from(stake).saturating_add(u128::from(tranche));
                assert!(total == expected);
            }
        }

        #[kani::proof]
        fn verify_xleg_split_v2_conservation() {
            let stake: u64 = kani::any();
            let tranche: u64 = kani::any();
            let treasury_split_bps: u64 = kani::any();
            let local_is_p1: bool = kani::any();
            let outcome_idx: u8 = kani::any();
            kani::assume(outcome_idx < 9);
            let outcome = match outcome_idx {
                0 => XOutcomeKind::HomogBothCorrect,
                1 => XOutcomeKind::HomogP1Correct,
                2 => XOutcomeKind::HomogP2Correct,
                3 => XOutcomeKind::BothWrong,
                4 => XOutcomeKind::HeteroP1Wins,
                5 => XOutcomeKind::HeteroP2Wins,
                6 => XOutcomeKind::TimeoutP1Wins,
                7 => XOutcomeKind::TimeoutP2Wins,
                _ => XOutcomeKind::TimeoutBothForfeit,
            };
            if let Some(s) =
                compute_xleg_split_v2(stake, tranche, treasury_split_bps, local_is_p1, outcome)
            {
                assert!(
                    stake > 0
                        && treasury_split_bps >= MIN_TREASURY_SPLIT_BPS_V2
                        && treasury_split_bps <= MAX_TREASURY_SPLIT_BPS_V2
                );
                let total = u128::from(s.to_player)
                    .saturating_add(u128::from(s.to_treasury))
                    .saturating_add(u128::from(s.to_prize))
                    .saturating_add(u128::from(s.to_pool_reimburse))
                    .saturating_add(u128::from(s.tranche_released));
                let expected = u128::from(stake).saturating_add(u128::from(tranche));
                assert!(total == expected);
                let is_lose_all = matches!(
                    (outcome, local_is_p1),
                    (
                        XOutcomeKind::HeteroP1Wins | XOutcomeKind::TimeoutP1Wins,
                        false
                    ) | (
                        XOutcomeKind::HeteroP2Wins | XOutcomeKind::TimeoutP2Wins,
                        true
                    )
                );
                if is_lose_all {
                    assert!(
                        s.to_player == 0
                            && s.to_treasury == 0
                            && s.to_prize == 0
                            && s.to_pool_reimburse == stake
                            && s.tranche_released == tranche
                    );
                }
            }
        }
    }
}
