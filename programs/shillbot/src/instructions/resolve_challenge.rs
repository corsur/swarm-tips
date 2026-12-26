use anchor_lang::prelude::*;

use crate::errors::ShillbotError;
use crate::events::ChallengeResolved;
use crate::instructions::finalize_task::{
    update_agent_stats, validate_payout_recipient_with_rent_floor, ResolvedPayoutTarget,
};
use crate::state::{AgentState, Challenge, GlobalState, Task, TaskState};
use crate::transfers::{close_pda_with_fallback, transfer_lamports};

/// Authority resolves a dispute.
/// If challenger won: escrow returned to client, bond returned to challenger, agent gets $0.
/// If agent won: payment to agent, bond slashed (portion to agent, portion to treasury),
/// remainder escrow to client. Uncreditable/executable recipients redirect to treasury (`F-P0-03`).
pub fn resolve_challenge(ctx: Context<ResolveChallenge>, challenger_won: bool) -> Result<()> {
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
    let agent_ai = ctx.accounts.agent.to_account_info();
    let agent_payout = plan
        .escrow_to_agent
        .checked_add(plan.bond_to_agent)
        .ok_or(ShillbotError::ArithmeticOverflow)?;
    let payout_target = if !challenger_won && agent_payout > 0 {
        validate_payout_recipient_with_rent_floor(
            &agent_ai,
            task,
            ctx.remaining_accounts,
            agent_payout,
            zero_byte_rent_floor,
        )?
    } else {
        ResolvedPayoutTarget::Agent
    };
    let task_agent = task.agent;
    let task_id = task.task_id;
    let composite_score = task.composite_score;
    // Effects: commit ALL state mutations before any lamport transfers (CEI, Rule 11).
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
    if plan.should_bump_challenges_lost {
        bump_agent_challenges_lost(ctx.remaining_accounts, ctx.program_id, &task_agent)?;
    }
    // Interactions: distribute escrow/bond splits and manually close PDAs with fallback.
    let treasury_ai = ctx.accounts.treasury.to_account_info();
    let agent_dest = match payout_target {
        ResolvedPayoutTarget::Agent => agent_ai,
        ResolvedPayoutTarget::TreasuryFallback => treasury_ai.clone(),
    };
    distribute_and_close_dispute(
        &ctx.accounts.task.to_account_info(),
        &ctx.accounts.challenge.to_account_info(),
        &agent_dest,
        &ctx.accounts.client.to_account_info(),
        &ctx.accounts.challenger.to_account_info(),
        &treasury_ai,
        &plan,
        zero_byte_rent_floor,
    )?;
    emit!(ChallengeResolved {
        task_id,
        challenger_won,
        bond_slashed: plan.bond_slashed,
    });
    Ok(())
}

/// Execute planned escrow & bond transfers and close both `task` and `challenge`
/// PDAs with executable-safe treasury fallback (`F-P0-03` / `S01-P0-01`).
#[allow(clippy::too_many_arguments)]
fn distribute_and_close_dispute(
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
    let bond_out = plan
        .bond_to_challenger
        .checked_add(plan.bond_to_agent)
        .ok_or(ShillbotError::ArithmeticOverflow)?
        .checked_add(plan.bond_to_treasury)
        .ok_or(ShillbotError::ArithmeticOverflow)?;
    require!(
        bond_out <= challenge_info.lamports(),
        ShillbotError::InsufficientBond
    );

    if plan.escrow_to_agent > 0 {
        transfer_lamports(task_info, agent_dest, plan.escrow_to_agent)?;
    }
    if plan.escrow_to_treasury > 0 {
        transfer_lamports(task_info, treasury_info, plan.escrow_to_treasury)?;
    }
    // `escrow_to_client` + task PDA rent close atomically to client (or treasury fallback).
    close_pda_with_fallback(task_info, client_info, treasury_info, zero_byte_rent_floor)?;

    if plan.bond_to_agent > 0 {
        transfer_lamports(challenge_info, agent_dest, plan.bond_to_agent)?;
    }
    if plan.bond_to_treasury > 0 {
        transfer_lamports(challenge_info, treasury_info, plan.bond_to_treasury)?;
    }
    // `bond_to_challenger` + challenge PDA rent close atomically to challenger (or treasury fallback).
    close_pda_with_fallback(
        challenge_info,
        challenger_info,
        treasury_info,
        zero_byte_rent_floor,
    )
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

    if agent_state_info.owner != program_id || !agent_state_info.is_writable {
        msg!(
            "bump_agent_challenges_lost: skipped — remaining_accounts[0] owner {} != program_id {} or read-only",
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
    pub authority: Signer<'info>,
    /// CHECK: Payment recipient on the agent-won branch (C2 — extension-credit
    /// routing, mirroring `finalize_task`). Emits `writable: true` in the IDL
    /// while omitting `ConstraintMut` in the compiled sBPF runtime so an
    /// executable agent demoted by Agave cannot freeze dispute resolution (`F-P0-03`).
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
    /// executable client demoted by Agave cannot freeze dispute resolution (`F-P0-03`).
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
    /// challenger demoted by Agave cannot freeze escrow or bond (`F-P0-03`).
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
    /// CHECK: Treasury account for slashed bond portion and executable fallback.
    /// Validated against `GlobalState.treasury`.
    #[account(
        mut,
        constraint = treasury.key() == global_state.treasury @ ShillbotError::NotAuthority,
    )]
    pub treasury: UncheckedAccount<'info>,
}
