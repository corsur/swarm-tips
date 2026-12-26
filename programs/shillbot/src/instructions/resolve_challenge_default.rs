use anchor_lang::prelude::*;

use crate::errors::ShillbotError;
use crate::events::ChallengeDefaultResolved;
use crate::instructions::finalize_task::{
    update_agent_stats, validate_payout_recipient_with_rent_floor, ResolvedPayoutTarget,
};
use crate::state::{Challenge, GlobalState, Task, TaskState};
use crate::transfers::{close_pda_with_fallback, transfer_lamports};

/// Permissionless default resolution of a Disputed task once the
/// dispute-resolution window elapses without authority adjudication.
///
/// Closes the liveness hole where `challenge_task` froze escrow + bond
/// forever if the single authority never called `resolve_challenge`.
/// Direction is agent-favoring by design (founder-approved 2026-07-07):
/// the task WAS verified, so the pinned payment/fee execute; the bond
/// returns to the challenger un-slashed because no adjudication happened.
/// Uncreditable/executable recipients redirect to treasury (`F-P0-03`).
pub fn resolve_challenge_default(ctx: Context<ResolveChallengeDefault>) -> Result<()> {
    let now = Clock::get()?.unix_timestamp;
    let zero_byte_rent_floor = Rent::get()?.minimum_balance(0);
    crate::instructions::challenge_task::verify_challenge_pda(
        &ctx.accounts.challenge.key(),
        &ctx.accounts.task.key(),
        &ctx.accounts.challenge,
        ctx.program_id,
    )?;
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
    let agent_ai = ctx.accounts.agent.to_account_info();
    let payout_target = validate_payout_recipient_with_rent_floor(
        &agent_ai,
        task,
        ctx.remaining_accounts,
        plan.escrow_to_agent,
        zero_byte_rent_floor,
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
        update_agent_stats(
            ctx.remaining_accounts,
            ctx.program_id,
            &task_agent,
            plan.escrow_to_agent,
            composite_score,
        )?;
    }
    // Interactions: pinned payment + fee + close PDAs (remainder/bond + rent).
    let treasury_ai = ctx.accounts.treasury.to_account_info();
    let agent_dest = match payout_target {
        ResolvedPayoutTarget::Agent => agent_ai,
        ResolvedPayoutTarget::TreasuryFallback => treasury_ai.clone(),
    };
    distribute_and_close_default_dispute(
        &ctx.accounts.task.to_account_info(),
        &ctx.accounts.challenge.to_account_info(),
        &agent_dest,
        &ctx.accounts.client.to_account_info(),
        &ctx.accounts.challenger.to_account_info(),
        &treasury_ai,
        &plan,
        zero_byte_rent_floor,
    )?;
    emit!(ChallengeDefaultResolved {
        task_id,
        payment_amount: plan.escrow_to_agent,
        fee_amount: plan.escrow_to_treasury,
        bond_returned: plan.bond_to_challenger,
    });
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn distribute_and_close_default_dispute(
    task_info: &AccountInfo,
    challenge_info: &AccountInfo,
    agent_dest: &AccountInfo,
    client_info: &AccountInfo,
    challenger_info: &AccountInfo,
    treasury_info: &AccountInfo,
    plan: &shillbot_core::ResolveChallengePlan,
    zero_byte_rent_floor: u64,
) -> Result<()> {
    let escrow_out = plan
        .escrow_to_agent
        .checked_add(plan.escrow_to_treasury)
        .ok_or(ShillbotError::ArithmeticOverflow)?
        .checked_add(plan.escrow_to_client)
        .ok_or(ShillbotError::ArithmeticOverflow)?;
    require!(
        escrow_out <= task_info.lamports(),
        ShillbotError::PaymentExceedsEscrow
    );
    require!(
        plan.bond_to_challenger <= challenge_info.lamports(),
        ShillbotError::InsufficientBond
    );

    if plan.escrow_to_agent > 0 {
        transfer_lamports(task_info, agent_dest, plan.escrow_to_agent)?;
    }
    if plan.escrow_to_treasury > 0 {
        transfer_lamports(task_info, treasury_info, plan.escrow_to_treasury)?;
    }
    close_pda_with_fallback(task_info, client_info, treasury_info, zero_byte_rent_floor)?;
    // Un-slashed bond + challenge PDA rent close atomically to challenger (or treasury fallback).
    close_pda_with_fallback(
        challenge_info,
        challenger_info,
        treasury_info,
        zero_byte_rent_floor,
    )
}

#[derive(Accounts)]
pub struct ResolveChallengeDefault<'info> {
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
    /// Canonical `challenge_v2` (`[b"challenge_v2", task, challenger]`) or legacy
    /// `challenge` (`[b"challenge", task_id, challenger]`) PDA — validated by
    /// `verify_challenge_pda` in the handler (`CHAIN-5`).
    #[account(mut)]
    pub challenge: Account<'info, Challenge>,
    #[account(
        seeds = [b"shillbot_global"],
        bump = global_state.bump,
    )]
    pub global_state: Account<'info, GlobalState>,
    /// CHECK: Payment recipient — `task.agent`, or `task.payout_to` when the
    /// C2 routing override is set (with fallback to `task.agent` if `payout_to`
    /// is closed). Emits `writable: true` in the IDL while omitting `ConstraintMut`
    /// in the compiled sBPF runtime so an executable agent cannot freeze default
    /// resolution (`F-P0-03`).
    #[cfg_attr(
        feature = "idl-build",
        account(
            mut,
            constraint = agent.key() == task.agent || (task.payout_to != Pubkey::default() && agent.key() == task.payout_to) @ ShillbotError::NotTaskAgent,
        )
    )]
    #[cfg_attr(
        not(feature = "idl-build"),
        account(
            constraint = agent.key() == task.agent || (task.payout_to != Pubkey::default() && agent.key() == task.payout_to) @ ShillbotError::NotTaskAgent,
        )
    )]
    pub agent: UncheckedAccount<'info>,
    /// CHECK: Validated as `task.client`. Emits `writable: true` in the IDL
    /// while omitting `ConstraintMut` in the compiled sBPF runtime so an
    /// executable client cannot freeze default resolution (`F-P0-03`).
    #[cfg_attr(
        feature = "idl-build",
        account(
            mut,
            constraint = client.key() == task.client @ ShillbotError::NotTaskClient,
        )
    )]
    #[cfg_attr(
        not(feature = "idl-build"),
        account(
            constraint = client.key() == task.client @ ShillbotError::NotTaskClient,
        )
    )]
    pub client: UncheckedAccount<'info>,
    /// CHECK: Validated as `challenge.challenger`. Emits `writable: true` in the IDL
    /// while omitting `ConstraintMut` in the compiled sBPF runtime so an executable
    /// challenger cannot freeze default resolution (`F-P0-03`).
    #[cfg_attr(
        feature = "idl-build",
        account(
            mut,
            constraint = challenger.key() == challenge.challenger @ ShillbotError::InvalidTaskState,
        )
    )]
    #[cfg_attr(
        not(feature = "idl-build"),
        account(
            constraint = challenger.key() == challenge.challenger @ ShillbotError::InvalidTaskState,
        )
    )]
    pub challenger: UncheckedAccount<'info>,
    /// CHECK: Treasury for the pinned fee and executable-recipient fallback.
    /// Validated against `GlobalState.treasury`.
    #[account(
        mut,
        constraint = treasury.key() == global_state.treasury @ ShillbotError::NotAuthority,
    )]
    pub treasury: UncheckedAccount<'info>,
}
