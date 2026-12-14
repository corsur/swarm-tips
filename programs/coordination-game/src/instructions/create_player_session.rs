use crate::events::SessionCreated;
use crate::state::{SessionAuthority, SESSION_DURATION_SECONDS};
use anchor_lang::prelude::*;

/// Create a session authority PDA so the player can delegate transaction
/// signing to an ephemeral session key for the next 24 hours. A small SOL
/// amount is transferred to the session PDA to fund transaction fees.
pub fn create_player_session(ctx: Context<CreatePlayerSession>) -> Result<()> {
    validate_session_key(&ctx.accounts.player.key(), &ctx.accounts.session_key.key())?;

    let now = Clock::get()?.unix_timestamp;
    let expires_at = now
        .checked_add(SESSION_DURATION_SECONDS)
        .ok_or(crate::errors::CoordinationError::ArithmeticOverflow)?;

    let session = &mut ctx.accounts.session_authority;
    session.player = ctx.accounts.player.key();
    session.session_key = ctx.accounts.session_key.key();
    session.expires_at = expires_at;
    session.bump = ctx.bumps.session_authority;

    // Postconditions
    require!(
        session.player == ctx.accounts.player.key(),
        crate::errors::CoordinationError::SessionPlayerMismatch,
    );
    require!(
        session.session_key == ctx.accounts.session_key.key(),
        crate::errors::CoordinationError::SessionSignerMismatch,
    );

    emit!(SessionCreated {
        player: ctx.accounts.player.key(),
        session_key: ctx.accounts.session_key.key(),
        expires_at,
    });
    Ok(())
}

/// F1-11: Reject the zero pubkey or self-delegation (`session_key == player`).
fn validate_session_key(player: &Pubkey, session_key: &Pubkey) -> Result<()> {
    require!(
        *session_key != Pubkey::default() && *session_key != *player,
        crate::errors::CoordinationError::SessionSignerMismatch,
    );
    Ok(())
}

#[derive(Accounts)]
pub struct CreatePlayerSession<'info> {
    #[account(
        init,
        payer = player,
        space = SessionAuthority::SPACE,
        seeds = [
            b"game_session",
            player.key().as_ref(),
            session_key.key().as_ref(),
        ],
        bump,
    )]
    pub session_authority: Account<'info, SessionAuthority>,
    #[account(mut)]
    pub player: Signer<'info>,
    /// The ephemeral session keypair's public key. Not required to sign here;
    /// the player is authorizing this key to act on their behalf.
    /// CHECK: This is the session public key provided by the player. No data
    /// is read from this account; it is only used for its key in PDA derivation.
    pub session_key: UncheckedAccount<'info>,
    pub system_program: Program<'info, System>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::errors::CoordinationError;

    #[test]
    fn f1_11_session_key_rejects_default_and_self_and_accepts_distinct_key() {
        let player = Pubkey::new_unique();
        let distinct = Pubkey::new_unique();

        assert_eq!(
            validate_session_key(&player, &Pubkey::default()).unwrap_err(),
            CoordinationError::SessionSignerMismatch.into()
        );
        assert_eq!(
            validate_session_key(&player, &player).unwrap_err(),
            CoordinationError::SessionSignerMismatch.into()
        );
        assert!(validate_session_key(&player, &distinct).is_ok());
    }
}
