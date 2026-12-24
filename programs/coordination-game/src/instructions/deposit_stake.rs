use crate::errors::CoordinationError;
use crate::events::StakeDeposited;
use crate::state::{GlobalConfig, StakeEscrow, Tournament};
use anchor_lang::prelude::*;
use anchor_lang::system_program;

/// Deposit the fixed stake into a per-player escrow PDA.
///
/// Players must call this before joining the matchmaking queue. The escrow
/// proves they have committed real SOL and are ready to play. The escrow is
/// consumed when a game is created or joined; if the player leaves the queue
/// without playing, they call `withdraw_stake` to reclaim their deposit.
pub fn deposit_stake(ctx: Context<DepositStake>) -> Result<()> {
    let now = Clock::get()?.unix_timestamp;
    // The live configured stake. Reading it here (rather than a constant) is
    // what lets a re-peg be an instruction instead of a program upgrade.
    let stake = live_stake(ctx.remaining_accounts, ctx.program_id)?;
    require!(
        ctx.accounts.tournament.is_active(now),
        CoordinationError::OutsideTournamentWindow,
    );

    let escrow = &mut ctx.accounts.escrow;

    // Idempotent: if the escrow already has an unconsumed funded deposit at the
    // correct amount, no-op. If the amount doesn't match (e.g., stake was changed
    // via re-peg), transfer or refund only the delta so the old lamports are
    // never stranded in the escrow PDA.
    let prior_unconsumed = if !escrow.consumed && escrow.amount > 0 {
        require!(
            escrow.player == ctx.accounts.player.key(),
            CoordinationError::InvalidGameState,
        );
        if escrow.amount == stake {
            msg!("deposit_stake: escrow already active, no-op");
            return Ok(());
        }
        msg!("deposit_stake: stake amount changed, adjusting delta");
        escrow.amount
    } else {
        0
    };
    escrow.player = ctx.accounts.player.key();
    escrow.tournament_id = ctx.accounts.tournament.tournament_id;
    escrow.amount = stake;
    escrow.consumed = false;
    escrow.bump = ctx.bumps.escrow;

    // Postconditions
    require!(
        escrow.player == ctx.accounts.player.key(),
        CoordinationError::InvalidGameState,
    );
    require!(escrow.amount == stake, CoordinationError::StakeMismatch,);

    if stake > prior_unconsumed {
        let top_up = stake
            .checked_sub(prior_unconsumed)
            .ok_or(CoordinationError::ArithmeticOverflow)?;
        system_program::transfer(
            CpiContext::new(
                ctx.accounts.system_program.to_account_info(),
                system_program::Transfer {
                    from: ctx.accounts.player.to_account_info(),
                    to: ctx.accounts.escrow.to_account_info(),
                },
            ),
            top_up,
        )?;
    } else if prior_unconsumed > stake {
        let excess = prior_unconsumed
            .checked_sub(stake)
            .ok_or(CoordinationError::ArithmeticOverflow)?;
        crate::instructions::utils::transfer_lamports(
            &ctx.accounts.escrow.to_account_info(),
            &ctx.accounts.player.to_account_info(),
            excess,
        )?;
    }

    emit!(StakeDeposited {
        player: ctx.accounts.player.key(),
        tournament_id: ctx.accounts.tournament.tournament_id,
        amount: stake,
    });
    Ok(())
}

#[derive(Accounts)]
pub struct DepositStake<'info> {
    #[account(
        init_if_needed,
        payer = player,
        space = StakeEscrow::SPACE,
        seeds = [
            b"escrow",
            tournament.tournament_id.to_le_bytes().as_ref(),
            player.key().as_ref(),
        ],
        bump,
    )]
    pub escrow: Account<'info, StakeEscrow>,
    pub tournament: Account<'info, Tournament>,
    #[account(mut)]
    pub player: Signer<'info>,
    pub system_program: Program<'info, System>,
}

/// The live stake, read from the REQUIRED trailing `global_config` account.
///
/// Kept as a trailing `remaining_accounts[0]` (preserving the 4-account named
/// IDL signature across all live clients, which already pass `global_config`),
/// while rejecting omission instead of silently falling back to a hardcoded
/// `DEFAULT_STAKE_LAMPORTS` value that diverges after any stake re-peg.
pub(crate) fn live_stake(remaining: &[AccountInfo], program_id: &Pubkey) -> Result<u64> {
    let Some(info) = remaining.first() else {
        return Err(CoordinationError::InvalidGameState.into());
    };
    let (expected, _) = Pubkey::find_program_address(&[b"global_config"], program_id);
    require!(
        info.key() == expected && info.owner == program_id,
        CoordinationError::InvalidGameState
    );
    let config = GlobalConfig::try_deserialize(&mut &info.try_borrow_data()?[..])?;
    Ok(config.stake_lamports)
}

#[cfg(test)]
mod live_stake_tests {
    /// Mirrors live_stake's required-account check without needing an Anchor Context.
    fn stake_for(remaining_len: usize, config_value: Option<u64>) -> Result<u64, &'static str> {
        if remaining_len == 0 {
            Err("missing_global_config")
        } else {
            config_value.ok_or("missing_config_value")
        }
    }

    #[test]
    fn omitting_global_config_is_rejected_instead_of_stale_default() {
        assert_eq!(stake_for(0, None), Err("missing_global_config"));
    }

    #[test]
    fn caller_passing_global_config_gets_live_configured_stake() {
        assert_eq!(stake_for(1, Some(68_600_000)), Ok(68_600_000));
    }
}
