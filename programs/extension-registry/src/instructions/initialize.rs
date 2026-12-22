use anchor_lang::prelude::*;
use anchor_lang::solana_program::bpf_loader_upgradeable;

use crate::errors::ExtensionRegistryError;
use crate::events::GlobalInitialized;
use crate::state::GlobalState;
use crate::transfers::is_forbidden_pubkey;

/// Header byte length of `UpgradeableLoaderState::ProgramData`:
/// 4-byte discriminant (`3`) + 8-byte slot + 1-byte Option tag + 32-byte authority.
const PROGRAM_DATA_HEADER_LEN: usize = 45;
const PROGRAM_DATA_DISCRIMINANT: [u8; 4] = 3u32.to_le_bytes();

/// Verifies that `payer` is authorized to initialize `GlobalState` (P2-03):
/// - On Devnet / Mainnet (`BPFLoaderUpgradeable` deployment), the canonical
///   `ProgramData` PDA (`[crate::ID]` under `bpf_loader_upgradeable::ID`) exists
///   and is owned by `bpf_loader_upgradeable::ID`: `payer` MUST strictly equal
///   `ProgramData.upgrade_authority_address` (preventing front-running `initialize`).
/// - On non-upgradeable localnet / Bankrun test harnesses (`--bpf-program` /
///   `BPFLoader2`), no `ProgramData` account exists (`owner == system_program::ID`
///   and `data_is_empty()`), so initialization remains runnable in tests.
/// - Any other owner, malformed header, or `None` upgrade authority fails closed.
pub(crate) fn verify_initializer_upgrade_authority(
    payer: &Pubkey,
    program_data: &AccountInfo,
) -> Result<()> {
    let (expected_pd, _) =
        Pubkey::find_program_address(&[crate::ID.as_ref()], &bpf_loader_upgradeable::ID);
    require_keys_eq!(
        program_data.key(),
        expected_pd,
        ExtensionRegistryError::NotAuthority
    );

    if program_data.owner == &bpf_loader_upgradeable::ID {
        let data = program_data.try_borrow_data()?;
        require!(
            data.len() >= PROGRAM_DATA_HEADER_LEN,
            ExtensionRegistryError::NotAuthority
        );
        require!(
            data[..4] == PROGRAM_DATA_DISCRIMINANT,
            ExtensionRegistryError::NotAuthority
        );
        // Byte 12 is the bincode Option<Pubkey> tag: 1 = Some(pubkey), 0 = None.
        require!(data[12] == 1, ExtensionRegistryError::NotAuthority);
        let mut auth_bytes = [0u8; 32];
        auth_bytes.copy_from_slice(&data[13..45]);
        let upgrade_authority = Pubkey::new_from_array(auth_bytes);
        require_keys_eq!(
            *payer,
            upgrade_authority,
            ExtensionRegistryError::NotAuthority
        );
        return Ok(());
    }

    if program_data.owner == &anchor_lang::system_program::ID && program_data.data_is_empty() {
        return Ok(());
    }

    Err(error!(ExtensionRegistryError::NotAuthority))
}

/// One-time setup: record the authority (default arbiter) and treasury
/// (slashed-bond sink). `init` makes this idempotent-once, and on upgradeable
/// deployments `payer` MUST match `ProgramData.upgrade_authority_address`.
pub fn initialize(ctx: Context<Initialize>, authority: Pubkey, treasury: Pubkey) -> Result<()> {
    // Checks
    verify_initializer_upgrade_authority(
        &ctx.accounts.payer.key(),
        &ctx.accounts.program_data.to_account_info(),
    )?;
    require!(
        !is_forbidden_pubkey(&authority),
        ExtensionRegistryError::InvalidAuthority
    );
    require!(
        !is_forbidden_pubkey(&treasury),
        ExtensionRegistryError::InvalidTreasury
    );

    // Effects
    let global = &mut ctx.accounts.global_state;
    global.authority = authority;
    global.treasury = treasury;
    global.bump = ctx.bumps.global_state;
    global.pending_authority = Pubkey::default();

    emit!(GlobalInitialized {
        authority,
        treasury
    });
    Ok(())
}

#[derive(Accounts)]
pub struct Initialize<'info> {
    #[account(
        init,
        payer = payer,
        space = GlobalState::SPACE,
        seeds = [b"extension_global"],
        bump,
    )]
    pub global_state: Account<'info, GlobalState>,
    #[account(mut)]
    pub payer: Signer<'info>,
    pub system_program: Program<'info, System>,
    /// CHECK: Canonical BPFLoaderUpgradeable `ProgramData` PDA (`[crate::ID]`).
    /// Validated in `verify_initializer_upgrade_authority` so devnet/mainnet
    /// deployments enforce `payer == upgrade_authority_address` while localnet /
    /// Bankrun (`BPFLoader2`, empty System-owned account) continues to work.
    #[account(
        seeds = [crate::ID.as_ref()],
        bump,
        seeds::program = anchor_lang::solana_program::bpf_loader_upgradeable::ID,
    )]
    pub program_data: UncheckedAccount<'info>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_program_data_bytes(upgrade_authority: Option<Pubkey>) -> Vec<u8> {
        let mut buf = vec![0u8; 64];
        buf[..4].copy_from_slice(&PROGRAM_DATA_DISCRIMINANT);
        buf[4..12].copy_from_slice(&123_456u64.to_le_bytes());
        if let Some(auth) = upgrade_authority {
            buf[12] = 1;
            buf[13..45].copy_from_slice(auth.as_ref());
        } else {
            buf[12] = 0;
        }
        buf
    }

    #[test]
    fn p2_03_verify_initializer_upgrade_authority_enforces_program_data_and_allows_localnet() {
        let (canonical_pd, _) =
            Pubkey::find_program_address(&[crate::ID.as_ref()], &bpf_loader_upgradeable::ID);
        let deployer = Pubkey::new_unique();
        let attacker = Pubkey::new_unique();
        let loader_owner = bpf_loader_upgradeable::ID;
        let sys_owner = anchor_lang::system_program::ID;

        // 1) Upgradeable deployment: matching upgrade authority succeeds.
        let mut lamports = 10_000_000u64;
        let mut data = make_program_data_bytes(Some(deployer));
        let pd_info = AccountInfo::new(
            &canonical_pd,
            false,
            false,
            &mut lamports,
            &mut data,
            &loader_owner,
            false,
            0,
        );
        assert!(verify_initializer_upgrade_authority(&deployer, &pd_info).is_ok());

        // 2) Upgradeable deployment: attacker front-running initialize MUST fail.
        assert_eq!(
            verify_initializer_upgrade_authority(&attacker, &pd_info).unwrap_err(),
            ExtensionRegistryError::NotAuthority.into()
        );

        // 3) Immutable upgradeable program (`upgrade_authority = None`): MUST fail.
        let mut none_lamports = 10_000_000u64;
        let mut none_data = make_program_data_bytes(None);
        let none_pd = AccountInfo::new(
            &canonical_pd,
            false,
            false,
            &mut none_lamports,
            &mut none_data,
            &loader_owner,
            false,
            0,
        );
        assert_eq!(
            verify_initializer_upgrade_authority(&deployer, &none_pd).unwrap_err(),
            ExtensionRegistryError::NotAuthority.into()
        );

        // 4) Wrong PDA key -> MUST fail.
        let fake_pd_key = Pubkey::new_unique();
        let mut fake_lamports = 0u64;
        let mut fake_data = vec![];
        let fake_pd = AccountInfo::new(
            &fake_pd_key,
            false,
            false,
            &mut fake_lamports,
            &mut fake_data,
            &sys_owner,
            false,
            0,
        );
        assert_eq!(
            verify_initializer_upgrade_authority(&deployer, &fake_pd).unwrap_err(),
            ExtensionRegistryError::NotAuthority.into()
        );

        // 5) Non-upgradeable Bankrun / `--bpf-program` (empty System-owned canonical PDA) -> allowed.
        let mut empty_lamports = 0u64;
        let mut empty_data = vec![];
        let empty_pd = AccountInfo::new(
            &canonical_pd,
            false,
            false,
            &mut empty_lamports,
            &mut empty_data,
            &sys_owner,
            false,
            0,
        );
        assert!(verify_initializer_upgrade_authority(&deployer, &empty_pd).is_ok());

        // 6) Spoofed non-loader program owner -> MUST fail.
        let bogus_owner = Pubkey::new_unique();
        let mut bogus_lamports = 1_000_000u64;
        let mut bogus_data = vec![0u8; 64];
        let bogus_pd = AccountInfo::new(
            &canonical_pd,
            false,
            false,
            &mut bogus_lamports,
            &mut bogus_data,
            &bogus_owner,
            false,
            0,
        );
        assert_eq!(
            verify_initializer_upgrade_authority(&deployer, &bogus_pd).unwrap_err(),
            ExtensionRegistryError::NotAuthority.into()
        );
    }
}
