use anchor_lang::prelude::*;
use anchor_lang::solana_program::{bpf_loader_upgradeable, sysvar};

use crate::errors::ExtensionCreditError;

/// Transfer lamports out of a PDA owned by this program by directly adjusting
/// lamport balances. Enforces program ownership, distinct accounts, and a
/// writable non-executable destination.
pub fn transfer_lamports(from: &AccountInfo, to: &AccountInfo, amount: u64) -> Result<()> {
    if amount == 0 {
        return Ok(());
    }
    require!(
        *from.owner == crate::ID,
        ExtensionCreditError::InvalidLamportSource
    );
    require_keys_neq!(
        from.key(),
        to.key(),
        ExtensionCreditError::InvalidLamportSource
    );
    require!(
        to.is_writable && !to.executable,
        ExtensionCreditError::InvalidLamportSource
    );

    let from_lamports = from.lamports();
    let to_lamports = to.lamports();

    let new_from = from_lamports
        .checked_sub(amount)
        .ok_or(ExtensionCreditError::ArithmeticOverflow)?;
    let new_to = to_lamports
        .checked_add(amount)
        .ok_or(ExtensionCreditError::ArithmeticOverflow)?;

    **from.try_borrow_mut_lamports()? = new_from;
    **to.try_borrow_mut_lamports()? = new_to;

    Ok(())
}

/// Rejects zero, program IDs, native loaders, builtin programs, and sysvars
/// (covering every non-executable account whose write lock Agave demotes).
pub fn is_forbidden_pubkey(pk: &Pubkey) -> bool {
    const ED25519_ID: Pubkey =
        Pubkey::from_str_const("Ed25519SigVerify111111111111111111111111111");
    const SECP256K1_ID: Pubkey =
        Pubkey::from_str_const("KeccakSecp256k11111111111111111111111111111");
    const BPF_LOADER_ID: Pubkey =
        Pubkey::from_str_const("BPFLoader2111111111111111111111111111111111");
    const BPF_LOADER_DEPRECATED_ID: Pubkey =
        Pubkey::from_str_const("BPFLoader1111111111111111111111111111111111");
    const LOADER_V4_ID: Pubkey =
        Pubkey::from_str_const("LoaderV411111111111111111111111111111111111");
    const COMPUTE_BUDGET_ID: Pubkey =
        Pubkey::from_str_const("ComputeBudget111111111111111111111111111111");
    const CONFIG_ID: Pubkey = Pubkey::from_str_const("Config1111111111111111111111111111111111111");
    const STAKE_ID: Pubkey = Pubkey::from_str_const("Stake11111111111111111111111111111111111111");
    const VOTE_ID: Pubkey = Pubkey::from_str_const("Vote111111111111111111111111111111111111111");
    const ADDRESS_LOOKUP_TABLE_ID: Pubkey =
        Pubkey::from_str_const("AddressLookupTab1e1111111111111111111111111");
    const LAST_RESTART_SLOT_SYSVAR_ID: Pubkey =
        Pubkey::from_str_const("SysvarLastRestartS1ot1111111111111111111111");
    const EPOCH_REWARDS_SYSVAR_ID: Pubkey =
        Pubkey::from_str_const("SysvarEpochRewards1111111111111111111111111");

    *pk == Pubkey::default()
        || *pk == crate::ID
        || *pk == extension_registry::ID
        || *pk == anchor_lang::system_program::ID
        || *pk == sysvar::clock::ID
        || *pk == sysvar::rent::ID
        || *pk == sysvar::slot_hashes::ID
        || *pk == sysvar::instructions::ID
        || *pk == sysvar::epoch_schedule::ID
        || *pk == sysvar::stake_history::ID
        || *pk == sysvar::recent_blockhashes::ID
        || *pk == sysvar::fees::ID
        || *pk == sysvar::rewards::ID
        || *pk == sysvar::slot_history::ID
        || *pk == LAST_RESTART_SLOT_SYSVAR_ID
        || *pk == EPOCH_REWARDS_SYSVAR_ID
        || *pk == ED25519_ID
        || *pk == SECP256K1_ID
        || *pk == BPF_LOADER_ID
        || *pk == BPF_LOADER_DEPRECATED_ID
        || *pk == LOADER_V4_ID
        || *pk == COMPUTE_BUDGET_ID
        || *pk == CONFIG_ID
        || *pk == STAKE_ID
        || *pk == VOTE_ID
        || *pk == ADDRESS_LOOKUP_TABLE_ID
        || *pk == bpf_loader_upgradeable::ID
}

/// Returns `true` iff `dest` can never accept direct lamport credits (executable
/// or Agave-demoted builtin/sysvar).
pub fn is_permanently_uncreditable(dest: &AccountInfo) -> bool {
    dest.executable || is_forbidden_pubkey(&dest.key())
}

/// Returns `true` iff `dest` is a 0-byte System-owned account (subject to
/// Solana's 0-byte rent-exempt floor on credit).
pub fn is_empty_system_account(dest: &AccountInfo) -> bool {
    dest.owner == &anchor_lang::system_program::ID && dest.data_is_empty()
}

/// Validates an optional `[extension_global, treasury]` pair in `remaining_accounts`
/// for redirecting uncreditable executable payouts/surplus to the canonical
/// `extension-registry` treasury (`F-P0-04` / `S03-P0-01`).
///
/// Returns `Ok(None)` when `remaining_accounts` is empty (standard 3-account ABI),
/// or `Ok(Some(1))` (the index of the verified writable non-executable treasury).
pub fn resolve_optional_registry_treasury(
    remaining_accounts: &[AccountInfo],
) -> Result<Option<usize>> {
    if remaining_accounts.is_empty() {
        return Ok(None);
    }
    require!(
        remaining_accounts.len() >= 2 && remaining_accounts.len() <= 4,
        ExtensionCreditError::InvalidLamportSource
    );
    let global_ai = &remaining_accounts[0];
    let treasury_ai = &remaining_accounts[1];

    let (expected_global, _) =
        Pubkey::find_program_address(&[b"extension_global"], &extension_registry::ID);
    require_keys_eq!(
        global_ai.key(),
        expected_global,
        ExtensionCreditError::InvalidLamportSource
    );
    require!(
        *global_ai.owner == extension_registry::ID,
        ExtensionCreditError::InvalidLamportSource
    );

    let expected_treasury = {
        let data = global_ai.try_borrow_data()?;
        let mut slice: &[u8] = &data;
        let global = extension_registry::state::GlobalState::try_deserialize(&mut slice)
            .map_err(|_| error!(ExtensionCreditError::InvalidLamportSource))?;
        global.treasury
    };

    require_keys_eq!(
        treasury_ai.key(),
        expected_treasury,
        ExtensionCreditError::InvalidLamportSource
    );
    require!(
        treasury_ai.is_writable && !is_permanently_uncreditable(treasury_ai),
        ExtensionCreditError::InvalidLamportSource
    );
    Ok(Some(1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use extension_registry::state::GlobalState;

    #[test]
    fn f_p0_04_resolve_optional_registry_treasury_validates_pda_owner_and_treasury_key() {
        assert_eq!(resolve_optional_registry_treasury(&[]).unwrap(), None);

        let authority = Pubkey::new_unique();
        let treasury = Pubkey::new_unique();
        let wrong_treasury = Pubkey::new_unique();
        let (global_pda, bump) =
            Pubkey::find_program_address(&[b"extension_global"], &extension_registry::ID);

        let global = GlobalState {
            authority,
            treasury,
            bump,
            pending_authority: Pubkey::default(),
        };
        let mut global_data = vec![0u8; GlobalState::SPACE];
        global.try_serialize(&mut &mut global_data[..]).unwrap();

        let reg_owner = extension_registry::ID;
        let sys_owner = anchor_lang::system_program::ID;
        let mut g_lamports = 1_622_400u64;
        let mut t_lamports = 5_000_000u64;
        let mut t_data = vec![];

        let valid = vec![
            AccountInfo::new(
                &global_pda,
                false,
                false,
                &mut g_lamports,
                &mut global_data,
                &reg_owner,
                false,
                0,
            ),
            AccountInfo::new(
                &treasury,
                false,
                true,
                &mut t_lamports,
                &mut t_data,
                &sys_owner,
                false,
                0,
            ),
        ];
        assert_eq!(resolve_optional_registry_treasury(&valid).unwrap(), Some(1));

        // Mismatched treasury key must be rejected.
        let mut wt_lamports = 5_000_000u64;
        let mut wt_data = vec![];
        let mut g2_lamports = 1_622_400u64;
        let mut g2_data = global_data.clone();
        let mismatched = vec![
            AccountInfo::new(
                &global_pda,
                false,
                false,
                &mut g2_lamports,
                &mut g2_data,
                &reg_owner,
                false,
                0,
            ),
            AccountInfo::new(
                &wrong_treasury,
                false,
                true,
                &mut wt_lamports,
                &mut wt_data,
                &sys_owner,
                false,
                0,
            ),
        ];
        assert!(resolve_optional_registry_treasury(&mismatched).is_err());

        // Spoofed owner on global PDA must be rejected.
        let mut g3_lamports = 1_622_400u64;
        let mut g3_data = global_data;
        let mut t3_lamports = 5_000_000u64;
        let mut t3_data = vec![];
        let spoofed_owner = vec![
            AccountInfo::new(
                &global_pda,
                false,
                false,
                &mut g3_lamports,
                &mut g3_data,
                &sys_owner, // wrong owner
                false,
                0,
            ),
            AccountInfo::new(
                &treasury,
                false,
                true,
                &mut t3_lamports,
                &mut t3_data,
                &sys_owner,
                false,
                0,
            ),
        ];
        assert!(resolve_optional_registry_treasury(&spoofed_owner).is_err());
    }
}
