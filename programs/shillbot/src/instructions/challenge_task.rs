use anchor_lang::prelude::*;
use anchor_lang::system_program;

use crate::errors::ShillbotError;
use crate::events::TaskChallenged;
use crate::state::{Challenge, GlobalState, Task, TaskState};

/// Anyone can challenge a verified task by posting a bond during the challenge window.
/// All challengers (including the task's client) pay the standard bond.
pub fn challenge_task(ctx: Context<ChallengeTask>) -> Result<()> {
    let clock = Clock::get()?;
    let challenger_key = ctx.accounts.challenger.key();
    let task = &ctx.accounts.task;
    let global = &ctx.accounts.global_state;
    let is_client_challenge = challenger_key == task.client;

    // Checks + bond computation + state transition plan via `shillbot-core`.
    let plan = shillbot_core::plan_challenge(
        task.to_core_state(),
        global.to_core_params(),
        is_client_challenge,
        clock.unix_timestamp,
    )
    .map_err(|err| error!(ShillbotError::from(err)))?;
    let bond_lamports = plan.bond_inflow;

    // Effects
    init_challenge_state(
        &mut ctx.accounts.challenge,
        &mut ctx.accounts.task,
        challenger_key,
        plan,
        ctx.bumps.challenge,
    )?;

    // Interactions: transfer bond from challenger to challenge PDA
    system_program::transfer(
        CpiContext::new(
            ctx.accounts.system_program.to_account_info(),
            system_program::Transfer {
                from: ctx.accounts.challenger.to_account_info(),
                to: ctx.accounts.challenge.to_account_info(),
            },
        ),
        bond_lamports,
    )?;
    emit!(TaskChallenged {
        task_id: ctx.accounts.task.task_id,
        challenger: challenger_key,
        bond_lamports,
        is_client_challenge,
    });
    Ok(())
}

/// Pure effect phase. Commit `shillbot-core` `ChallengePlan` to Challenge + Task PDAs.
fn init_challenge_state(
    challenge: &mut Challenge,
    task: &mut Task,
    challenger_key: Pubkey,
    plan: shillbot_core::ChallengePlan,
    bump: u8,
) -> Result<()> {
    challenge.task_id = task.task_id;
    challenge.challenger = challenger_key;
    challenge.bond_lamports = plan.challenge.bond_lamports;
    challenge.is_client_challenge = plan.challenge.is_client_challenge;
    challenge.created_at = plan.challenge.created_at;
    challenge.resolved = plan.challenge.resolved;
    challenge.challenger_won = plan.challenge.challenger_won;
    challenge.task_client = task.client.to_bytes();
    challenge.bump = bump;
    task.state = TaskState::from_core(plan.next_task.status)?;
    Ok(())
}

#[derive(Accounts)]
pub struct ChallengeTask<'info> {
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
    #[account(
        init,
        payer = challenger,
        space = Challenge::SPACE,
        seeds = [
            b"challenge",
            task.task_id.to_le_bytes().as_ref(),
            challenger.key().as_ref(),
        ],
        bump,
    )]
    pub challenge: Account<'info, Challenge>,
    #[account(mut)]
    pub challenger: Signer<'info>,
    pub system_program: Program<'info, System>,
}
