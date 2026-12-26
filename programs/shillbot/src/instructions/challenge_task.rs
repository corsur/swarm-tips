use anchor_lang::prelude::*;
use anchor_lang::system_program;

use crate::errors::ShillbotError;
use crate::events::TaskChallenged;
use crate::state::{Challenge, GlobalState, Task, TaskState};

/// Anyone can challenge a verified task by posting a bond during the challenge window.
/// All challengers (including the task's client) pay the standard bond.
///
/// Legacy PDA derivation: `[b"challenge", task.task_id.to_le_bytes(), challenger]`.
/// New callers should prefer `challenge_task_v2` (`[b"challenge_v2", task.key(), challenger]`,
/// `CHAIN-5`) which binds the Challenge PDA directly to `task.key()` to eliminate
/// any cross-client `task_id` seed collision.
pub fn challenge_task(ctx: Context<ChallengeTask>) -> Result<()> {
    execute_challenge_task(
        &mut ctx.accounts.task,
        &ctx.accounts.global_state,
        &mut ctx.accounts.challenge,
        &ctx.accounts.challenger,
        &ctx.accounts.system_program,
        ctx.bumps.challenge,
    )
}

/// Canonical `v2` challenge instruction (`CHAIN-5`): derives the `Challenge` PDA
/// from `[b"challenge_v2", task.key().as_ref(), challenger.key().as_ref()]` so
/// concurrent tasks with colliding `task_id` across distinct clients can never
/// share a challenge seed.
pub fn challenge_task_v2(ctx: Context<ChallengeTaskV2>) -> Result<()> {
    execute_challenge_task(
        &mut ctx.accounts.task,
        &ctx.accounts.global_state,
        &mut ctx.accounts.challenge,
        &ctx.accounts.challenger,
        &ctx.accounts.system_program,
        ctx.bumps.challenge,
    )
}

fn execute_challenge_task<'info>(
    task: &mut Account<'info, Task>,
    global: &Account<'info, GlobalState>,
    challenge: &mut Account<'info, Challenge>,
    challenger: &Signer<'info>,
    system_program: &Program<'info, System>,
    challenge_bump: u8,
) -> Result<()> {
    let clock = Clock::get()?;
    let challenger_key = challenger.key();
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
    init_challenge_state(challenge, task, challenger_key, plan, challenge_bump)?;

    // Interactions: transfer bond from challenger to challenge PDA
    system_program::transfer(
        CpiContext::new(
            system_program.to_account_info(),
            system_program::Transfer {
                from: challenger.to_account_info(),
                to: challenge.to_account_info(),
            },
        ),
        bond_lamports,
    )?;
    emit!(TaskChallenged {
        task_id: task.task_id,
        challenger: challenger_key,
        bond_lamports,
        is_client_challenge,
    });
    Ok(())
}

/// Verifies that `challenge_key` is a canonical Challenge PDA for `task_key` —
/// accepting BOTH the new `v2` derivation `[b"challenge_v2", task_key, challenger]`
/// (`CHAIN-5`) AND the legacy derivation `[b"challenge", task_id, challenger]` for
/// any open pre-upgrade disputes.
pub(crate) fn verify_challenge_pda(
    challenge_key: &Pubkey,
    task_key: &Pubkey,
    challenge: &Challenge,
    program_id: &Pubkey,
) -> Result<()> {
    let (v2_pda, v2_bump) = Pubkey::find_program_address(
        &[
            b"challenge_v2",
            task_key.as_ref(),
            challenge.challenger.as_ref(),
        ],
        program_id,
    );
    if *challenge_key == v2_pda && challenge.bump == v2_bump {
        return Ok(());
    }
    let (legacy_pda, legacy_bump) = Pubkey::find_program_address(
        &[
            b"challenge",
            challenge.task_id.to_le_bytes().as_ref(),
            challenge.challenger.as_ref(),
        ],
        program_id,
    );
    if *challenge_key == legacy_pda && challenge.bump == legacy_bump {
        return Ok(());
    }
    err!(ShillbotError::InvalidTaskState)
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

#[derive(Accounts)]
pub struct ChallengeTaskV2<'info> {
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
            b"challenge_v2",
            task.key().as_ref(),
            challenger.key().as_ref(),
        ],
        bump,
    )]
    pub challenge: Account<'info, Challenge>,
    #[account(mut)]
    pub challenger: Signer<'info>,
    pub system_program: Program<'info, System>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chain5_verify_challenge_pda_accepts_v2_and_legacy_and_rejects_mismatched() {
        let program_id = crate::ID;
        let client_a = Pubkey::new_unique();
        let client_b = Pubkey::new_unique();
        let challenger = Pubkey::new_unique();
        let task_id = 42u64;

        let (task_a, _) = Pubkey::find_program_address(
            &[b"task", task_id.to_le_bytes().as_ref(), client_a.as_ref()],
            &program_id,
        );
        let (task_b, _) = Pubkey::find_program_address(
            &[b"task", task_id.to_le_bytes().as_ref(), client_b.as_ref()],
            &program_id,
        );

        let (v2_pda_a, v2_bump_a) = Pubkey::find_program_address(
            &[b"challenge_v2", task_a.as_ref(), challenger.as_ref()],
            &program_id,
        );
        let (v2_pda_b, _) = Pubkey::find_program_address(
            &[b"challenge_v2", task_b.as_ref(), challenger.as_ref()],
            &program_id,
        );
        assert_ne!(
            v2_pda_a, v2_pda_b,
            "v2 challenge PDAs for colliding task_id across clients must be distinct"
        );

        let challenge_v2 = Challenge {
            task_id,
            challenger,
            bond_lamports: 1_000_000,
            is_client_challenge: false,
            created_at: 100,
            resolved: false,
            challenger_won: false,
            task_client: client_a.to_bytes(),
            bump: v2_bump_a,
        };
        assert!(verify_challenge_pda(&v2_pda_a, &task_a, &challenge_v2, &program_id).is_ok());
        // Cross-task v2 PDA MUST reject!
        assert!(verify_challenge_pda(&v2_pda_a, &task_b, &challenge_v2, &program_id).is_err());
        // Wrong bump MUST reject!
        let mut wrong_bump = challenge_v2.clone();
        wrong_bump.bump = v2_bump_a.wrapping_add(1);
        assert!(verify_challenge_pda(&v2_pda_a, &task_a, &wrong_bump, &program_id).is_err());

        // Legacy challenge PDA remains supported for open pre-upgrade disputes.
        let (legacy_pda, legacy_bump) = Pubkey::find_program_address(
            &[
                b"challenge",
                task_id.to_le_bytes().as_ref(),
                challenger.as_ref(),
            ],
            &program_id,
        );
        let challenge_legacy = Challenge {
            bump: legacy_bump,
            ..challenge_v2
        };
        assert!(verify_challenge_pda(&legacy_pda, &task_a, &challenge_legacy, &program_id).is_ok());
        // Arbitrary spoofed pubkey MUST reject!
        assert!(verify_challenge_pda(
            &Pubkey::new_unique(),
            &task_a,
            &challenge_legacy,
            &program_id
        )
        .is_err());
    }
}
