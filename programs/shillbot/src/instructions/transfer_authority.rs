use anchor_lang::prelude::*;

use crate::errors::ShillbotError;
use crate::events::{AuthorityProposed, AuthorityTransferred};
use crate::instructions::set_payout_to::is_forbidden_payout_pubkey;
use crate::state::{GlobalState, PendingAuthority};

/// Deprecated 1-step authority transfer (`CHAIN-10`).
/// Always rejects with `AuthorityTransferRequiresTwoStep` so governance rotation
/// must complete the 2-step `propose_authority` -> `accept_authority` handshake.
pub fn transfer_authority(ctx: Context<TransferAuthority>, new_authority: Pubkey) -> Result<()> {
    let global = &ctx.accounts.global_state;
    require!(
        ctx.accounts.authority.key() == global.authority,
        ShillbotError::NotAuthority
    );
    let _ = new_authority;
    err!(ShillbotError::AuthorityTransferRequiresTwoStep)
}

/// Step 1 of 2-step governance authority transfer (`CHAIN-10`).
/// Current authority proposes `new_authority` into the companion `PendingAuthority`
/// PDA (`[b"pending_authority"]`, zero resize of live 227-byte `GlobalState`).
/// Passing `Pubkey::default()` cancels any pending proposal.
pub fn propose_authority(ctx: Context<ProposeAuthority>, new_authority: Pubkey) -> Result<()> {
    let global = &ctx.accounts.global_state;
    require!(
        ctx.accounts.authority.key() == global.authority,
        ShillbotError::NotAuthority
    );
    if new_authority != Pubkey::default() {
        validate_proposed_authority(
            new_authority,
            global.authority,
            global.oracle_authority,
            global.treasury,
        )?;
    }

    let pending = &mut ctx.accounts.pending_authority;
    pending.pending_authority = new_authority;
    pending.bump = ctx.bumps.pending_authority;

    emit!(AuthorityProposed {
        current_authority: global.authority,
        pending_authority: new_authority,
    });
    Ok(())
}

/// Step 2 of 2-step governance authority transfer (`CHAIN-10`).
/// The proposed `new_authority` must sign to prove key possession and accept
/// governance, re-checking key separation and non-executable invariants.
pub fn accept_authority(ctx: Context<AcceptAuthority>) -> Result<()> {
    let pending = &ctx.accounts.pending_authority;
    let new_authority_key = ctx.accounts.new_authority.key();
    require!(
        pending.pending_authority != Pubkey::default()
            && pending.pending_authority == new_authority_key,
        ShillbotError::NotAuthority
    );
    require!(
        !ctx.accounts.new_authority.to_account_info().executable,
        ShillbotError::InvalidParameter
    );
    let global = &ctx.accounts.global_state;
    validate_accepted_authority(new_authority_key, global.oracle_authority, global.treasury)?;

    let old_authority = global.authority;
    let global = &mut ctx.accounts.global_state;
    global.authority = new_authority_key;
    ctx.accounts.pending_authority.pending_authority = Pubkey::default();

    emit!(AuthorityTransferred {
        old_authority,
        new_authority: new_authority_key,
    });
    Ok(())
}

/// F1-4/F1-6/CHAIN-10: Proposed governance authority must be non-zero, non-forbidden,
/// distinct from current authority, and strictly separated from `oracle_authority`
/// and `treasury`.
fn validate_proposed_authority(
    new_authority: Pubkey,
    current_authority: Pubkey,
    oracle_authority: Pubkey,
    treasury: Pubkey,
) -> Result<()> {
    validate_accepted_authority(new_authority, oracle_authority, treasury)?;
    require!(
        new_authority != current_authority,
        ShillbotError::InvalidParameter
    );
    Ok(())
}

fn validate_accepted_authority(
    new_authority: Pubkey,
    oracle_authority: Pubkey,
    treasury: Pubkey,
) -> Result<()> {
    require!(
        new_authority != Pubkey::default(),
        ShillbotError::ZeroPubkey
    );
    require!(
        !is_forbidden_payout_pubkey(&new_authority),
        ShillbotError::InvalidParameter
    );
    require!(
        new_authority != oracle_authority && new_authority != treasury,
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

#[derive(Accounts)]
pub struct ProposeAuthority<'info> {
    #[account(
        seeds = [b"shillbot_global"],
        bump = global_state.bump,
    )]
    pub global_state: Account<'info, GlobalState>,
    #[account(
        init_if_needed,
        payer = authority,
        space = PendingAuthority::SPACE,
        seeds = [b"pending_authority"],
        bump,
    )]
    pub pending_authority: Account<'info, PendingAuthority>,
    #[account(mut)]
    pub authority: Signer<'info>,
    pub system_program: Program<'info, System>,
}

#[derive(Accounts)]
pub struct AcceptAuthority<'info> {
    #[account(
        mut,
        seeds = [b"shillbot_global"],
        bump = global_state.bump,
    )]
    pub global_state: Account<'info, GlobalState>,
    #[account(
        mut,
        seeds = [b"pending_authority"],
        bump = pending_authority.bump,
    )]
    pub pending_authority: Account<'info, PendingAuthority>,
    pub new_authority: Signer<'info>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f1_6_and_chain10_two_step_authority_enforces_non_zero_forbidden_and_key_separation() {
        let current = Pubkey::new_unique();
        let oracle = Pubkey::new_unique();
        let treasury = Pubkey::new_unique();
        let next_authority = Pubkey::new_unique();

        assert_eq!(PendingAuthority::SPACE, 41);
        assert_eq!(GlobalState::SPACE, 227);

        assert_eq!(
            validate_proposed_authority(Pubkey::default(), current, oracle, treasury).unwrap_err(),
            ShillbotError::ZeroPubkey.into()
        );
        assert_eq!(
            validate_proposed_authority(current, current, oracle, treasury).unwrap_err(),
            ShillbotError::InvalidParameter.into()
        );
        assert_eq!(
            validate_proposed_authority(oracle, current, oracle, treasury).unwrap_err(),
            ShillbotError::InvalidParameter.into()
        );
        assert_eq!(
            validate_proposed_authority(treasury, current, oracle, treasury).unwrap_err(),
            ShillbotError::InvalidParameter.into()
        );
        assert_eq!(
            validate_proposed_authority(crate::ID, current, oracle, treasury).unwrap_err(),
            ShillbotError::InvalidParameter.into()
        );
        assert!(validate_proposed_authority(next_authority, current, oracle, treasury).is_ok());
        assert!(validate_accepted_authority(next_authority, oracle, treasury).is_ok());
    }
}
