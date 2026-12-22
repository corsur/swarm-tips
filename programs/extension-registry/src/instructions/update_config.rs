use anchor_lang::prelude::*;

use crate::errors::ExtensionRegistryError;
use crate::events::GlobalConfigUpdated;
use crate::state::GlobalState;
use crate::transfers::is_forbidden_pubkey;

/// Pure check + mutation helper for `update_config` (2-step authority proposal +
/// immediate treasury rotation, using zero-key-means-skip convention).
pub(crate) fn apply_update_config(
    global: &mut GlobalState,
    caller: &Pubkey,
    new_authority: Pubkey,
    new_treasury: Pubkey,
) -> Result<()> {
    require_keys_eq!(
        *caller,
        global.authority,
        ExtensionRegistryError::NotAuthority
    );
    require!(
        new_authority != Pubkey::default() || new_treasury != Pubkey::default(),
        ExtensionRegistryError::InvalidAuthority
    );

    if new_treasury != Pubkey::default() {
        require!(
            !is_forbidden_pubkey(&new_treasury),
            ExtensionRegistryError::InvalidTreasury
        );
        global.treasury = new_treasury;
    }

    if new_authority != Pubkey::default() {
        require!(
            !is_forbidden_pubkey(&new_authority),
            ExtensionRegistryError::InvalidAuthority
        );
        global.pending_authority = new_authority;
    }

    Ok(())
}

/// Pure check + mutation helper for 2-step `accept_authority`.
pub(crate) fn apply_accept_authority(global: &mut GlobalState, caller: &Pubkey) -> Result<()> {
    require!(
        global.pending_authority != Pubkey::default(),
        ExtensionRegistryError::NotAuthority
    );
    require_keys_eq!(
        *caller,
        global.pending_authority,
        ExtensionRegistryError::NotAuthority
    );
    global.authority = global.pending_authority;
    global.pending_authority = Pubkey::default();
    Ok(())
}

/// Authority-gated governance rotation (P2-03):
/// - `new_treasury != Pubkey::default()` rotates `GlobalState.treasury` immediately.
/// - `new_authority != Pubkey::default()` sets `GlobalState.pending_authority` for
///   2-step handover via `accept_authority` (eliminating bricked typo transfers).
pub fn update_config(
    ctx: Context<UpdateConfig>,
    new_authority: Pubkey,
    new_treasury: Pubkey,
) -> Result<()> {
    let global = &mut ctx.accounts.global_state;
    apply_update_config(
        global,
        &ctx.accounts.authority.key(),
        new_authority,
        new_treasury,
    )?;

    emit!(GlobalConfigUpdated {
        authority: global.authority,
        pending_authority: global.pending_authority,
        treasury: global.treasury,
    });
    Ok(())
}

/// Completes a pending 2-step authority transfer initiated by `update_config`.
/// Must be signed by `GlobalState.pending_authority`.
pub fn accept_authority(ctx: Context<AcceptAuthority>) -> Result<()> {
    let global = &mut ctx.accounts.global_state;
    apply_accept_authority(global, &ctx.accounts.new_authority.key())?;

    emit!(GlobalConfigUpdated {
        authority: global.authority,
        pending_authority: global.pending_authority,
        treasury: global.treasury,
    });
    Ok(())
}

#[derive(Accounts)]
pub struct UpdateConfig<'info> {
    #[account(
        mut,
        seeds = [b"extension_global"],
        bump = global_state.bump,
    )]
    pub global_state: Account<'info, GlobalState>,
    pub authority: Signer<'info>,
}

#[derive(Accounts)]
pub struct AcceptAuthority<'info> {
    #[account(
        mut,
        seeds = [b"extension_global"],
        bump = global_state.bump,
    )]
    pub global_state: Account<'info, GlobalState>,
    pub new_authority: Signer<'info>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn p2_03_update_config_and_two_step_accept_authority_enforce_auth_and_reject_forbidden_keys() {
        let auth1 = Pubkey::new_unique();
        let auth2 = Pubkey::new_unique();
        let treas1 = Pubkey::new_unique();
        let treas2 = Pubkey::new_unique();
        let intruder = Pubkey::new_unique();

        let mut global = GlobalState {
            authority: auth1,
            treasury: treas1,
            bump: 255,
            pending_authority: Pubkey::default(),
        };

        // Non-authority rejected.
        assert_eq!(
            apply_update_config(&mut global, &intruder, auth2, treas2).unwrap_err(),
            ExtensionRegistryError::NotAuthority.into()
        );

        // No-op (both default) rejected.
        assert_eq!(
            apply_update_config(&mut global, &auth1, Pubkey::default(), Pubkey::default())
                .unwrap_err(),
            ExtensionRegistryError::InvalidAuthority.into()
        );

        // Forbidden program ID as treasury or authority rejected.
        assert_eq!(
            apply_update_config(&mut global, &auth1, Pubkey::default(), crate::ID).unwrap_err(),
            ExtensionRegistryError::InvalidTreasury.into()
        );
        assert_eq!(
            apply_update_config(&mut global, &auth1, crate::ID, Pubkey::default()).unwrap_err(),
            ExtensionRegistryError::InvalidAuthority.into()
        );

        // Accept with no pending authority rejected.
        assert_eq!(
            apply_accept_authority(&mut global, &auth2).unwrap_err(),
            ExtensionRegistryError::NotAuthority.into()
        );

        // Propose auth2 + rotate treasury to treas2.
        apply_update_config(&mut global, &auth1, auth2, treas2).unwrap();
        assert_eq!(
            global.authority, auth1,
            "authority unchanged until accepted"
        );
        assert_eq!(global.pending_authority, auth2);
        assert_eq!(global.treasury, treas2);

        // Wrong caller cannot accept.
        assert_eq!(
            apply_accept_authority(&mut global, &intruder).unwrap_err(),
            ExtensionRegistryError::NotAuthority.into()
        );

        // Pending authority completes rotation.
        apply_accept_authority(&mut global, &auth2).unwrap();
        assert_eq!(global.authority, auth2);
        assert_eq!(global.pending_authority, Pubkey::default());

        // Old authority can no longer rotate.
        assert_eq!(
            apply_update_config(&mut global, &auth1, Pubkey::default(), treas1).unwrap_err(),
            ExtensionRegistryError::NotAuthority.into()
        );
    }
}
