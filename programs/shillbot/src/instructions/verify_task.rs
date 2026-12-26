use anchor_lang::prelude::*;

use crate::errors::ShillbotError;
use crate::events::{TaskReopened, TaskVerified};
use crate::scoring::compute_payment;
use crate::state::{GlobalState, Task, TaskState};

/// Co-signed oracle verification records `composite_score` and computes payment.
///
/// Legacy Switchboard pull-feed parsing has been retired: `switchboard_feed`
/// MUST be an active signer matching `GlobalState.oracle_authority` or
/// `GlobalState.authority`.
///
/// For `PlatformType::OnChainAction` (`11`), scores must be binary (`0` or
/// `MAX_SCORE`), and a `0` score while the task is still claimable
/// (`now + claim_buffer < deadline`) reopens the task in-place to `TaskState::Open`
/// (emitting `TaskReopened` rather than `TaskVerified`) so a failed proof never
/// burns the client's campaign slot or misleads terminal-event indexers.
pub fn verify_task(
    ctx: Context<VerifyTask>,
    composite_score: u64,
    verification_hash: [u8; 32],
) -> Result<()> {
    let clock = Clock::get()?;
    let task = &ctx.accounts.task;
    let global = &ctx.accounts.global_state;
    // Checks + reopen/payout/state plan via `shillbot-core`.
    let oracle_authorized_and_signed =
        is_authorized_oracle_pubkey(global, &ctx.accounts.switchboard_feed.key())
            && ctx.accounts.switchboard_feed.is_signer;
    let arms_length_violation =
        is_arms_length_violation(task, global, &ctx.accounts.switchboard_feed.key());
    let plan = shillbot_core::plan_verify_oracle(
        task.to_core_state(),
        global.to_core_params(),
        composite_score,
        verification_hash != [0u8; 32],
        oracle_authorized_and_signed,
        arms_length_violation,
        clock.unix_timestamp,
    )
    .map_err(|err| error!(ShillbotError::from(err)))?;

    if plan.reopened {
        let prev_agent = ctx.accounts.task.agent;
        // F1-7: Enforce per-agent reopen strike cooldown identically to
        // `verify_task_attested` (remaining_accounts[0] = canonical AgentState PDA).
        crate::instructions::verify_task_attested::apply_reopen_agent_strike(
            ctx.remaining_accounts,
            ctx.program_id,
            &prev_agent,
            clock.unix_timestamp,
        )?;
        // Effects: reset per-submission state and reopen task in-place
        reopen_task_in_place(&mut ctx.accounts.task);
        // Interactions: none
        emit!(TaskReopened {
            task_id: ctx.accounts.task.task_id,
            prev_agent,
            verification_hash,
        });
        return Ok(());
    }

    // Cross-check payment + fee via `scoring::compute_payment` (`protocol-math` parity).
    let (payment_amount, fee_amount) = compute_payment_amounts(task, global, composite_score)?;
    require!(
        payment_amount == plan.payment_amount && fee_amount == plan.fee_amount,
        ShillbotError::ArithmeticOverflow
    );
    commit_verify_plan(&mut ctx.accounts.task, verification_hash, plan)?;
    // Interactions: none
    emit!(TaskVerified {
        task_id: ctx.accounts.task.task_id,
        composite_score,
        payment_amount,
        fee_amount,
        verification_hash,
    });
    Ok(())
}

/// Gate kind-0 `OnChainAction` (`platform == 11`) `verify_task` strictly to
/// devnet (`GlobalState.devnet_enabled`), matching `create_task.rs`. Standard
/// `platform < 10` (`verification_kind == 0`) social/referral/website/gameplay
/// tasks use oracle-co-signed `verify_task` on both devnet and mainnet.
#[cfg(test)]
pub(crate) fn validate_devnet_gate(task: &Task, global: &GlobalState) -> Result<()> {
    if task.platform == shared::PlatformType::OnChainAction.discriminant() {
        require!(global.devnet_enabled, ShillbotError::DevnetOnly);
    }
    Ok(())
}

/// Pure check phase — required state, score bounds, non-zero hash.
#[cfg(test)]
fn validate_verify_inputs(
    task: &Task,
    composite_score: u64,
    verification_hash: [u8; 32],
) -> Result<()> {
    let required_state = if task.requires_approval == 1 {
        TaskState::Approved
    } else {
        TaskState::Submitted
    };
    require!(
        task.state == required_state,
        ShillbotError::InvalidTaskState
    );
    // Mutual exclusion with `verify_task_attested`: `verify_task`
    // only admits kind 0 (OracleMetrics) tasks.
    require!(
        task.verification_kind == 0,
        ShillbotError::VerificationKindMismatch
    );
    require!(
        composite_score <= shared::MAX_SCORE,
        ShillbotError::ScoreOutOfBounds
    );
    if task.platform == shared::PlatformType::OnChainAction.discriminant() {
        require!(
            composite_score == 0 || composite_score == shared::MAX_SCORE,
            ShillbotError::AttestedScoreNotBinary
        );
    }
    require!(
        verification_hash != [0u8; 32],
        ShillbotError::InvalidVerificationHash
    );
    Ok(())
}

/// Returns `true` when an `OnChainAction` or unapproved (`requires_approval == 0`)
/// `LeanProof` submission scored `0` and still has enough time before `deadline`
/// (`now + claim_buffer < deadline`) for another agent to settle a valid proof.
#[cfg(test)]
pub(crate) fn should_reopen_onchain_action(task: &Task, composite_score: u64, now: i64) -> bool {
    shillbot_core::should_reopen_on_zero_score(task.to_core_state(), composite_score, now)
}

/// Reset all per-claimant/per-submission fields on `Task` back to `TaskState::Open`
/// while preserving escrow, immutable `content_hash`, deadlines, and overrides.
pub(crate) fn reopen_task_in_place(task: &mut Task) {
    task.state = TaskState::Open;
    task.agent = Pubkey::default();
    task.payout_to = Pubkey::default();
    task.payout_route_kind = crate::state::PAYOUT_ROUTE_UNSET_OR_LEGACY;
    task.content_id_hash = [0u8; 32];
    task.submitted_at = 0;
    task.verified_at = 0;
    task.challenge_deadline = 0;
    task.composite_score = 0;
    task.payment_amount = 0;
    task.fee_amount = 0;
    task.verification_hash = [0u8; 32];
}

/// Pure effect phase — write verification fields and the Verified
/// transition. Resolves the per-task `challenge_window` override.
/// Shared with `verify_task_attested` so both verify entries pin
/// payment/fee and arm the challenge window identically.
/// Pure effect phase — commit `shillbot-core` `VerifyPlan` fields and the Verified
/// transition. Shared with `verify_task_attested` so both verify entries pin
/// payment/fee and arm the challenge window identically.
pub(crate) fn commit_verify_plan(
    task: &mut Task,
    verification_hash: [u8; 32],
    plan: shillbot_core::VerifyPlan,
) -> Result<()> {
    task.composite_score = plan.next_task.composite_score;
    task.payment_amount = plan.payment_amount;
    task.fee_amount = plan.fee_amount;
    task.verified_at = plan.next_task.verified_at;
    task.verification_hash = verification_hash;
    task.challenge_deadline = plan.next_task.challenge_deadline;
    task.state = TaskState::from_core(plan.next_task.status)?;
    Ok(())
}

fn is_authorized_oracle_pubkey(global: &GlobalState, key: &Pubkey) -> bool {
    *key != Pubkey::default() && (*key == global.oracle_authority || *key == global.authority)
}

/// L-02: Arms-length verification guard shared by `verify_task` and
/// `verify_task_attested`. Blocks any self-dealing or cross-role verification
/// where `task.agent` or an explicit `task.payout_to` matches the signing
/// verifier, `global.authority`, or `global.oracle_authority`.
pub(crate) fn is_arms_length_violation(
    task: &Task,
    global: &GlobalState,
    verifier: &Pubkey,
) -> bool {
    let agent_conflict = task.agent == *verifier
        || task.agent == global.authority
        || task.agent == global.oracle_authority;
    let payout_conflict = task.payout_to != Pubkey::default()
        && (task.payout_to == *verifier
            || task.payout_to == global.authority
            || task.payout_to == global.oracle_authority);
    agent_conflict || payout_conflict
}

/// Compute (payment_amount, fee_amount) for the verification using the
/// current GlobalState protocol_fee_bps and quality_threshold.
fn compute_payment_amounts(
    task: &Task,
    global: &GlobalState,
    composite_score: u64,
) -> Result<(u64, u64)> {
    compute_payment(
        composite_score,
        global.quality_threshold,
        task.escrow_lamports,
        global.protocol_fee_bps,
    )
}

#[derive(Accounts)]
pub struct VerifyTask<'info> {
    #[account(
        mut,
        seeds = [
            b"task",
            task.task_id.to_le_bytes().as_ref(),
            task.client.as_ref(),
        ],
        bump = task.bump,
    )]
    pub task: Account<'info, Task>,
    #[account(
        seeds = [b"shillbot_global"],
        bump = global_state.bump,
    )]
    pub global_state: Account<'info, GlobalState>,
    /// Required oracle signer (`GlobalState.oracle_authority` or `GlobalState.authority`).
    /// Field name retained as `switchboard_feed` for Anchor IDL backwards compatibility.
    pub switchboard_feed: Signer<'info>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Regression guard for the 2026-05-01 → 2026-05-08 const-lockdown
    /// round-trip: the `SWITCHBOARD_FEED` compile-time const is fully
    /// retired. The 2026-05-01 lockdown shipped a placeholder pubkey
    /// (`11111…112`) without filling in a real value, blocking every
    /// `verify_task` call on every network until the revert. This test
    /// fails-loudly if the const is reintroduced.
    #[test]
    fn switchboard_feed_const_is_not_referenced() {
        let src = include_str!("verify_task.rs");
        // Search only the non-test portion of the file.
        let cutoff = src
            .find("#[cfg(test)]")
            .expect("test module marker should exist");
        let production = &src[..cutoff];
        assert!(
            !production.contains("crate::constants::SWITCHBOARD_FEED"),
            "verify_task.rs must not reference crate::constants::SWITCHBOARD_FEED \
             (const retired 2026-05-08; per-network feed pubkey lives in \
             GlobalState.switchboard_feed). Re-introducing the const is the \
             same trap that shipped the placeholder bug."
        );
        assert!(
            !production.contains("PullFeedAccountData"),
            "verify_task.rs must not reference PullFeedAccountData after Switchboard retirement"
        );
    }

    #[test]
    fn authorized_oracle_pubkey_recognizes_oracle_authority_and_authority() {
        let authority = Pubkey::new_unique();
        let oracle_authority = Pubkey::new_unique();
        let feed = Pubkey::new_unique();
        let stranger = Pubkey::new_unique();
        let global = GlobalState {
            task_counter: 0,
            authority,
            treasury: Pubkey::new_unique(),
            protocol_fee_bps: 100,
            quality_threshold: 200_000,
            challenge_window_seconds: 86_400,
            verification_timeout_seconds: 604_800,
            attestation_delay_seconds: 300,
            staleness_window_seconds: 604_800,
            max_concurrent_claims: 5,
            challenge_bond_multiplier_bps: 2,
            bond_slash_treasury_bps: 5_000,
            oracle_authority,
            paused: false,
            paused_platforms: 0,
            switchboard_feed: feed,
            min_escrow_lamports: 0,
            rate_limit_window_seconds: 0,
            max_tasks_per_rate_window: 0,
            dispute_resolution_window_seconds: 0,
            devnet_enabled: false,
            _reserved: [0; 3],
            bump: 255,
        };
        let social_task = Task {
            task_id: 1,
            client: Pubkey::new_unique(),
            agent: Pubkey::new_unique(),
            state: TaskState::Submitted,
            platform: shared::PlatformType::Referral.discriminant(),
            escrow_lamports: 15_000_000,
            content_hash: [0; 32],
            content_id_hash: [0; 32],
            task_nonce: [0; 16],
            composite_score: 0,
            payment_amount: 0,
            fee_amount: 0,
            deadline: 100_000,
            submit_margin: 3_600,
            claim_buffer: 14_400,
            created_at: 1_000,
            submitted_at: 2_000,
            verified_at: 0,
            challenge_deadline: 0,
            attestation_delay_override: 0,
            challenge_window_override: 0,
            verification_timeout_override: 0,
            verification_hash: [0; 32],
            requires_approval: 0,
            verification_kind: 0,
            payout_route_kind: 0,
            _reserved: [0; 17],
            bump: 254,
            payout_to: Pubkey::default(),
        };
        let mut onchain_action_task = social_task.clone();
        onchain_action_task.platform = shared::PlatformType::OnChainAction.discriminant();

        assert!(validate_devnet_gate(&social_task, &global).is_ok());
        assert!(validate_devnet_gate(&onchain_action_task, &global).is_err());
        let mut devnet_global = global.clone();
        devnet_global.devnet_enabled = true;
        assert!(validate_devnet_gate(&onchain_action_task, &devnet_global).is_ok());
        assert!(is_authorized_oracle_pubkey(&global, &oracle_authority));
        assert!(is_authorized_oracle_pubkey(&global, &authority));
        assert!(!is_authorized_oracle_pubkey(&global, &feed));
        assert!(!is_authorized_oracle_pubkey(&global, &stranger));
        assert!(!is_authorized_oracle_pubkey(&global, &Pubkey::default()));
    }

    #[test]
    fn onchain_action_score_zero_reopens_cleanly_and_resets_payout_route() {
        let client = Pubkey::new_unique();
        let mut task = Task {
            task_id: 77,
            client,
            agent: Pubkey::new_unique(),
            state: TaskState::Submitted,
            platform: shared::PlatformType::OnChainAction.discriminant(),
            escrow_lamports: 5_000_000,
            content_hash: [0xAB; 32],
            content_id_hash: [0xCD; 32],
            task_nonce: [0x11; 16],
            composite_score: 0,
            payment_amount: 0,
            fee_amount: 0,
            deadline: 100_000,
            submit_margin: 3_600,
            claim_buffer: 14_400,
            created_at: 1_000,
            submitted_at: 2_000,
            verified_at: 0,
            challenge_deadline: 0,
            attestation_delay_override: 60,
            challenge_window_override: 900,
            verification_timeout_override: 0,
            verification_hash: [0; 32],
            requires_approval: 0,
            verification_kind: 0,
            payout_route_kind: crate::state::PAYOUT_ROUTE_SYSTEM_WALLET,
            _reserved: [0; 17],
            bump: 250,
            payout_to: Pubkey::new_unique(),
        };

        assert!(should_reopen_onchain_action(&task, 0, 50_000));
        assert!(!should_reopen_onchain_action(&task, 0, 90_000));
        assert!(!should_reopen_onchain_action(
            &task,
            shared::MAX_SCORE,
            50_000
        ));
        assert!(validate_verify_inputs(&task, 500_000, [1u8; 32]).is_err());

        reopen_task_in_place(&mut task);
        assert_eq!(task.state, TaskState::Open);
        assert_eq!(task.agent, Pubkey::default());
        assert_eq!(task.payout_to, Pubkey::default());
        assert_eq!(
            task.payout_route_kind,
            crate::state::PAYOUT_ROUTE_UNSET_OR_LEGACY
        );
        assert_eq!(task.content_id_hash, [0u8; 32]);
        assert_eq!(task.submitted_at, 0);
        assert_eq!(task.escrow_lamports, 5_000_000);
        assert_eq!(task.content_hash, [0xAB; 32]);
    }

    #[test]
    fn f1_7_verify_task_reopen_enforces_agent_strike() {
        let src = include_str!("verify_task.rs");
        let cutoff = src
            .find("#[cfg(test)]")
            .expect("test module marker should exist");
        let production = &src[..cutoff];
        assert!(
            production.contains("apply_reopen_agent_strike("),
            "verify_task must invoke apply_reopen_agent_strike on score-0 reopen (F1-7)"
        );

        let program_id = crate::ID;
        let agent = Pubkey::new_unique();
        let (agent_pda, bump) =
            Pubkey::find_program_address(&[b"agent_state", agent.as_ref()], &program_id);
        let state = crate::state::AgentState {
            agent,
            claimed_count: 1,
            total_completed: 0,
            total_earned: 0,
            total_score_sum: 0,
            total_tasks_claimed: 1,
            total_challenges_lost: 0,
            last_strike_at: 0,
            bump,
        };
        let mut raw = vec![0u8; crate::state::AgentState::SPACE];
        state.try_serialize(&mut &mut raw[..]).unwrap();

        // Missing AgentState remaining_account is rejected.
        assert_eq!(
            crate::instructions::verify_task_attested::apply_reopen_agent_strike(
                &[],
                &program_id,
                &agent,
                50_000,
            )
            .unwrap_err(),
            ShillbotError::MissingAgentState.into()
        );

        // Canonical writable AgentState PDA records last_strike_at while preserving claimed_count.
        let mut lamports = 1_000_000u64;
        {
            let info = AccountInfo::new(
                &agent_pda,
                false,
                true,
                &mut lamports,
                &mut raw,
                &program_id,
                false,
                0,
            );
            assert!(
                crate::instructions::verify_task_attested::apply_reopen_agent_strike(
                    std::slice::from_ref(&info),
                    &program_id,
                    &agent,
                    50_000,
                )
                .is_ok()
            );
        }
        let updated = crate::state::AgentState::try_deserialize(&mut &raw[..]).unwrap();
        assert_eq!(updated.last_strike_at, 50_000);
        assert_eq!(updated.claimed_count, 1);
    }

    #[test]
    fn chain8_verify_task_rejects_oracle_or_authority_matching_task_agent() {
        let authority = Pubkey::new_unique();
        let oracle_authority = Pubkey::new_unique();
        let global = GlobalState {
            task_counter: 1,
            authority,
            treasury: Pubkey::new_unique(),
            protocol_fee_bps: 100,
            quality_threshold: 200_000,
            challenge_window_seconds: 86_400,
            verification_timeout_seconds: 604_800,
            attestation_delay_seconds: 300,
            staleness_window_seconds: 604_800,
            max_concurrent_claims: 5,
            challenge_bond_multiplier_bps: 2,
            bond_slash_treasury_bps: 5_000,
            oracle_authority,
            paused: false,
            paused_platforms: 0,
            switchboard_feed: Pubkey::new_unique(),
            min_escrow_lamports: 0,
            rate_limit_window_seconds: 3_600,
            max_tasks_per_rate_window: 100,
            dispute_resolution_window_seconds: 86_400,
            devnet_enabled: false,
            _reserved: [0; 3],
            bump: 255,
        };
        let make_task = |agent: Pubkey| Task {
            task_id: 7,
            client: Pubkey::new_unique(),
            agent,
            state: TaskState::Submitted,
            platform: shared::PlatformType::Referral.discriminant(),
            escrow_lamports: 15_000_000,
            content_hash: [0x11; 32],
            content_id_hash: [0x22; 32],
            task_nonce: [0x33; 16],
            composite_score: 0,
            payment_amount: 0,
            fee_amount: 0,
            deadline: 100_000,
            submit_margin: 3_600,
            claim_buffer: 14_400,
            created_at: 1_000,
            submitted_at: 2_000,
            verified_at: 0,
            challenge_deadline: 0,
            attestation_delay_override: 0,
            challenge_window_override: 0,
            verification_timeout_override: 0,
            verification_hash: [0; 32],
            requires_approval: 0,
            verification_kind: 0,
            payout_route_kind: crate::state::PAYOUT_ROUTE_UNSET_OR_LEGACY,
            _reserved: [0; 17],
            bump: 254,
            payout_to: Pubkey::default(),
        };

        // Oracle signing a task where oracle_authority == task.agent -> ArmsLengthViolation.
        let task_self_oracle = make_task(oracle_authority);
        assert!(is_authorized_oracle_pubkey(&global, &oracle_authority));
        let err = shillbot_core::plan_verify_oracle(
            task_self_oracle.to_core_state(),
            global.to_core_params(),
            800_000,
            true,
            true,
            is_arms_length_violation(&task_self_oracle, &global, &oracle_authority),
            2_500,
        )
        .unwrap_err();
        assert_eq!(err, shillbot_core::CoreError::ArmsLengthViolation);
        assert!(matches!(
            ShillbotError::from(err),
            ShillbotError::ArmsLengthViolation
        ));

        // L-02 cross-role: authority signing a task where task.agent == oracle_authority -> ArmsLengthViolation.
        let err_cross_auth = shillbot_core::plan_verify_oracle(
            task_self_oracle.to_core_state(),
            global.to_core_params(),
            800_000,
            true,
            true,
            is_arms_length_violation(&task_self_oracle, &global, &authority),
            2_500,
        )
        .unwrap_err();
        assert_eq!(
            err_cross_auth,
            shillbot_core::CoreError::ArmsLengthViolation
        );

        // Authority signing a task where authority == task.agent -> ArmsLengthViolation.
        let task_self_auth = make_task(authority);
        assert!(is_authorized_oracle_pubkey(&global, &authority));
        let err = shillbot_core::plan_verify_oracle(
            task_self_auth.to_core_state(),
            global.to_core_params(),
            800_000,
            true,
            true,
            is_arms_length_violation(&task_self_auth, &global, &authority),
            2_500,
        )
        .unwrap_err();
        assert_eq!(err, shillbot_core::CoreError::ArmsLengthViolation);
        assert!(matches!(
            ShillbotError::from(err),
            ShillbotError::ArmsLengthViolation
        ));

        // L-02 cross-role: oracle_authority signing a task where task.agent == authority -> ArmsLengthViolation.
        let err_cross_oracle = shillbot_core::plan_verify_oracle(
            task_self_auth.to_core_state(),
            global.to_core_params(),
            800_000,
            true,
            true,
            is_arms_length_violation(&task_self_auth, &global, &oracle_authority),
            2_500,
        )
        .unwrap_err();
        assert_eq!(
            err_cross_oracle,
            shillbot_core::CoreError::ArmsLengthViolation
        );

        // L-02 payout_to redirect: distinct agent routing payout_to to authority or oracle_authority -> ArmsLengthViolation.
        let honest_agent = Pubkey::new_unique();
        let mut task_payout_auth = make_task(honest_agent);
        task_payout_auth.payout_to = authority;
        assert_eq!(
            shillbot_core::plan_verify_oracle(
                task_payout_auth.to_core_state(),
                global.to_core_params(),
                800_000,
                true,
                true,
                is_arms_length_violation(&task_payout_auth, &global, &oracle_authority),
                2_500,
            )
            .unwrap_err(),
            shillbot_core::CoreError::ArmsLengthViolation
        );

        let mut task_payout_oracle = make_task(honest_agent);
        task_payout_oracle.payout_to = oracle_authority;
        assert_eq!(
            shillbot_core::plan_verify_oracle(
                task_payout_oracle.to_core_state(),
                global.to_core_params(),
                800_000,
                true,
                true,
                is_arms_length_violation(&task_payout_oracle, &global, &authority),
                2_500,
            )
            .unwrap_err(),
            shillbot_core::CoreError::ArmsLengthViolation
        );

        // Distinct honest agent (default payout_to or distinct payout_to) passes.
        let mut task_honest = make_task(honest_agent);
        assert!(shillbot_core::plan_verify_oracle(
            task_honest.to_core_state(),
            global.to_core_params(),
            800_000,
            true,
            true,
            is_arms_length_violation(&task_honest, &global, &oracle_authority),
            2_500,
        )
        .is_ok());
        task_honest.payout_to = Pubkey::new_unique();
        assert!(shillbot_core::plan_verify_oracle(
            task_honest.to_core_state(),
            global.to_core_params(),
            800_000,
            true,
            true,
            is_arms_length_violation(&task_honest, &global, &oracle_authority),
            2_500,
        )
        .is_ok());
    }
}
