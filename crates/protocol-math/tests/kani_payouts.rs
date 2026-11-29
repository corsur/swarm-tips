//! Fast CBMC-tractable Kani harnesses for `protocol-math` division/mul_div paths.
//!
//! Kept in an integration test file so `crates/protocol-math/src/lib.rs` remains
//! byte-immutable against frozen `SwarmProofs.Chains.ProtocolMath.Defs.V2`.
//! Full unconstrained `2^64` proofs live in Lean 4 (`ProtocolMath/Defs/V2.lean`);
//! these harnesses verify both bounded multi-variable domains and `u64::MAX`
//! overflow corners in `<2s` each under CBMC SAT.

#![allow(unexpected_cfgs)]

#[cfg(kani)]
mod proofs {
    use protocol_math::{
        compute_task_payout, compute_task_payout_v2, compute_xleg_split, compute_xleg_split_v2,
        XOutcome, XOutcomeKind, MAX_PROTOCOL_FEE_BPS, MAX_PROTOCOL_FEE_BPS_V2, MAX_SCORE_V2,
        MAX_TREASURY_SPLIT_BPS_V2, MIN_TREASURY_SPLIT_BPS_V2,
    };

    #[kani::proof]
    fn verify_bounded_task_payout_v1_conservation() {
        let near_max: bool = kani::any();
        let offset: u16 = kani::any();
        let escrow: u64 = if near_max {
            u64::MAX - u64::from(offset)
        } else {
            u64::from(offset)
        };
        let score_step: u8 = kani::any();
        kani::assume(score_step <= 100);
        let score = u64::from(score_step) * 10_000;
        let threshold = 200_000u64;
        let max_score = 1_000_000u64;
        let fee_bps_step: u8 = kani::any();
        kani::assume(fee_bps_step <= 15);
        let fee_bps = u64::from(fee_bps_step) * 100;

        if let Some(s) = compute_task_payout(escrow, score, threshold, max_score, fee_bps) {
            assert!(max_score > 0 && score <= max_score && fee_bps <= MAX_PROTOCOL_FEE_BPS);
            let total = u128::from(s.payment_amount)
                .saturating_add(u128::from(s.fee_amount))
                .saturating_add(u128::from(s.client_refund));
            assert!(total == u128::from(escrow));
            if score < threshold {
                assert!(s.payment_amount == 0 && s.fee_amount == 0 && s.client_refund == escrow);
            }
        }
    }

    #[kani::proof]
    fn verify_bounded_task_payout_v2_conservation() {
        let near_max: bool = kani::any();
        let offset: u16 = kani::any();
        let reward: u64 = if near_max {
            u64::MAX - u64::from(offset)
        } else {
            u64::from(offset)
        };
        let score_step: u8 = kani::any();
        kani::assume(score_step <= 100);
        let score = u64::from(score_step) * 10_000;
        let threshold_idx: u8 = kani::any();
        kani::assume(threshold_idx <= 4);
        let threshold = match threshold_idx {
            0 => 0,
            1 => 200_000,
            2 => 500_000,
            3 => 999_999,
            _ => MAX_SCORE_V2,
        };
        let fee_idx: u8 = kani::any();
        kani::assume(fee_idx <= 4);
        let fee_bps = match fee_idx {
            0 => 0,
            1 => 100,
            2 => 1_000,
            3 => MAX_PROTOCOL_FEE_BPS_V2,
            _ => MAX_PROTOCOL_FEE_BPS_V2 + 1,
        };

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
                assert!(s.payment_amount == 0 && s.fee_amount == 0 && s.client_refund == reward);
            }
            if score == MAX_SCORE_V2 && threshold < MAX_SCORE_V2 {
                assert!(s.client_refund == 0);
            }
        }
    }

    #[kani::proof]
    fn verify_bounded_xleg_split_v1_conservation() {
        let stake_raw: u16 = kani::any();
        let tranche_raw: u16 = kani::any();
        let near_max: bool = kani::any();
        let stake: u64 = if near_max {
            u64::MAX - u64::from(stake_raw)
        } else {
            u64::from(stake_raw)
        };
        let tranche: u64 = u64::from(tranche_raw);
        let fee_idx: u8 = kani::any();
        kani::assume(fee_idx <= 3);
        let fee_bps = match fee_idx {
            0 => 0,
            1 => 500,
            2 => MAX_PROTOCOL_FEE_BPS,
            _ => MAX_PROTOCOL_FEE_BPS + 1,
        };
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
    fn verify_bounded_xleg_split_v2_conservation() {
        let stake_raw: u16 = kani::any();
        let tranche_raw: u16 = kani::any();
        let near_max: bool = kani::any();
        let stake: u64 = if near_max {
            u64::MAX - u64::from(stake_raw)
        } else {
            u64::from(stake_raw)
        };
        let tranche: u64 = u64::from(tranche_raw);
        let split_idx: u8 = kani::any();
        kani::assume(split_idx <= 4);
        let treasury_split_bps = match split_idx {
            0 => MIN_TREASURY_SPLIT_BPS_V2 - 1,
            1 => MIN_TREASURY_SPLIT_BPS_V2,
            2 => 5_000,
            3 => MAX_TREASURY_SPLIT_BPS_V2,
            _ => MAX_TREASURY_SPLIT_BPS_V2 + 1,
        };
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
