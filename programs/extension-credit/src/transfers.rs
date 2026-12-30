use anchor_lang::prelude::*;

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
    *pk == Pubkey::default()
        || *pk == crate::ID
        || *pk == extension_registry::ID
        || shared::is_agave_reserved_account_bytes(&pk.to_bytes())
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
    use std::str::FromStr;

    #[test]
    fn forbidden_pubkey_and_permanently_uncreditable_reject_all_31_agave_reserved_keys() {
        for &b58 in &shared::AGAVE_RESERVED_ACCOUNT_KEY_B58 {
            let pk = Pubkey::from_str(b58).expect("valid Agave reserved Base58 pubkey");
            assert!(
                is_forbidden_pubkey(&pk),
                "extension-credit must reject Agave reserved key {b58}"
            );
        }
        assert!(is_forbidden_pubkey(&Pubkey::default()));
        assert!(is_forbidden_pubkey(&crate::ID));
        assert!(is_forbidden_pubkey(&extension_registry::ID));
        assert!(!is_forbidden_pubkey(&Pubkey::new_unique()));

        // All 7 newly added Agave reserved keys MUST be classified as permanently uncreditable
        // even when represented as non-executable accounts.
        let sys_owner = anchor_lang::system_program::ID;
        for b58 in [
            "Sysvar1111111111111111111111111111111111111",
            "NativeLoader1111111111111111111111111111111",
            "Feature111111111111111111111111111111111111",
            "Secp256r1SigVerify1111111111111111111111111",
            "StakeConfig11111111111111111111111111111111",
            "ZkTokenProof1111111111111111111111111111111",
            "ZkE1Gama1Proof11111111111111111111111111111",
        ] {
            let pk = Pubkey::from_str(b58).expect("valid newly added reserved key");
            let mut lamports = 1_000_000u64;
            let mut data = vec![];
            let ai = AccountInfo::new(
                &pk,
                false,
                false,
                &mut lamports,
                &mut data,
                &sys_owner,
                false,
                0,
            );
            assert!(
                is_permanently_uncreditable(&ai),
                "is_permanently_uncreditable must return true for {b58}"
            );
        }
    }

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
