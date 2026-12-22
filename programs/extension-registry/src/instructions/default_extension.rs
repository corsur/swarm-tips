use anchor_lang::prelude::*;

use crate::errors::ExtensionRegistryError;
use crate::events::ExtensionDefaulted;
use crate::state::{Extension, GlobalState};
use crate::transfers::{close_pda_with_fallback, transfer_lamports};

/// Authority (from `GlobalState`) arbitrates a default: the bond is slashed to
/// the configured treasury and the account closes, returning only the rent to
/// the extender (or to `treasury` if the extender is executable / intrinsically
/// uncreditable so an executable extender can never block slashing, `F-P0-03`).
///
/// CEI: checks (authority/treasury/extender/recipient identity) → no state
/// mutation → interactions (slash bond, then close PDA with fallback).
pub fn default_extension(ctx: Context<DefaultExtension>) -> Result<()> {
    let extension = &ctx.accounts.extension;
    let global = &ctx.accounts.global_state;
    let bond = extension.bond_lamports;

    // Checks
    require!(
        ctx.accounts.authority.key() == global.authority,
        ExtensionRegistryError::NotAuthority
    );
    require!(
        ctx.accounts.treasury.key() == global.treasury,
        ExtensionRegistryError::InvalidTreasury
    );
    require!(
        extension.extender == ctx.accounts.extender.key(),
        ExtensionRegistryError::InvalidExtender
    );
    require!(
        extension.recipient == ctx.accounts.recipient.key(),
        ExtensionRegistryError::InvalidRecipient
    );

    let extender = extension.extender;
    let recipient = extension.recipient;
    let zero_byte_rent_floor = Rent::get()?.minimum_balance(0);

    // Interactions: slash the bond to the treasury, then close the PDA so
    // remaining rent returns to `extender` (or falls back to `treasury` if
    // `extender` is executable / uncreditable).
    let extension_ai = ctx.accounts.extension.to_account_info();
    let treasury_ai = ctx.accounts.treasury.to_account_info();
    let extender_ai = ctx.accounts.extender.to_account_info();
    transfer_lamports(&extension_ai, &treasury_ai, bond)?;
    close_pda_with_fallback(
        &extension_ai,
        &extender_ai,
        &treasury_ai,
        zero_byte_rent_floor,
    )?;

    emit!(ExtensionDefaulted {
        extender,
        recipient,
        bond_lamports_slashed: bond,
    });

    Ok(())
}

#[derive(Accounts)]
pub struct DefaultExtension<'info> {
    #[account(
        mut,
        seeds = [b"extension", extender.key().as_ref(), recipient.key().as_ref()],
        bump = extension.bump,
    )]
    pub extension: Account<'info, Extension>,
    #[account(
        seeds = [b"extension_global"],
        bump = global_state.bump,
    )]
    pub global_state: Account<'info, GlobalState>,
    pub authority: Signer<'info>,
    /// CHECK: receives the slashed bond (and rent fallback if `extender` is
    /// executable/uncreditable); validated against `global_state.treasury`.
    #[account(mut)]
    pub treasury: UncheckedAccount<'info>,
    /// CHECK: receives the returned rent when writable/creditable; validated
    /// against `extension.extender` and used to derive the PDA seed. Emits
    /// `writable: true` in the IDL so standard Anchor clients request a write
    /// lock for normal EOAs, while omitting `ConstraintMut` in the compiled
    /// sBPF runtime so Agave's write-lock demotion on executable accounts cannot
    /// block slashing (`F-P0-03` / `S03-P1-01`).
    #[cfg_attr(feature = "idl-build", account(mut))]
    pub extender: UncheckedAccount<'info>,
    /// CHECK: used only to derive the PDA seed; matched against
    /// `extension.recipient`.
    pub recipient: UncheckedAccount<'info>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use anchor_lang::solana_program::bpf_loader_upgradeable;
    use std::collections::BTreeSet;

    #[test]
    fn f_p0_03_default_extension_try_accounts_accepts_executable_readonly_extender() {
        let authority_key = Pubkey::new_unique();
        let treasury_key = Pubkey::new_unique();
        let extender_key = Pubkey::new_unique();
        let recipient_key = Pubkey::new_unique();
        let (extension_pda, ext_bump) = Pubkey::find_program_address(
            &[b"extension", extender_key.as_ref(), recipient_key.as_ref()],
            &crate::ID,
        );
        let (global_pda, global_bump) =
            Pubkey::find_program_address(&[b"extension_global"], &crate::ID);

        let ext_state = Extension {
            extender: extender_key,
            recipient: recipient_key,
            extension_type: 0,
            bond_lamports: 1_000_000,
            created_at: 1_700_000_000,
            bump: ext_bump,
            unbond_requested_at: 0,
            _reserved: [0u8; 8],
        };
        let mut ext_data = vec![0u8; Extension::SPACE];
        ext_state.try_serialize(&mut &mut ext_data[..]).unwrap();

        let global_state = GlobalState {
            authority: authority_key,
            treasury: treasury_key,
            bump: global_bump,
            pending_authority: Pubkey::default(),
        };
        let mut global_data = vec![0u8; GlobalState::SPACE];
        global_state
            .try_serialize(&mut &mut global_data[..])
            .unwrap();

        let prog_owner = crate::ID;
        let sys_owner = anchor_lang::system_program::ID;
        let mut ext_lamports = 2_678_080u64;
        let mut global_lamports = 1_622_400u64;
        let mut auth_lamports = 1_000_000u64;
        let mut auth_data = vec![];
        let mut treasury_lamports = 5_000_000u64;
        let mut treasury_data = vec![];
        let mut extender_lamports = 1_000_000u64;
        let mut extender_data = vec![1u8; 36];
        let mut recipient_lamports = 1_000_000u64;
        let mut recipient_data = vec![];

        let accounts = vec![
            AccountInfo::new(
                &extension_pda,
                false,
                true,
                &mut ext_lamports,
                &mut ext_data,
                &prog_owner,
                false,
                0,
            ),
            AccountInfo::new(
                &global_pda,
                false,
                false,
                &mut global_lamports,
                &mut global_data,
                &prog_owner,
                false,
                0,
            ),
            AccountInfo::new(
                &authority_key,
                true,
                false,
                &mut auth_lamports,
                &mut auth_data,
                &sys_owner,
                false,
                0,
            ),
            AccountInfo::new(
                &treasury_key,
                false,
                true,
                &mut treasury_lamports,
                &mut treasury_data,
                &sys_owner,
                false,
                0,
            ),
            AccountInfo::new(
                &extender_key,
                false,
                false, // Agave write-lock demotion on executable EOA
                &mut extender_lamports,
                &mut extender_data,
                &bpf_loader_upgradeable::ID,
                true, // executable!
                0,
            ),
            AccountInfo::new(
                &recipient_key,
                false,
                false,
                &mut recipient_lamports,
                &mut recipient_data,
                &sys_owner,
                false,
                0,
            ),
        ];

        let mut slice: &[AccountInfo] = &accounts;
        let mut bumps = DefaultExtensionBumps::default();
        let mut reallocs = BTreeSet::new();
        let parsed =
            DefaultExtension::try_accounts(&crate::ID, &mut slice, &[], &mut bumps, &mut reallocs);
        assert!(
            parsed.is_ok(),
            "DefaultExtension::try_accounts must accept executable read-only extender: {:?}",
            parsed.err()
        );
    }
}
