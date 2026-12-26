use anchor_lang::prelude::*;
use anchor_lang::system_program;
use extension_credit_core::{classify_delivery, CreditabilityDisposition};

use crate::errors::ExtensionCreditError;
use crate::events::ClosedAdvanceSwept;
use crate::transfers::{
    is_empty_system_account, is_permanently_uncreditable, resolve_optional_registry_treasury,
};

/// Resolved destination for `sweep_closed_advance` (`F-P0-04` / `P2-03`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SweepTarget {
    /// No-op (zero amount or sub-rent dust retained when no fallback treasury supplied).
    Skip,
    /// Creditable primary `recipient` (standard 4-account ABI, zero extra accounts).
    Primary,
    /// Verified `extension-registry` `treasury` in `remaining_accounts` when `recipient`
    /// is executable or permanently uncreditable (`RedirectToFallback`).
    RemainingTreasury(usize),
}

/// Resolves executable-safe and dust-safe delivery target for `sweep_closed_advance`:
/// - Creditable `recipient` MUST be writable (anti-grief: cranker cannot drop write
///   lock on an honest EOA to divert swept funds to treasury).
/// - Executable / permanently uncreditable `recipient` routes to verified
///   `[extension_global, treasury]` in `remaining_accounts`.
/// - Empty System account receiving sub-rent dust ALWAYS retains cleanly (`Skip`)
///   without diverting to treasury (`CHAIN-9`): permissionless crankers must never
///   confiscate a healthy EOA's dust to treasury just because its balance is 0.
pub fn plan_sweep_delivery(
    recipient_ai: &AccountInfo,
    remaining_accounts: &[AccountInfo],
    amount: u64,
    zero_byte_rent_floor: u64,
) -> Result<SweepTarget> {
    if amount == 0 {
        return Ok(SweepTarget::Skip);
    }
    let treasury_idx = resolve_optional_registry_treasury(remaining_accounts)?;
    match classify_delivery(
        amount,
        is_permanently_uncreditable(recipient_ai),
        is_empty_system_account(recipient_ai),
        recipient_ai.lamports(),
        zero_byte_rent_floor,
    ) {
        CreditabilityDisposition::Direct => {
            require!(
                recipient_ai.is_writable,
                ExtensionCreditError::InvalidRecipient
            );
            Ok(SweepTarget::Primary)
        }
        CreditabilityDisposition::RedirectToFallback => {
            let idx = treasury_idx.ok_or(ExtensionCreditError::InvalidRecipient)?;
            Ok(SweepTarget::RemainingTreasury(idx))
        }
        CreditabilityDisposition::RetainSubRentDust => Ok(SweepTarget::Skip),
    }
}

/// Permissionless recovery crank (NEW-HIGH-02 / P2-03): if an in-flight Shillbot
/// task routed `payout_to` to an `Advance` PDA that was closed before the task
/// finalized, any lamports sitting on the closed (System-owned, 0-byte) PDA can
/// be swept directly to `recipient` using PDA signer seeds (or to the verified
/// `extension-registry` treasury via optional `remaining_accounts` when
/// `recipient` is executable / uncreditable, `F-P0-04`).
pub fn sweep_closed_advance<'info>(
    ctx: Context<'_, '_, '_, 'info, SweepClosedAdvance<'info>>,
) -> Result<()> {
    let vault_ai = ctx.accounts.advance_pda.to_account_info();
    let plan = extension_credit_core::plan_sweep_closed_advance(
        vault_ai.owner == &system_program::ID && vault_ai.data_is_empty(),
        vault_ai.lamports(),
    )
    .map_err(|err| error!(ExtensionCreditError::from(err)))?;
    let amount = plan.to_recipient;
    if amount == 0 {
        return Ok(());
    }

    let zero_byte_rent_floor = Rent::get()?.minimum_balance(0);
    let recipient_ai = ctx.accounts.recipient.to_account_info();
    let dest_ai = match plan_sweep_delivery(
        &recipient_ai,
        ctx.remaining_accounts,
        amount,
        zero_byte_rent_floor,
    )? {
        SweepTarget::Skip => return Ok(()),
        SweepTarget::Primary => recipient_ai,
        SweepTarget::RemainingTreasury(idx) => ctx.remaining_accounts[idx].clone(),
    };

    let backer_key = ctx.accounts.backer.key();
    let recipient_key = ctx.accounts.recipient.key();
    let bump = ctx.bumps.advance_pda;
    let signer_seeds: &[&[&[u8]]] = &[&[
        b"advance",
        backer_key.as_ref(),
        recipient_key.as_ref(),
        &[bump],
    ]];

    system_program::transfer(
        CpiContext::new_with_signer(
            ctx.accounts.system_program.to_account_info(),
            system_program::Transfer {
                from: vault_ai,
                to: dest_ai,
            },
            signer_seeds,
        ),
        amount,
    )?;

    emit!(ClosedAdvanceSwept {
        backer: backer_key,
        recipient: recipient_key,
        amount,
    });
    Ok(())
}

#[derive(Accounts)]
pub struct SweepClosedAdvance<'info> {
    /// CHECK: Uninitialized / closed Advance PDA (`owner == SystemProgram`,
    /// `data_is_empty()`), verified by PDA seeds and handler check.
    #[account(
        mut,
        seeds = [b"advance", backer.key().as_ref(), recipient.key().as_ref()],
        bump,
    )]
    pub advance_pda: UncheckedAccount<'info>,
    /// CHECK: PDA seed binding only.
    pub backer: UncheckedAccount<'info>,
    /// CHECK: PDA seed binding and primary recipient of swept earnings. Emits
    /// `writable: true` in the IDL for normal EOAs while omitting `ConstraintMut`
    /// in compiled sBPF so Agave write-lock demotion on an executable `recipient`
    /// can route through the verified treasury fallback (`F-P0-04` / `P2-03`).
    #[cfg_attr(feature = "idl-build", account(mut))]
    pub recipient: UncheckedAccount<'info>,
    pub system_program: Program<'info, System>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use anchor_lang::solana_program::bpf_loader_upgradeable;
    use extension_registry::state::GlobalState;
    use std::collections::BTreeSet;

    const ZERO_BYTE_RENT: u64 = 890_880;

    #[test]
    fn p2_03_plan_sweep_delivery_handles_normal_executable_fallback_and_ro_anti_grief() {
        let recipient_key = Pubkey::new_unique();
        let authority_key = Pubkey::new_unique();
        let treasury_key = Pubkey::new_unique();
        let (global_pda, global_bump) =
            Pubkey::find_program_address(&[b"extension_global"], &extension_registry::ID);
        let sys_owner = anchor_lang::system_program::ID;
        let reg_owner = extension_registry::ID;

        let global = GlobalState {
            authority: authority_key,
            treasury: treasury_key,
            bump: global_bump,
            pending_authority: Pubkey::default(),
        };
        let mut global_data = vec![0u8; GlobalState::SPACE];
        global.try_serialize(&mut &mut global_data[..]).unwrap();
        let mut g_lamports = 1_622_400u64;
        let mut t_lamports = 5_000_000u64;
        let mut t_data = vec![];
        let remaining = vec![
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
                &treasury_key,
                false,
                true,
                &mut t_lamports,
                &mut t_data,
                &sys_owner,
                false,
                0,
            ),
        ];

        // 1) Normal writable EOA -> Primary with empty remaining_accounts (normal ABI unchanged).
        let mut ok_lamports = 2_000_000u64;
        let mut ok_data = vec![];
        let ok_recip = AccountInfo::new(
            &recipient_key,
            false,
            true,
            &mut ok_lamports,
            &mut ok_data,
            &sys_owner,
            false,
            0,
        );
        assert_eq!(
            plan_sweep_delivery(&ok_recip, &[], 5_000_000, ZERO_BYTE_RENT).unwrap(),
            SweepTarget::Primary
        );

        // 2) Normal EOA passed read-only (anti-grief) -> MUST REVERT even with treasury supplied.
        let mut ro_lamports = 2_000_000u64;
        let mut ro_data = vec![];
        let ro_recip = AccountInfo::new(
            &recipient_key,
            false,
            false,
            &mut ro_lamports,
            &mut ro_data,
            &sys_owner,
            false,
            0,
        );
        assert_eq!(
            plan_sweep_delivery(&ro_recip, &remaining, 5_000_000, ZERO_BYTE_RENT).unwrap_err(),
            ExtensionCreditError::InvalidRecipient.into()
        );

        // 3) Executable read-only recipient without remaining_accounts -> REJECTS.
        let mut exec_lamports = 1_141_440u64;
        let mut exec_data = vec![1u8; 36];
        let exec_recip = AccountInfo::new(
            &recipient_key,
            false,
            false,
            &mut exec_lamports,
            &mut exec_data,
            &bpf_loader_upgradeable::ID,
            true,
            0,
        );
        assert_eq!(
            plan_sweep_delivery(&exec_recip, &[], 5_000_000, ZERO_BYTE_RENT).unwrap_err(),
            ExtensionCreditError::InvalidRecipient.into()
        );

        // 4) Executable read-only recipient WITH verified `[extension_global, treasury]` -> RemainingTreasury(1).
        assert_eq!(
            plan_sweep_delivery(&exec_recip, &remaining, 5_000_000, ZERO_BYTE_RENT).unwrap(),
            SweepTarget::RemainingTreasury(1)
        );

        // 5) CHAIN-9: Empty 0-lamport System recipient + sub-rent dust MUST ALWAYS Skip,
        //    even when verified treasury is supplied — permissionless crankers must never
        //    divert a healthy empty EOA's sub-rent dust to treasury.
        let mut dust_lamports = 0u64;
        let mut dust_data = vec![];
        let dust_recip = AccountInfo::new(
            &recipient_key,
            false,
            true,
            &mut dust_lamports,
            &mut dust_data,
            &sys_owner,
            false,
            0,
        );
        assert_eq!(
            plan_sweep_delivery(&dust_recip, &[], 100, ZERO_BYTE_RENT).unwrap(),
            SweepTarget::Skip
        );
        assert_eq!(
            plan_sweep_delivery(&dust_recip, &remaining, 100, ZERO_BYTE_RENT).unwrap(),
            SweepTarget::Skip
        );
    }

    #[test]
    fn p2_03_sweep_closed_advance_try_accounts_accepts_executable_readonly_recipient() {
        let backer_key = Pubkey::new_unique();
        let recipient_key = Pubkey::new_unique();
        let (advance_pda, _) = Pubkey::find_program_address(
            &[b"advance", backer_key.as_ref(), recipient_key.as_ref()],
            &crate::ID,
        );
        let sys_owner = anchor_lang::system_program::ID;
        let loader_owner = bpf_loader_upgradeable::ID;

        let mut pda_lamports = 2_000_000u64;
        let mut pda_data = vec![];
        let mut backer_lamports = 1_000_000u64;
        let mut backer_data = vec![];
        let mut recip_lamports = 1_141_440u64;
        let mut recip_data = vec![1u8; 36];
        let mut sys_lamports = 1u64;
        let mut sys_data = vec![];

        let native_loader_id =
            Pubkey::from_str_const("NativeLoader1111111111111111111111111111111");
        let accounts = vec![
            AccountInfo::new(
                &advance_pda,
                false,
                true,
                &mut pda_lamports,
                &mut pda_data,
                &sys_owner,
                false,
                0,
            ),
            AccountInfo::new(
                &backer_key,
                false,
                false,
                &mut backer_lamports,
                &mut backer_data,
                &sys_owner,
                false,
                0,
            ),
            AccountInfo::new(
                &recipient_key,
                false,
                false, // Agave demotes executable accounts to read-only
                &mut recip_lamports,
                &mut recip_data,
                &loader_owner,
                true,
                0,
            ),
            AccountInfo::new(
                &anchor_lang::system_program::ID,
                false,
                false,
                &mut sys_lamports,
                &mut sys_data,
                &native_loader_id,
                true,
                0,
            ),
        ];

        let mut slice: &[AccountInfo] = &accounts;
        let mut bumps = SweepClosedAdvanceBumps::default();
        let mut reallocs = BTreeSet::new();
        let parsed = SweepClosedAdvance::try_accounts(
            &crate::ID,
            &mut slice,
            &[],
            &mut bumps,
            &mut reallocs,
        );
        assert!(
            parsed.is_ok(),
            "SweepClosedAdvance::try_accounts must accept executable read-only recipient: {:?}",
            parsed.err()
        );
    }
}
