use anchor_lang::prelude::*;

use crate::errors::ShillbotError;
use crate::events::{TaskReopened, TaskVerified};
use crate::instructions::verify_task::{
    commit_verify_plan, is_arms_length_violation, reopen_task_in_place,
};
use crate::scoring::compute_payment;
use crate::state::{AgentState, GlobalState, Task};

/// Attester-signed verification for `verification_kind = 1`
/// (DeterministicAttested) tasks — the deterministic-check path where an
/// allow-listed attester service (e.g. the pinned-Lean proof checker or
/// OnChainAction attester) re-runs the check and its transaction signature
/// releases payment.
///
/// Trust model vs `verify_task`: the Switchboard path is permissionless and
/// trusts the feed pubkey; THIS path requires the (rotatable)
/// `GlobalState.oracle_authority` as a transaction `Signer` — the first
/// instruction to enforce that field. `verification_hash` is the
/// `chain-core::verify_schema::AttestationCert` digest, binding
/// chain/program/task/statement/policy/artifact/score for the audit trail.
///
/// When `score == 0` on an `OnChainAction` task that is still claimable
/// (`now + claim_buffer < deadline`), the task reopens in-place without
/// changing the 3-account `VerifyTaskAttested` ABI: the caller MUST pass the
/// writable `AgentState` PDA (`[b"agent_state", task.agent.as_ref()]`) as
/// `ctx.remaining_accounts[0]`, recording `last_strike_at = now` for the 60s
/// strike cooldown (without re-decrementing `claimed_count`, which `submit_work`
/// already decremented).
pub fn verify_task_attested(
    ctx: Context<VerifyTaskAttested>,
    score: u64,
    verification_hash: [u8; 32],
) -> Result<()> {
    let clock = Clock::get()?;
    let task = &ctx.accounts.task;
    let global = &ctx.accounts.global_state;
    // Checks + reopen/payout/state plan via `shillbot-core`.
    let plan = shillbot_core::plan_verify_attested(
        task.to_core_state(),
        global.to_core_params(),
        score,
        verification_hash != [0u8; 32],
        ctx.accounts.attester.key() == global.oracle_authority,
        is_arms_length_violation(task, global, &ctx.accounts.attester.key()),
        clock.unix_timestamp,
    )
    .map_err(|err| error!(ShillbotError::from(err)))?;

    if plan.reopened {
        let prev_agent = task.agent;
        apply_reopen_agent_strike(
            ctx.remaining_accounts,
            ctx.program_id,
            &prev_agent,
            clock.unix_timestamp,
        )?;
        reopen_task_in_place(&mut ctx.accounts.task);
        emit!(TaskReopened {
            task_id: ctx.accounts.task.task_id,
            prev_agent,
            verification_hash,
        });
        return Ok(());
    }

    // Cross-check payment + fee via `scoring::compute_payment` (`protocol-math` parity).
    let (payment_amount, fee_amount) = compute_payment(
        score,
        global.quality_threshold,
        task.escrow_lamports,
        global.protocol_fee_bps,
    )?;
    require!(
        payment_amount == plan.payment_amount && fee_amount == plan.fee_amount,
        ShillbotError::ArithmeticOverflow
    );
    commit_verify_plan(&mut ctx.accounts.task, verification_hash, plan)?;
    // Interactions: none
    emit!(TaskVerified {
        task_id: ctx.accounts.task.task_id,
        composite_score: score,
        payment_amount,
        fee_amount,
        verification_hash,
    });
    Ok(())
}

/// Validates and updates the `AgentState` PDA passed via `remaining_accounts[0]`
/// when an `OnChainAction` task reopens on `score == 0`.
///
/// `P1-07` (`SOL-03`): If the agent already closed their zero-strike `AgentState`
/// PDA after `submit_work` (system-owned, 0 lamports, empty data), verify the
/// passed key is still the exact derived `AgentState` PDA and skip the strike
/// write so `reopen_task_in_place` cannot be stranded until task deadline.
pub(crate) fn apply_reopen_agent_strike(
    remaining_accounts: &[AccountInfo],
    program_id: &Pubkey,
    expected_agent: &Pubkey,
    now: i64,
) -> Result<()> {
    let agent_info = remaining_accounts
        .first()
        .ok_or(ShillbotError::MissingAgentState)?;
    let (expected_pda, _) =
        Pubkey::find_program_address(&[b"agent_state", expected_agent.as_ref()], program_id);
    require_keys_eq!(
        agent_info.key(),
        expected_pda,
        ShillbotError::MissingAgentState
    );
    // F1-8: Drop `&& agent_info.lamports() == 0` so 1-lamport dust sent to a
    // closed `AgentState` PDA cannot bypass the closed check and block reopen.
    if *agent_info.owner == anchor_lang::system_program::ID && agent_info.data_is_empty() {
        return Ok(());
    }
    require!(agent_info.is_writable, ShillbotError::MissingAgentState);
    require_keys_eq!(
        *agent_info.owner,
        *program_id,
        ShillbotError::InvalidAccountOwner
    );

    let mut data = agent_info.try_borrow_mut_data()?;
    let mut agent_state = AgentState::try_deserialize(&mut &data[..])
        .map_err(|_| error!(ShillbotError::AgentStateDiscriminatorMismatch))?;
    require_keys_eq!(
        agent_state.agent,
        *expected_agent,
        ShillbotError::AgentStateAgentMismatch
    );
    apply_strike_to_agent_state(&mut agent_state, now);
    agent_state.try_serialize(&mut &mut data[..])?;
    Ok(())
}

pub(crate) fn apply_strike_to_agent_state(agent_state: &mut AgentState, now: i64) {
    // Do NOT decrement `claimed_count` here (P1-02): `submit_work` already
    // decremented `claimed_count` when the task transitioned `Claimed -> Submitted`.
    // Subtracting again would wipe the agent's active claim count for other tasks.
    agent_state.last_strike_at = now;
}

/// Pure check phase — kind gate, attester allow-list, arms-length,
/// binary score, threshold sanity, required state, non-zero hash, and
/// effective verification timeout upper bound (plus OnChainAction attestation delay).
#[cfg(test)]
pub(crate) fn validate_attested_inputs(
    task: &Task,
    global: &GlobalState,
    attester_key: &Pubkey,
    score: u64,
    verification_hash: [u8; 32],
    now: i64,
) -> Result<()> {
    shillbot_core::plan_verify_attested(
        task.to_core_state(),
        global.to_core_params(),
        score,
        verification_hash != [0u8; 32],
        *attester_key == global.oracle_authority,
        is_arms_length_violation(task, global, attester_key),
        now,
    )
    .map(|_| ())
    .map_err(|err| error!(ShillbotError::from(err)))
}

#[derive(Accounts)]
pub struct VerifyTaskAttested<'info> {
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
    /// The allow-listed attester — must match `GlobalState.oracle_authority`
    /// (validated in the handler with a named error; rotate via
    /// `update_oracle_authority`).
    pub attester: Signer<'info>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::TaskState;

    fn sample_global(attester: Pubkey) -> GlobalState {
        GlobalState {
            task_counter: 0,
            authority: Pubkey::new_unique(),
            treasury: Pubkey::new_unique(),
            protocol_fee_bps: 500,
            quality_threshold: 200_000,
            challenge_window_seconds: 86_400,
            verification_timeout_seconds: 3_600,
            attestation_delay_seconds: 60,
            staleness_window_seconds: 300,
            max_concurrent_claims: 5,
            challenge_bond_multiplier_bps: 2,
            bond_slash_treasury_bps: 5_000,
            oracle_authority: attester,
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
        }
    }

    fn sample_task(platform: u8, submitted_at: i64) -> Task {
        Task {
            task_id: 9,
            client: Pubkey::new_unique(),
            agent: Pubkey::new_unique(),
            state: TaskState::Submitted,
            platform,
            escrow_lamports: 5_000_000,
            content_hash: [0xAB; 32],
            content_id_hash: [0xCD; 32],
            task_nonce: [0x11; 16],
            composite_score: 0,
            payment_amount: 0,
            fee_amount: 0,
            deadline: 100_000,
            submit_margin: 600,
            claim_buffer: 1_200,
            created_at: 100,
            submitted_at,
            verified_at: 0,
            challenge_deadline: 0,
            attestation_delay_override: 60,
            challenge_window_override: 900,
            verification_timeout_override: 0,
            verification_hash: [0; 32],
            requires_approval: 0,
            verification_kind: 1,
            payout_route_kind: 0,
            _reserved: [0; 17],
            bump: 250,
            payout_to: Pubkey::default(),
        }
    }

    #[test]
    fn verify_task_attested_allows_same_slot_m2_and_enforces_timeout_upper_bound() {
        let attester = Pubkey::new_unique();
        let global = sample_global(attester);
        let task = sample_task(shared::PlatformType::OnChainAction.discriminant(), 1_000);

        // Same-slot M2 bundle (now == submitted_at) is accepted
        assert!(validate_attested_inputs(
            &task,
            &global,
            &attester,
            shared::MAX_SCORE,
            [1u8; 32],
            1_000
        )
        .is_ok());
        // Inside valid window (1000..=4600): accepted
        assert!(validate_attested_inputs(
            &task,
            &global,
            &attester,
            shared::MAX_SCORE,
            [1u8; 32],
            4_600
        )
        .is_ok());
        // Past verification timeout (1000 + 3600 = 4600): rejected
        assert!(validate_attested_inputs(
            &task,
            &global,
            &attester,
            shared::MAX_SCORE,
            [1u8; 32],
            4_601
        )
        .is_err());
    }

    #[test]
    fn strike_preserves_claimed_count_and_records_timestamp() {
        let mut st = AgentState {
            agent: Pubkey::new_unique(),
            claimed_count: 0,
            total_completed: 0,
            total_earned: 0,
            total_score_sum: 0,
            total_tasks_claimed: 1,
            total_challenges_lost: 0,
            last_strike_at: 0,
            bump: 255,
        };
        apply_strike_to_agent_state(&mut st, 12_345);
        assert_eq!(st.claimed_count, 0);
        assert_eq!(st.last_strike_at, 12_345);

        // Agent holds 2 other active claims when a previously-submitted task
        // reopens on score == 0: claimed_count MUST remain 2 (P1-02).
        st.claimed_count = 2;
        apply_strike_to_agent_state(&mut st, 12_400);
        assert_eq!(st.claimed_count, 2);
        assert_eq!(st.last_strike_at, 12_400);
    }

    #[test]
    fn f1_8_closed_agent_state_with_dust_lamports_allows_reopen() {
        let program_id = crate::ID;
        let agent_key = Pubkey::new_unique();
        let (agent_pda, _) =
            Pubkey::find_program_address(&[b"agent_state", agent_key.as_ref()], &program_id);
        let sys_owner = anchor_lang::system_program::ID;

        // Closed AgentState PDA dusted with 1 lamport (still System-owned, empty data).
        let mut dust_lamports = 1u64;
        let mut empty_data = vec![];
        let dusted_pda_info = AccountInfo::new(
            &agent_pda,
            false,
            false,
            &mut dust_lamports,
            &mut empty_data,
            &sys_owner,
            false,
            0,
        );
        assert!(apply_reopen_agent_strike(
            std::slice::from_ref(&dusted_pda_info),
            &program_id,
            &agent_key,
            12_500,
        )
        .is_ok());

        // Non-empty System-owned account (not closed) still rejected as InvalidAccountOwner.
        let mut bad_lamports = 1_000_000u64;
        let mut bad_data = vec![1u8; 4];
        let bad_pda_info = AccountInfo::new(
            &agent_pda,
            false,
            true,
            &mut bad_lamports,
            &mut bad_data,
            &sys_owner,
            false,
            0,
        );
        assert_eq!(
            apply_reopen_agent_strike(
                std::slice::from_ref(&bad_pda_info),
                &program_id,
                &agent_key,
                12_500,
            )
            .unwrap_err(),
            ShillbotError::InvalidAccountOwner.into()
        );
    }

    #[test]
    fn l02_verify_task_attested_blocks_authority_and_oracle_as_agent_or_payout_to() {
        let attester = Pubkey::new_unique();
        let global = sample_global(attester);
        let base = sample_task(shared::PlatformType::LeanProof.discriminant(), 1_000);

        // Agent == oracle_authority rejected.
        let mut t_oracle_agent = base.clone();
        t_oracle_agent.agent = global.oracle_authority;
        assert_eq!(
            validate_attested_inputs(
                &t_oracle_agent,
                &global,
                &attester,
                shared::MAX_SCORE,
                [1u8; 32],
                1_100,
            )
            .unwrap_err(),
            ShillbotError::ArmsLengthViolation.into()
        );

        // Agent == authority rejected even when signed by oracle_authority.
        let mut t_auth_agent = base.clone();
        t_auth_agent.agent = global.authority;
        assert_eq!(
            validate_attested_inputs(
                &t_auth_agent,
                &global,
                &attester,
                shared::MAX_SCORE,
                [1u8; 32],
                1_100,
            )
            .unwrap_err(),
            ShillbotError::ArmsLengthViolation.into()
        );

        // Distinct agent with payout_to == authority rejected.
        let mut t_payout_auth = base.clone();
        t_payout_auth.payout_to = global.authority;
        assert_eq!(
            validate_attested_inputs(
                &t_payout_auth,
                &global,
                &attester,
                shared::MAX_SCORE,
                [1u8; 32],
                1_100,
            )
            .unwrap_err(),
            ShillbotError::ArmsLengthViolation.into()
        );

        // Distinct agent with payout_to == oracle_authority rejected.
        let mut t_payout_oracle = base.clone();
        t_payout_oracle.payout_to = global.oracle_authority;
        assert_eq!(
            validate_attested_inputs(
                &t_payout_oracle,
                &global,
                &attester,
                shared::MAX_SCORE,
                [1u8; 32],
                1_100,
            )
            .unwrap_err(),
            ShillbotError::ArmsLengthViolation.into()
        );

        // Distinct agent + distinct payout_to succeeds.
        let mut t_honest = base;
        t_honest.payout_to = Pubkey::new_unique();
        assert!(validate_attested_inputs(
            &t_honest,
            &global,
            &attester,
            shared::MAX_SCORE,
            [1u8; 32],
            1_100,
        )
        .is_ok());
    }
}
