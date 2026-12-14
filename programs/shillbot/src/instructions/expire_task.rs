use anchor_lang::prelude::*;

use crate::errors::ShillbotError;
use crate::events::TaskExpired;
use crate::state::{AgentState, GlobalState, Task};

/// Permissionless crank: anyone can call after deadline (Open/Claimed) or
/// T+verification_timeout verification timeout (Submitted). Returns escrow to client.
///
/// When expiring a Claimed task, the agent's AgentState.claimed_count is
/// decremented. The agent_state account is optional — it is only required
/// when the task is in Claimed state.
pub fn expire_task(ctx: Context<ExpireTask>) -> Result<()> {
    let clock = Clock::get()?;
    let task = &ctx.accounts.task;
    let global = &ctx.accounts.global_state;
    let state_at_expiry = task.state;

    // Checks + refund plan via `shillbot-core`.
    let plan = shillbot_core::plan_expire(
        task.to_core_state(),
        global.to_core_params(),
        clock.unix_timestamp,
    )
    .map_err(|err| error!(ShillbotError::from(err)))?;

    // Effects: if task was Claimed, decrement the agent's claim count.
    if plan.decrement_agent_claimed_count {
        decrement_agent_claim_count(ctx.remaining_accounts, ctx.program_id, &task.agent)?;
    }

    let escrow = plan.escrow_to_client;
    let task_id = task.task_id;
    let platform = task.platform;
    // No state change to commit — the account is about to be closed.

    // Interactions: return escrow to client via lamport transfer.
    return_escrow(
        &ctx.accounts.task.to_account_info(),
        &ctx.accounts.client.to_account_info(),
        escrow,
    )?;

    emit!(TaskExpired {
        task_id,
        state_at_expiry: state_at_expiry as u8,
        platform,
    });

    Ok(())
}

/// Return the escrow lamports from the task PDA to the client wallet.
fn return_escrow(task_info: &AccountInfo, client_info: &AccountInfo, escrow: u64) -> Result<()> {
    let new_task = task_info
        .lamports()
        .checked_sub(escrow)
        .ok_or(ShillbotError::ArithmeticOverflow)?;
    let new_client = client_info
        .lamports()
        .checked_add(escrow)
        .ok_or(ShillbotError::ArithmeticOverflow)?;
    **task_info.try_borrow_mut_lamports()? = new_task;
    **client_info.try_borrow_mut_lamports()? = new_client;
    Ok(())
}

#[derive(Accounts)]
pub struct ExpireTask<'info> {
    #[account(
        mut,
        close = client,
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
    /// CHECK: Validated as task.client.
    #[account(
        mut,
        constraint = client.key() == task.client @ ShillbotError::NotTaskClient,
    )]
    pub client: AccountInfo<'info>,
    // For Claimed tasks, the agent's AgentState account must be passed
    // as the first remaining_account (mut) so claimed_count can be decremented.
}

/// Decrement the agent's concurrent claim count when a Claimed task expires.
/// The canonical writable `AgentState` PDA must be passed as `remaining_accounts[0]` (F1-9).
fn decrement_agent_claim_count(
    remaining_accounts: &[AccountInfo],
    program_id: &Pubkey,
    expected_agent: &Pubkey,
) -> Result<()> {
    let agent_state_info = remaining_accounts
        .first()
        .ok_or(ShillbotError::MissingAgentState)?;

    let (expected_pda, _) =
        Pubkey::find_program_address(&[b"agent_state", expected_agent.as_ref()], program_id);
    require_keys_eq!(
        agent_state_info.key(),
        expected_pda,
        ShillbotError::MissingAgentState
    );
    require!(
        agent_state_info.is_writable,
        ShillbotError::MissingAgentState
    );
    require_keys_eq!(
        *agent_state_info.owner,
        *program_id,
        ShillbotError::InvalidAccountOwner
    );

    let mut data = agent_state_info.try_borrow_mut_data()?;
    let mut agent_state = AgentState::try_deserialize(&mut &data[..])?;

    require!(
        agent_state.agent == *expected_agent,
        ShillbotError::NotTaskAgent
    );
    decrement_claimed_count_saturating(&mut agent_state);

    agent_state.try_serialize(&mut &mut data[..])?;
    Ok(())
}

/// Saturating decrement (matching `emergency_return`) so any historical
/// `AgentState` whose `claimed_count` was previously undercounted before P1-02
/// can never permanently strand a client's escrow on `expire_task` (SF3).
pub(crate) fn decrement_claimed_count_saturating(agent_state: &mut AgentState) {
    agent_state.claimed_count = agent_state.claimed_count.saturating_sub(1);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn serialize_agent_state(state: &AgentState) -> Vec<u8> {
        let mut buf = vec![0u8; AgentState::SPACE];
        state
            .try_serialize(&mut &mut buf[..])
            .expect("AgentState serialization must succeed");
        buf
    }

    #[test]
    fn expire_task_decrement_saturates_at_zero_for_legacy_undercount() {
        let mut state = AgentState {
            agent: Pubkey::new_unique(),
            claimed_count: 2,
            total_completed: 0,
            total_earned: 0,
            total_score_sum: 0,
            total_tasks_claimed: 2,
            total_challenges_lost: 0,
            last_strike_at: 0,
            bump: 255,
        };

        decrement_claimed_count_saturating(&mut state);
        assert_eq!(state.claimed_count, 1);

        decrement_claimed_count_saturating(&mut state);
        assert_eq!(state.claimed_count, 0);

        // Pre-P1-02 undercounted account at 0 must saturate instead of stranding escrow.
        decrement_claimed_count_saturating(&mut state);
        assert_eq!(state.claimed_count, 0);
    }

    #[test]
    fn f1_9_decrement_agent_claim_count_validates_canonical_pda_writable_and_owner() {
        let program_id = crate::ID;
        let agent = Pubkey::new_unique();
        let (canonical_pda, bump) =
            Pubkey::find_program_address(&[b"agent_state", agent.as_ref()], &program_id);
        let state = AgentState {
            agent,
            claimed_count: 2,
            total_completed: 0,
            total_earned: 0,
            total_score_sum: 0,
            total_tasks_claimed: 2,
            total_challenges_lost: 0,
            last_strike_at: 0,
            bump,
        };

        // 1) Missing remaining_accounts -> MissingAgentState
        assert_eq!(
            decrement_agent_claim_count(&[], &program_id, &agent).unwrap_err(),
            ShillbotError::MissingAgentState.into()
        );

        // 2) Wrong (non-canonical) PDA key -> MissingAgentState
        let fake_pda = Pubkey::new_unique();
        let mut lamports = 1_000_000u64;
        let mut fake_data = serialize_agent_state(&state);
        let fake_info = AccountInfo::new(
            &fake_pda,
            false,
            true,
            &mut lamports,
            &mut fake_data,
            &program_id,
            false,
            0,
        );
        assert_eq!(
            decrement_agent_claim_count(std::slice::from_ref(&fake_info), &program_id, &agent)
                .unwrap_err(),
            ShillbotError::MissingAgentState.into()
        );

        // 3) Canonical PDA marked read-only -> MissingAgentState
        let mut ro_lamports = 1_000_000u64;
        let mut ro_data = serialize_agent_state(&state);
        let ro_info = AccountInfo::new(
            &canonical_pda,
            false,
            false,
            &mut ro_lamports,
            &mut ro_data,
            &program_id,
            false,
            0,
        );
        assert_eq!(
            decrement_agent_claim_count(std::slice::from_ref(&ro_info), &program_id, &agent)
                .unwrap_err(),
            ShillbotError::MissingAgentState.into()
        );

        // 4) Canonical writable PDA owned by wrong program -> InvalidAccountOwner
        let wrong_owner = anchor_lang::system_program::ID;
        let mut bad_owner_lamports = 1_000_000u64;
        let mut bad_owner_data = serialize_agent_state(&state);
        let bad_owner_info = AccountInfo::new(
            &canonical_pda,
            false,
            true,
            &mut bad_owner_lamports,
            &mut bad_owner_data,
            &wrong_owner,
            false,
            0,
        );
        assert_eq!(
            decrement_agent_claim_count(std::slice::from_ref(&bad_owner_info), &program_id, &agent)
                .unwrap_err(),
            ShillbotError::InvalidAccountOwner.into()
        );

        // 5) Canonical writable program-owned PDA succeeds and persists decremented claimed_count.
        let mut ok_lamports = 1_000_000u64;
        let mut ok_data = serialize_agent_state(&state);
        {
            let ok_info = AccountInfo::new(
                &canonical_pda,
                false,
                true,
                &mut ok_lamports,
                &mut ok_data,
                &program_id,
                false,
                0,
            );
            assert!(decrement_agent_claim_count(
                std::slice::from_ref(&ok_info),
                &program_id,
                &agent
            )
            .is_ok());
        }
        let updated = AgentState::try_deserialize(&mut &ok_data[..]).unwrap();
        assert_eq!(updated.claimed_count, 1);
    }
}
