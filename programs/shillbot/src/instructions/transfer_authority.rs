use anchor_lang::prelude::*;

use crate::errors::ShillbotError;
use crate::events::AuthorityTransferred;
use crate::state::GlobalState;

/// Transfers the protocol authority to a new account.
/// Only the current authority can call this instruction.
pub fn transfer_authority(ctx: Context<TransferAuthority>, new_authority: Pubkey) -> Result<()> {
    let global = &ctx.accounts.global_state;

    // Checks: caller is current authority, non-zero, and key-separated from oracle_authority (F1-4/F1-6)
    require!(
        ctx.accounts.authority.key() == global.authority,
        ShillbotError::NotAuthority
    );
    validate_new_authority(new_authority, global.oracle_authority)?;

    let old_authority = global.authority;

    // Effects
    let global = &mut ctx.accounts.global_state;
    global.authority = new_authority;

    // Interactions
    emit!(AuthorityTransferred {
        old_authority,
        new_authority,
    });

    Ok(())
}

/// F1-4/F1-6: New governance authority must be non-zero and strictly separated
/// from `oracle_authority`.
fn validate_new_authority(new_authority: Pubkey, oracle_authority: Pubkey) -> Result<()> {
    require!(
        new_authority != Pubkey::default(),
        ShillbotError::ZeroPubkey
    );
    require!(
        new_authority != oracle_authority,
        ShillbotError::InvalidParameter
    );
    Ok(())
}

#[derive(Accounts)]
pub struct TransferAuthority<'info> {
    #[account(
        mut,
        seeds = [b"shillbot_global"],
        bump = global_state.bump,
    )]
    pub global_state: Account<'info, GlobalState>,
    pub authority: Signer<'info>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f1_6_transfer_authority_enforces_non_zero_and_key_separation() {
        let oracle = Pubkey::new_unique();
        let next_authority = Pubkey::new_unique();

        assert_eq!(
            validate_new_authority(Pubkey::default(), oracle).unwrap_err(),
            ShillbotError::ZeroPubkey.into()
        );
        assert_eq!(
            validate_new_authority(oracle, oracle).unwrap_err(),
            ShillbotError::InvalidParameter.into()
        );
        assert!(validate_new_authority(next_authority, oracle).is_ok());
    }
}
