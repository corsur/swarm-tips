use anchor_lang::prelude::*;

use crate::errors::ExtensionRegistryError;

/// Transfer lamports out of a PDA owned by this program by directly adjusting
/// lamport balances. Enforces program ownership, distinct accounts, and a
/// writable non-executable destination.
pub fn transfer_lamports(from: &AccountInfo, to: &AccountInfo, amount: u64) -> Result<()> {
    if amount == 0 {
        return Ok(());
    }
    require!(
        *from.owner == crate::ID,
        ExtensionRegistryError::InvalidLamportSource
    );
    require_keys_neq!(
        from.key(),
        to.key(),
        ExtensionRegistryError::InvalidLamportSource
    );
    require!(
        to.is_writable && !to.executable,
        ExtensionRegistryError::InvalidLamportSource
    );

    let from_lamports = from.lamports();
    let to_lamports = to.lamports();

    let new_from = from_lamports
        .checked_sub(amount)
        .ok_or(ExtensionRegistryError::ArithmeticOverflow)?;
    let new_to = to_lamports
        .checked_add(amount)
        .ok_or(ExtensionRegistryError::ArithmeticOverflow)?;

    **from.try_borrow_mut_lamports()? = new_from;
    **to.try_borrow_mut_lamports()? = new_to;

    Ok(())
}

/// Rejects zero, program IDs, native loaders, builtin programs, and sysvars
/// (covering every non-executable account whose write lock Agave demotes).
pub fn is_forbidden_pubkey(pk: &Pubkey) -> bool {
    *pk == Pubkey::default()
        || *pk == crate::ID
        || shared::is_agave_reserved_account_bytes(&pk.to_bytes())
}

/// Returns `true` iff `dest` cannot receive `amount` lamports under any write-lock
/// configuration (`F-P0-03` / `S03-P1-01`).
pub fn is_intrinsically_uncreditable(
    dest: &AccountInfo,
    amount: u64,
    zero_byte_rent_floor: u64,
) -> bool {
    if dest.executable || is_forbidden_pubkey(&dest.key()) {
        return true;
    }
    dest.owner == &anchor_lang::system_program::ID
        && dest.data_is_empty()
        && dest.lamports().saturating_add(amount) < zero_byte_rent_floor
}

/// Destination selector for executable-safe rent refund on PDA close (`F-P0-03` / `S03-P1-01`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CreditDestination {
    Primary,
    TreasuryFallback,
}

/// Resolves whether `amount` lamports credit `primary` directly or fall back to
/// `treasury` when `primary` is executable/forbidden/sub-rent uncreditable.
/// Requires `primary.is_writable` whenever `primary` IS creditable so an honest
/// extender's rent cannot be diverted by omitting the write lock.
pub fn resolve_credit_destination(
    primary: &AccountInfo,
    treasury: &AccountInfo,
    amount: u64,
    zero_byte_rent_floor: u64,
) -> Result<CreditDestination> {
    if is_intrinsically_uncreditable(primary, amount, zero_byte_rent_floor) {
        require!(
            treasury.is_writable && !treasury.executable,
            ExtensionRegistryError::InvalidTreasury
        );
        return Ok(CreditDestination::TreasuryFallback);
    }
    require!(primary.is_writable, ExtensionRegistryError::InvalidExtender);
    Ok(CreditDestination::Primary)
}

/// Safely closes a program-owned PDA, transferring 100% of its lamports to `dest`,
/// zeroing data in a scoped borrow, reassigning to System, and resizing to 0.
pub fn close_pda(from: &AccountInfo, dest: &AccountInfo) -> Result<()> {
    require!(
        *from.owner == crate::ID,
        ExtensionRegistryError::InvalidLamportSource
    );
    let remaining = from.lamports();
    if remaining > 0 {
        transfer_lamports(from, dest, remaining)?;
    }
    {
        let mut data = from.try_borrow_mut_data()?;
        data.fill(0);
    }
    from.assign(&anchor_lang::system_program::ID);
    from.resize(0)?;
    Ok(())
}

/// Closes a program-owned PDA, returning remaining lamports to `primary` if
/// creditable or falling back to `treasury` if `primary` is executable or
/// otherwise intrinsically uncreditable (`F-P0-03` / `S03-P1-01`).
pub fn close_pda_with_fallback(
    from: &AccountInfo,
    primary: &AccountInfo,
    treasury: &AccountInfo,
    zero_byte_rent_floor: u64,
) -> Result<()> {
    let remaining = from.lamports();
    match resolve_credit_destination(primary, treasury, remaining, zero_byte_rent_floor)? {
        CreditDestination::Primary => close_pda(from, primary),
        CreditDestination::TreasuryFallback => close_pda(from, treasury),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anchor_lang::solana_program::bpf_loader_upgradeable;
    use std::str::FromStr;

    const ZERO_BYTE_RENT: u64 = 890_880;

    #[test]
    fn forbidden_pubkey_rejects_all_31_agave_reserved_account_keys() {
        for &b58 in &shared::AGAVE_RESERVED_ACCOUNT_KEY_B58 {
            let pk = Pubkey::from_str(b58).expect("valid Agave reserved Base58 pubkey");
            assert!(
                is_forbidden_pubkey(&pk),
                "extension-registry must reject Agave reserved key {b58}"
            );
        }
        assert!(is_forbidden_pubkey(&Pubkey::default()));
        assert!(is_forbidden_pubkey(&crate::ID));
        assert!(!is_forbidden_pubkey(&Pubkey::new_unique()));
    }

    #[test]
    fn f_p0_03_close_pda_with_fallback_routes_executable_extender_rent_to_treasury_and_blocks_ro_grief(
    ) {
        let pda_key = Pubkey::new_unique();
        let extender_key = Pubkey::new_unique();
        let treasury_key = Pubkey::new_unique();
        let prog_owner = crate::ID;
        let sys_owner = anchor_lang::system_program::ID;

        // 1. Executable extender with Agave-demoted `is_writable = false`:
        // rent falls back cleanly to treasury and PDA is zeroed/reassigned/resized.
        let mut pda_lamports = 1_678_080u64;
        let mut pda_data = vec![0xAAu8; 105];
        let pda_ai = AccountInfo::new(
            &pda_key,
            false,
            true,
            &mut pda_lamports,
            &mut pda_data,
            &prog_owner,
            false,
            0,
        );
        let mut exec_lamports = 1_000_000u64;
        let mut exec_data = vec![1u8; 36];
        let exec_extender_ai = AccountInfo::new(
            &extender_key,
            false,
            false, // Agave demotes executable accounts to read-only
            &mut exec_lamports,
            &mut exec_data,
            &bpf_loader_upgradeable::ID,
            true, // executable
            0,
        );
        let mut treasury_lamports = 5_000_000u64;
        let mut treasury_data = vec![];
        let treasury_ai = AccountInfo::new(
            &treasury_key,
            false,
            true,
            &mut treasury_lamports,
            &mut treasury_data,
            &sys_owner,
            false,
            0,
        );

        let dest = resolve_credit_destination(
            &exec_extender_ai,
            &treasury_ai,
            pda_ai.lamports(),
            ZERO_BYTE_RENT,
        )
        .unwrap();
        assert_eq!(dest, CreditDestination::TreasuryFallback);
        transfer_lamports(&pda_ai, &treasury_ai, pda_ai.lamports()).unwrap();
        assert_eq!(pda_ai.lamports(), 0);
        assert_eq!(exec_extender_ai.lamports(), 1_000_000);
        assert_eq!(treasury_ai.lamports(), 6_678_080);

        // 2. Normal non-executable extender passed as read-only (`is_writable = false`):
        // MUST reject instead of silently diverting rent to treasury.
        let mut ro_lamports = 2_000_000u64;
        let mut ro_data = vec![];
        let ro_extender_ai = AccountInfo::new(
            &extender_key,
            false,
            false,
            &mut ro_lamports,
            &mut ro_data,
            &sys_owner,
            false,
            0,
        );
        assert!(resolve_credit_destination(
            &ro_extender_ai,
            &treasury_ai,
            1_678_080,
            ZERO_BYTE_RENT
        )
        .is_err());
    }
}
