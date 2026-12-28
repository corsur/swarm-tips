use anchor_lang::prelude::*;

use crate::errors::ShillbotError;
use crate::events::AgentStateClosed;
use crate::state::AgentState;

/// Allows an unused agent to close their AgentState PDA and reclaim rent (~0.001 SOL).
/// Matches `ClientState` permanence once used (`ISA-CHAIN-4`): only permitted when the
/// agent has never claimed a task (`total_tasks_claimed == 0`), has no active claims
/// (`claimed_count == 0`), no lost challenges (`total_challenges_lost == 0`), and no
/// active strike cooldown (`T1-07`), preventing close-and-recreate cycles between
/// `submit_work` and `verify_task*`/`resolve_challenge` that would wipe strike cooldowns
/// or permanent `total_challenges_lost` records.
pub fn close_agent_state(ctx: Context<CloseAgentState>) -> Result<()> {
    let now = Clock::get()?.unix_timestamp;
    validate_close_agent_state(&ctx.accounts.agent_state, &ctx.accounts.agent.key(), now)?;

    // Effects: account closed by Anchor `close` constraint

    // Interactions: emit event
    emit!(AgentStateClosed {
        agent: ctx.accounts.agent.key(),
    });

    Ok(())
}

pub(crate) fn validate_close_agent_state(
    agent_state: &AgentState,
    agent_key: &Pubkey,
    now: i64,
) -> Result<()> {
    shillbot_core::plan_close_agent_state(
        agent_state.to_core_state(),
        agent_state.agent == *agent_key,
        now,
    )
    .map_err(|err| error!(ShillbotError::from(err)))
}

#[derive(Accounts)]
pub struct CloseAgentState<'info> {
    #[account(
        mut,
        close = agent,
        seeds = [b"agent_state", agent.key().as_ref()],
        bump = agent_state.bump,
    )]
    pub agent_state: Account<'info, AgentState>,
    #[account(mut)]
    pub agent: Signer<'info>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_unused_agent_state(agent: Pubkey) -> AgentState {
        AgentState {
            agent,
            claimed_count: 0,
            total_completed: 0,
            total_earned: 0,
            total_score_sum: 0,
            total_tasks_claimed: 0,
            total_challenges_lost: 0,
            last_strike_at: 0,
            bump: 255,
        }
    }

    #[test]
    fn close_agent_state_blocks_used_agents_and_active_strike_cooldown_while_allowing_unused_after_expiry(
    ) {
        let agent = Pubkey::new_unique();
        let mut unused = sample_unused_agent_state(agent);
        assert!(validate_close_agent_state(&unused, &agent, 1_000).is_ok());

        // Struck at t = 1000: closing during the 60s cooldown must revert (T1-07).
        unused.last_strike_at = 1_000;
        assert!(validate_close_agent_state(&unused, &agent, 1_000).is_err());
        assert!(validate_close_agent_state(
            &unused,
            &agent,
            1_000 + crate::constants::SCORE_ZERO_COOLDOWN_SECONDS - 1
        )
        .is_err());

        // Once the cooldown expires, an unused agent (total_tasks_claimed == 0) may close.
        assert!(validate_close_agent_state(
            &unused,
            &agent,
            1_000 + crate::constants::SCORE_ZERO_COOLDOWN_SECONDS
        )
        .is_ok());

        // ISA-CHAIN-4: once an agent has claimed any task (total_tasks_claimed > 0),
        // AgentState is permanent (matching ClientState) even with claimed_count == 0,
        // total_challenges_lost == 0, and last_strike_at == 0.
        let used = AgentState {
            total_tasks_claimed: 1,
            total_completed: 1,
            total_earned: 1_000_000,
            total_score_sum: 1_000_000,
            last_strike_at: 0,
            ..unused
        };
        assert!(validate_close_agent_state(&used, &agent, 1_000).is_err());
        assert!(validate_close_agent_state(&used, &agent, 10_000_000).is_err());
    }
}
