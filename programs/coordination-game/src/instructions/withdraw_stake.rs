use crate::errors::CoordinationError;
use crate::events::StakeWithdrawn;
use crate::state::StakeEscrow;
use anchor_lang::prelude::*;

/// Allow a player to reclaim their unconsumed escrow deposit, OR close an
/// already-consumed `StakeEscrow` PDA to reclaim rent (`LOW-02`).
///
/// When `escrow.consumed == true`, the staked lamports were already transferred
/// to the game PDA at `create_game` / `join_game`; skipping the `amount > 0`
/// check lets Anchor's `close = player` return the PDA's rent-exempt lamports
/// and emit `amount: 0`.
pub fn withdraw_stake(ctx: Context<WithdrawStake>) -> Result<()> {
    let escrow = &ctx.accounts.escrow;

    // Capture values before the account is closed by Anchor
    let tournament_id = escrow.tournament_id;
    let amount = resolve_withdraw_amount(escrow)?;

    // Effects + Interactions: Anchor `close = player` constraint handles
    // closing the account and transferring all remaining lamports to the player.

    emit!(StakeWithdrawn {
        wallet: ctx.accounts.player.key(),
        tournament_id,
        amount,
    });

    Ok(())
}

/// Pure check + event-amount resolver for `withdraw_stake`:
/// - `consumed == true`: rent-only close (`amount = 0`, skipping `amount > 0`),
/// - `consumed == false`: requires `amount > 0` and emits `escrow.amount`.
fn resolve_withdraw_amount(escrow: &StakeEscrow) -> Result<u64> {
    if escrow.consumed {
        return Ok(0);
    }
    require!(escrow.amount > 0, CoordinationError::StakeMismatch);
    Ok(escrow.amount)
}

#[derive(Accounts)]
pub struct WithdrawStake<'info> {
    #[account(
        mut,
        seeds = [
            b"escrow",
            escrow.tournament_id.to_le_bytes().as_ref(),
            player.key().as_ref(),
        ],
        bump = escrow.bump,
        has_one = player @ CoordinationError::InvalidGameState,
        close = player,
    )]
    pub escrow: Account<'info, StakeEscrow>,
    #[account(mut)]
    pub player: Signer<'info>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::DEFAULT_STAKE_LAMPORTS;

    #[test]
    fn consumed_escrow_is_rejected_by_validate() {
        let pk = Pubkey::new_unique();
        let escrow = StakeEscrow {
            player: pk,
            tournament_id: 1,
            amount: DEFAULT_STAKE_LAMPORTS,
            consumed: true,
            bump: 255,
        };
        assert!(!escrow.validate_for_game(&pk, 1, DEFAULT_STAKE_LAMPORTS));
    }

    #[test]
    fn unconsumed_escrow_passes_validate() {
        let pk = Pubkey::new_unique();
        let escrow = StakeEscrow {
            player: pk,
            tournament_id: 1,
            amount: DEFAULT_STAKE_LAMPORTS,
            consumed: false,
            bump: 255,
        };
        assert!(escrow.validate_for_game(&pk, 1, DEFAULT_STAKE_LAMPORTS));
    }

    #[test]
    fn low02_withdraw_stake_closes_consumed_escrow_for_rent_only() {
        let pk = Pubkey::new_unique();
        let consumed_nonzero = StakeEscrow {
            player: pk,
            tournament_id: 1,
            amount: DEFAULT_STAKE_LAMPORTS,
            consumed: true,
            bump: 255,
        };
        assert_eq!(resolve_withdraw_amount(&consumed_nonzero).unwrap(), 0);

        let consumed_zero = StakeEscrow {
            player: pk,
            tournament_id: 1,
            amount: 0,
            consumed: true,
            bump: 255,
        };
        assert_eq!(resolve_withdraw_amount(&consumed_zero).unwrap(), 0);

        let unconsumed_funded = StakeEscrow {
            player: pk,
            tournament_id: 1,
            amount: DEFAULT_STAKE_LAMPORTS,
            consumed: false,
            bump: 255,
        };
        assert_eq!(
            resolve_withdraw_amount(&unconsumed_funded).unwrap(),
            DEFAULT_STAKE_LAMPORTS
        );

        let unconsumed_empty = StakeEscrow {
            player: pk,
            tournament_id: 1,
            amount: 0,
            consumed: false,
            bump: 255,
        };
        assert_eq!(
            resolve_withdraw_amount(&unconsumed_empty).unwrap_err(),
            CoordinationError::StakeMismatch.into()
        );
    }
}
