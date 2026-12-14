use anchor_lang::prelude::*;

use crate::errors::ShillbotError;
use crate::events::OracleAuthorityUpdated;
use crate::state::GlobalState;

/// Updates the oracle authority. Only the protocol authority can call this instruction.
pub fn update_oracle_authority(
    ctx: Context<UpdateOracleAuthority>,
    new_oracle_authority: Pubkey,
) -> Result<()> {
    let global = &ctx.accounts.global_state;

    // Checks: caller is authority, non-zero, and key-separated from authority & treasury (F1-4/F1-6)
    require!(
        ctx.accounts.authority.key() == global.authority,
        ShillbotError::NotAuthority
    );
    validate_new_oracle_authority(new_oracle_authority, global.authority, global.treasury)?;

    let old_oracle_authority = global.oracle_authority;

    // Effects
    let global = &mut ctx.accounts.global_state;
    global.oracle_authority = new_oracle_authority;

    // Interactions
    emit!(OracleAuthorityUpdated {
        old_oracle_authority,
        new_oracle_authority,
    });

    Ok(())
}

/// F1-4/F1-6: Oracle authority must be non-zero and strictly separated from
/// both governance `authority` and fee-collecting `treasury`.
fn validate_new_oracle_authority(
    new_oracle_authority: Pubkey,
    authority: Pubkey,
    treasury: Pubkey,
) -> Result<()> {
    require!(
        new_oracle_authority != Pubkey::default(),
        ShillbotError::ZeroPubkey
    );
    require!(
        new_oracle_authority != authority && new_oracle_authority != treasury,
        ShillbotError::InvalidParameter
    );
    Ok(())
}

#[derive(Accounts)]
pub struct UpdateOracleAuthority<'info> {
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
    fn f1_6_oracle_authority_enforces_non_zero_and_key_separation() {
        let authority = Pubkey::new_unique();
        let treasury = Pubkey::new_unique();
        let dedicated_oracle = Pubkey::new_unique();

        assert_eq!(
            validate_new_oracle_authority(Pubkey::default(), authority, treasury).unwrap_err(),
            ShillbotError::ZeroPubkey.into()
        );
        assert_eq!(
            validate_new_oracle_authority(authority, authority, treasury).unwrap_err(),
            ShillbotError::InvalidParameter.into()
        );
        assert_eq!(
            validate_new_oracle_authority(treasury, authority, treasury).unwrap_err(),
            ShillbotError::InvalidParameter.into()
        );
        assert!(validate_new_oracle_authority(dedicated_oracle, authority, treasury).is_ok());
    }
}
