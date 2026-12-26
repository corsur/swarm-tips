use anchor_lang::prelude::*;

use crate::errors::ShillbotError;
use crate::events::TreasuryUpdated;
use crate::instructions::set_payout_to::is_forbidden_payout_pubkey;
use crate::state::GlobalState;

/// Updates the treasury account. Only the authority can call this instruction.
pub fn update_treasury(ctx: Context<UpdateTreasury>, new_treasury: Pubkey) -> Result<()> {
    let global = &ctx.accounts.global_state;

    // Checks: caller is authority, non-zero, non-forbidden, and key-separated from
    // both `authority` and `oracle_authority` (F1-4/F1-6/L-02).
    require!(
        ctx.accounts.authority.key() == global.authority,
        ShillbotError::NotAuthority
    );
    validate_new_treasury(new_treasury, global.authority, global.oracle_authority)?;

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

/// F1-4/F1-6/L-02: Treasury must be non-zero, non-forbidden, and strictly separated
/// from both governance `authority` and `oracle_authority` (symmetric with
/// `transfer_authority.rs` and `update_oracle_authority.rs`).
fn validate_new_treasury(
    new_treasury: Pubkey,
    authority: Pubkey,
    oracle_authority: Pubkey,
) -> Result<()> {
    require!(new_treasury != Pubkey::default(), ShillbotError::ZeroPubkey);
    require!(
        !is_forbidden_payout_pubkey(&new_treasury),
        ShillbotError::InvalidParameter
    );
    require!(
        new_treasury != authority && new_treasury != oracle_authority,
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
    fn f1_6_and_l02_update_treasury_enforces_non_zero_forbidden_and_key_separation() {
        let authority = Pubkey::new_unique();
        let oracle = Pubkey::new_unique();
        let treasury = Pubkey::new_unique();

        assert_eq!(
            validate_new_treasury(Pubkey::default(), authority, oracle).unwrap_err(),
            ShillbotError::ZeroPubkey.into()
        );
        assert_eq!(
            validate_new_treasury(crate::ID, authority, oracle).unwrap_err(),
            ShillbotError::InvalidParameter.into()
        );
        assert_eq!(
            validate_new_treasury(authority, authority, oracle).unwrap_err(),
            ShillbotError::InvalidParameter.into()
        );
        assert_eq!(
            validate_new_treasury(oracle, authority, oracle).unwrap_err(),
            ShillbotError::InvalidParameter.into()
        );
        assert!(validate_new_treasury(treasury, authority, oracle).is_ok());
    }
}
