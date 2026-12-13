use anchor_lang::prelude::*;

use crate::errors::ShillbotError;
use crate::events::ChallengeDefaultResolved;
use crate::state::{Challenge, GlobalState, Task, TaskState};
use crate::transfers::transfer_lamports;

/// Permissionless default resolution of a Disputed task once the
/// dispute-resolution window elapses without authority adjudication.
///
/// Closes the liveness hole where `challenge_task` froze escrow + bond
/// forever if the single authority never called `resolve_challenge`.
/// Direction is agent-favoring by design (founder-approved 2026-07-07):
/// the task WAS verified, so the pinned payment/fee execute; the bond
/// returns to the challenger un-slashed because no adjudication happened.
/// A challenge is therefore a bounded delay — never a freeze, never a
/// grief profit.
pub fn resolve_challenge_default(ctx: Context<ResolveChallengeDefault>) -> Result<()> {
    let now = Clock::get()?.unix_timestamp;
    let task = &ctx.accounts.task;
    let challenge = &ctx.accounts.challenge;
    let global = &ctx.accounts.global_state;
    // Checks + settlement split plan via `shillbot-core`.
    let plan = shillbot_core::plan_resolve_challenge_default(
        task.to_core_state(),
        challenge.to_core_state(),
        global.to_core_params(),
        challenge.task_id == task.task_id && challenge.task_client == task.client.to_bytes(),
        true,
        now,
    )
    .map_err(|err| error!(ShillbotError::from(err)))?;
    let payout_target = crate::instructions::finalize_task::validate_payout_recipient(
        &ctx.accounts.agent,
        task,
        ctx.remaining_accounts,
        plan.escrow_to_agent,
    )?;
    let task_id = task.task_id;
    let task_agent = task.agent;
    let composite_score = task.composite_score;
    // Effects
    let challenge = &mut ctx.accounts.challenge;
    challenge.resolved = plan.next_challenge.resolved;
    challenge.challenger_won = plan.next_challenge.challenger_won;
    let task = &mut ctx.accounts.task;
    task.state = TaskState::from_core(plan.next_task.status)?;
    if plan.should_update_agent_stats {
        crate::instructions::finalize_task::update_agent_stats(
            ctx.remaining_accounts,
            ctx.program_id,
            &task_agent,
            plan.escrow_to_agent,
            composite_score,
        )?;
    }
    // Interactions: pinned payment + fee + remainder, bond back un-slashed.
    let task_info = ctx.accounts.task.to_account_info();
    let agent_dest = match payout_target {
        crate::instructions::finalize_task::ResolvedPayoutTarget::Agent => {
            ctx.accounts.agent.to_account_info()
        }
        crate::instructions::finalize_task::ResolvedPayoutTarget::TreasuryFallback => {
            ctx.accounts.treasury.to_account_info()
        }
    };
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
        let challenge_info = ctx.accounts.challenge.to_account_info();
        transfer_lamports(
            &challenge_info,
            &ctx.accounts.challenger.to_account_info(),
            plan.bond_to_challenger,
        )?;
    }
    emit!(ChallengeDefaultResolved {
        task_id,
        payment_amount: plan.escrow_to_agent,
        fee_amount: plan.escrow_to_treasury,
        bond_returned: plan.bond_to_challenger,
    });
    Ok(())
}

#[derive(Accounts)]
pub struct ResolveChallengeDefault<'info> {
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
    /// CHECK: Payment recipient — `task.agent`, or `task.payout_to` when the
    /// C2 routing override is set (with fallback to `task.agent` if `payout_to`
    /// is closed, proven via `remaining_accounts`).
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
    /// CHECK: Treasury for the pinned fee. Validated against GlobalState.treasury.
    #[account(
        mut,
        constraint = treasury.key() == global_state.treasury @ ShillbotError::NotAuthority,
    )]
    pub treasury: AccountInfo<'info>,
}
