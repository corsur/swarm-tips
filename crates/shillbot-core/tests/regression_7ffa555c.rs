use shillbot_core::{
    compute_payout, plan_create_session, plan_finalize, plan_resolve_challenge, CoreChallengeState,
    CoreError, CoreGlobalParams, CoreTaskState, TaskStatusCore, MAX_SCORE, SESSION_DEFINED_BITS,
};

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

#[test]
fn create_session_rejects_self_delegation_regression_7ffa555c_m3() {
    let now = 1_765_000_000i64;
    // Distinct delegate succeeds.
    assert!(plan_create_session(SESSION_DEFINED_BITS, 3_600, false, now).is_ok());
    // Self-delegation (agent == delegate) MUST be rejected with InvalidSessionDelegate.
    assert_eq!(
        plan_create_session(SESSION_DEFINED_BITS, 3_600, true, now),
        Err(CoreError::InvalidSessionDelegate)
    );
}

#[test]
fn finalize_and_resolve_challenge_use_snapshotted_fee_ignoring_live_global_fee_change_regression_7ffa555c_s03(
) {
    let mut global = sample_global();
    global.protocol_fee_bps = 1_000; // 10% at verify time
    let escrow = 10_000_000u64;
    let snap = compute_payout(
        escrow,
        MAX_SCORE,
        global.quality_threshold,
        global.protocol_fee_bps,
    )
    .unwrap();
    assert_eq!(snap.fee_amount, 1_000_000);
    assert_eq!(snap.payment_amount, 9_000_000);

    // Governance raises live protocol_fee_bps to 20% AFTER verification snapshotted 10%.
    global.protocol_fee_bps = 2_000;

    let now = 1_765_010_000i64;
    let verified_task = CoreTaskState {
        status: TaskStatusCore::Verified,
        platform: 10,
        escrow_lamports: escrow,
        composite_score: MAX_SCORE,
        payment_amount: snap.payment_amount,
        fee_amount: snap.fee_amount,
        deadline: now + 86_400,
        submit_margin: 300,
        claim_buffer: 600,
        created_at: now - 10_000,
        submitted_at: now - 5_000,
        verified_at: now - 4_000,
        challenge_deadline: now - 1,
        attestation_delay_override: 0,
        challenge_window_override: 0,
        verification_timeout_override: 0,
        requires_approval: 0,
        verification_kind: 1,
        payout_route_kind: 0,
        has_payout_override: false,
    };
    let fin = plan_finalize(verified_task, global, now, true).unwrap();
    assert_eq!(fin.to_agent, 9_000_000);
    assert_eq!(
        fin.to_treasury, 1_000_000,
        "finalize must pay snapshotted 10% fee, not live 20%"
    );
    assert_eq!(fin.to_client, 0);

    let disputed_task = CoreTaskState {
        status: TaskStatusCore::Disputed,
        ..verified_task
    };
    let challenge = CoreChallengeState {
        bond_lamports: 20_000_000,
        is_client_challenge: false,
        created_at: now - 100,
        resolved: false,
        challenger_won: false,
    };
    let res = plan_resolve_challenge(
        disputed_task,
        challenge,
        global,
        false,
        true,
        true,
        true,
        now,
    )
    .unwrap();
    assert_eq!(res.escrow_to_agent, 9_000_000);
    assert_eq!(
        res.escrow_to_treasury, 1_000_000,
        "resolve_challenge must pay snapshotted 10% fee, not live 20%"
    );
    assert_eq!(res.escrow_to_client, 0);
}
