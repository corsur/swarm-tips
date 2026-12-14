use anchor_lang::prelude::*;

use crate::errors::ShillbotError;
use crate::events::TreasuryUpdated;
use crate::state::GlobalState;

/// Updates the treasury account. Only the authority can call this instruction.
pub fn update_treasury(ctx: Context<UpdateTreasury>, new_treasury: Pubkey) -> Result<()> {
    let global = &ctx.accounts.global_state;

    // Checks: caller is authority, non-zero, and key-separated from oracle_authority (F1-4/F1-6)
    require!(
        ctx.accounts.authority.key() == global.authority,
        ShillbotError::NotAuthority
    );
    validate_new_treasury(new_treasury, global.oracle_authority)?;

    let old_treasury = global.treasury;

    // Effects
    let global = &mut ctx.accounts.global_state;
    global.treasury = new_treasury;

    // Interactions
    emit!(TreasuryUpdated {
        old_treasury,
        new_treasury,
    });

    Ok(())
}

/// F1-4/F1-6: Treasury must be non-zero and strictly separated from `oracle_authority`.
fn validate_new_treasury(new_treasury: Pubkey, oracle_authority: Pubkey) -> Result<()> {
    require!(new_treasury != Pubkey::default(), ShillbotError::ZeroPubkey);
    require!(
        new_treasury != oracle_authority,
        ShillbotError::InvalidParameter
    );
    Ok(())
}

#[derive(Accounts)]
pub struct UpdateTreasury<'info> {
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
    fn f1_6_update_treasury_enforces_non_zero_and_key_separation() {
        let oracle = Pubkey::new_unique();
        let treasury = Pubkey::new_unique();

        assert_eq!(
            validate_new_treasury(Pubkey::default(), oracle).unwrap_err(),
            ShillbotError::ZeroPubkey.into()
        );
        assert_eq!(
            validate_new_treasury(oracle, oracle).unwrap_err(),
            ShillbotError::InvalidParameter.into()
        );
        assert!(validate_new_treasury(treasury, oracle).is_ok());
    }
}
