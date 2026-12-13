use anchor_lang::prelude::*;

use crate::errors::ShillbotError;
use crate::events::ChallengeResolved;
use crate::state::{AgentState, Challenge, GlobalState, Task, TaskState};
use crate::transfers::transfer_lamports;

/// Authority resolves a dispute.
/// If challenger won: escrow returned to client, bond returned to challenger, agent gets $0.
/// If agent won: payment to agent, bond slashed (portion to agent, portion to treasury),
/// remainder escrow to client.
pub fn resolve_challenge(ctx: Context<ResolveChallenge>, challenger_won: bool) -> Result<()> {
    let now = Clock::get()?.unix_timestamp;
    let task = &ctx.accounts.task;
    let challenge = &ctx.accounts.challenge;
    let global = &ctx.accounts.global_state;
    // Checks + escrow/bond split plan via `shillbot-core`.
    let plan = shillbot_core::plan_resolve_challenge(
        task.to_core_state(),
        challenge.to_core_state(),
        global.to_core_params(),
        challenger_won,
        ctx.accounts.authority.key() == global.authority,
        challenge.task_id == task.task_id && challenge.task_client == task.client.to_bytes(),
        true,
        now,
    )
    .map_err(|err| error!(ShillbotError::from(err)))?;
    // F1-1 & F1-5: validate recipient against the combined total agent payout
    // (`escrow_to_agent + bond_to_agent`) and skip completely when total is 0.
    let agent_payout = plan.escrow_to_agent.saturating_add(plan.bond_to_agent);
    let payout_target = if !challenger_won && agent_payout > 0 {
        crate::instructions::finalize_task::validate_payout_recipient(
            &ctx.accounts.agent,
            task,
            ctx.remaining_accounts,
            agent_payout,
        )?
    } else {
        crate::instructions::finalize_task::ResolvedPayoutTarget::Agent
    };
    let task_agent = task.agent;
    let task_id = task.task_id;
    let composite_score = task.composite_score;
    // Effects: mark resolved.
    let challenge = &mut ctx.accounts.challenge;
    challenge.resolved = plan.next_challenge.resolved;
    challenge.challenger_won = plan.next_challenge.challenger_won;
    let task = &mut ctx.accounts.task;
    task.state = TaskState::from_core(plan.next_task.status)?;
    // Interactions: execute planned escrow & bond transfers.
    let task_info = task.to_account_info();
    let challenge_info = challenge.to_account_info();
    let agent_dest = match payout_target {
        crate::instructions::finalize_task::ResolvedPayoutTarget::Agent => {
            ctx.accounts.agent.to_account_info()
        }
        crate::instructions::finalize_task::ResolvedPayoutTarget::TreasuryFallback => {
            ctx.accounts.treasury.to_account_info()
        }
    };
    if plan.should_update_agent_stats {
        crate::instructions::finalize_task::update_agent_stats(
            ctx.remaining_accounts,
            ctx.program_id,
            &task_agent,
            plan.escrow_to_agent,
            composite_score,
        )?;
    }
    if plan.escrow_to_agent > 0 {
        transfer_lamports(&task_info, &agent_dest, plan.escrow_to_agent)?;
    }
    if plan.escrow_to_treasury > 0 {
        transfer_lamports(
            &task_info,
            &ctx.accounts.treasury.to_account_info(),
            plan.escrow_to_treasury,
        )?;
    }
    if plan.escrow_to_client > 0 {
        transfer_lamports(
            &task_info,
            &ctx.accounts.client.to_account_info(),
            plan.escrow_to_client,
        )?;
    }
    if plan.bond_to_challenger > 0 {
        transfer_lamports(
            &challenge_info,
            &ctx.accounts.challenger.to_account_info(),
            plan.bond_to_challenger,
        )?;
    }
    if plan.bond_to_agent > 0 {
        transfer_lamports(&challenge_info, &agent_dest, plan.bond_to_agent)?;
    }
    if plan.bond_to_treasury > 0 {
        transfer_lamports(
            &challenge_info,
            &ctx.accounts.treasury.to_account_info(),
            plan.bond_to_treasury,
        )?;
    }
    if plan.should_bump_challenges_lost {
        bump_agent_challenges_lost(ctx.remaining_accounts, ctx.program_id, &task_agent)?;
    }
    emit!(ChallengeResolved {
        task_id,
        challenger_won,
        bond_slashed: plan.bond_slashed,
    });
    Ok(())
}

/// Increment `total_challenges_lost` on the agent's AgentState, when passed
/// as the first remaining_account. Mirrors the optional-update pattern in
/// `finalize_task::update_agent_stats`. Each silent-skip path logs the
/// reason so off-chain indexers can detect "caller forgot AgentState"
/// cases — pre-fix those were invisible.
fn bump_agent_challenges_lost(
    remaining_accounts: &[AccountInfo],
    program_id: &Pubkey,
    expected_agent: &Pubkey,
) -> Result<()> {
    if remaining_accounts.is_empty() {
        msg!("bump_agent_challenges_lost: skipped — no remaining_accounts passed");
        return Ok(());
    }
    let agent_state_info = &remaining_accounts[0];

    if agent_state_info.owner != program_id {
        msg!(
            "bump_agent_challenges_lost: skipped — remaining_accounts[0] owner {} != program_id {}",
            agent_state_info.owner,
            program_id
        );
        return Ok(());
    }

    let mut data = agent_state_info.try_borrow_mut_data()?;
    let mut agent_state = match AgentState::try_deserialize(&mut &data[..]) {
        Ok(s) => s,
        Err(_) => {
            msg!(
                "bump_agent_challenges_lost: skipped — AgentState deserialize failed for {}",
                agent_state_info.key()
            );
            return Ok(());
        }
    };

    if agent_state.agent != *expected_agent {
        msg!(
            "bump_agent_challenges_lost: skipped — AgentState.agent {} != expected_agent {}",
            agent_state.agent,
            expected_agent
        );
        return Ok(());
    }

    agent_state.total_challenges_lost = agent_state
        .total_challenges_lost
        .checked_add(1)
        .ok_or(ShillbotError::ArithmeticOverflow)?;

    agent_state.try_serialize(&mut &mut data[..])?;
    Ok(())
}

#[derive(Accounts)]
pub struct ResolveChallenge<'info> {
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
        mut,
        close = challenger,
        seeds = [
            b"challenge",
            challenge.task_id.to_le_bytes().as_ref(),
            challenge.challenger.as_ref(),
        ],
        bump = challenge.bump,
    )]
    pub challenge: Account<'info, Challenge>,
    #[account(
        seeds = [b"shillbot_global"],
        bump = global_state.bump,
    )]
    pub global_state: Account<'info, GlobalState>,
    pub authority: Signer<'info>,
    /// CHECK: Payment recipient on the agent-won branch (C2 — extension-credit
    /// routing, mirroring `finalize_task`). Equals `task.agent` when
    /// `task.payout_to` is unset (or when `task.payout_to` is closed, proven
    /// via `remaining_accounts`); otherwise it must be `task.payout_to`.
    #[account(
        mut,
        constraint = agent.key() == task.agent || (task.payout_to != Pubkey::default() && agent.key() == task.payout_to) @ ShillbotError::NotTaskAgent,
    )]
    pub agent: AccountInfo<'info>,
    /// CHECK: Validated as task.client.
    #[account(
        mut,
        constraint = client.key() == task.client @ ShillbotError::NotTaskClient,
    )]
    pub client: AccountInfo<'info>,
    /// CHECK: Validated as challenge.challenger.
    #[account(
        mut,
        constraint = challenger.key() == challenge.challenger @ ShillbotError::InvalidTaskState,
    )]
    pub challenger: AccountInfo<'info>,
    /// CHECK: Treasury account for slashed bond portion. Validated against GlobalState.treasury.
    #[account(
        mut,
        constraint = treasury.key() == global_state.treasury @ ShillbotError::NotAuthority,
    )]
    pub treasury: AccountInfo<'info>,
}
