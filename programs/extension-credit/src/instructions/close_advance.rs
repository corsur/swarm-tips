use anchor_lang::prelude::*;
use extension_credit_core::{
    can_sweep_surplus_on_close, classify_delivery, CoreAdvanceState, CreditabilityDisposition,
};

use crate::errors::ExtensionCreditError;
use crate::events::AdvanceClosed;
use crate::state::Advance;
use crate::transfers::{
    is_empty_system_account, is_permanently_uncreditable, resolve_optional_registry_treasury,
    transfer_lamports,
};

/// How `close_advance` disposes of any residual `surplus` above `rent_floor` (`F-P0-04`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseSurplusAction {
    /// No surplus (`balance <= rent_floor`): normal `close = backer`.
    None,
    /// Uncreditable surplus routed to verified `extension-registry` `treasury`
    /// before `close = backer` returns exact `rent_floor` to `backer`.
    SweepToTreasury { treasury_idx: usize, amount: u64 },
    /// Sub-rent dust (`< zero_byte_rent_floor`) on an empty 0-lamport System
    /// `recipient` with no treasury supplied: `close = backer` sweeps
    /// `rent_floor + dust` to break the 1-lamport dust deadlock.
    SweepSubRentDustWithClose,
}

/// Validates close preconditions via `extension_credit_core::plan_close_advance`
/// and resolves safe handling of any uncreditable residual surplus (`F-P0-04`).
pub fn plan_close_surplus_action(
    state: CoreAdvanceState,
    balance: u64,
    rent_floor: u64,
    caller_is_backer: bool,
    recipient_ai: &AccountInfo,
    remaining_accounts: &[AccountInfo],
    zero_byte_rent_floor: u64,
) -> Result<CloseSurplusAction> {
    let surplus = balance.saturating_sub(rent_floor);
    if surplus == 0 {
        let _plan =
            extension_credit_core::plan_close_advance(state, balance, rent_floor, caller_is_backer)
                .map_err(|err| error!(ExtensionCreditError::from(err)))?;
        return Ok(CloseSurplusAction::None);
    }

    let permanently_uncreditable = is_permanently_uncreditable(recipient_ai);
    let empty_system = is_empty_system_account(recipient_ai);
    let recipient_lamports = recipient_ai.lamports();
    if !can_sweep_surplus_on_close(
        surplus,
        permanently_uncreditable,
        empty_system,
        recipient_lamports,
        zero_byte_rent_floor,
    ) {
        // Recipient IS creditable: enforce standard `VaultNotDrained` (after
        // backer/recoup checks) so backer can never steal recipient earnings.
        let _plan =
            extension_credit_core::plan_close_advance(state, balance, rent_floor, caller_is_backer)
                .map_err(|err| error!(ExtensionCreditError::from(err)))?;
        return Ok(CloseSurplusAction::None);
    }

    // Validate caller, status, and full recoupment before disposing of uncreditable surplus.
    let _plan =
        extension_credit_core::plan_close_advance(state, rent_floor, rent_floor, caller_is_backer)
            .map_err(|err| error!(ExtensionCreditError::from(err)))?;
    let treasury_idx = resolve_optional_registry_treasury(remaining_accounts)?;
    let disp = classify_delivery(
        surplus,
        permanently_uncreditable,
        empty_system,
        recipient_lamports,
        zero_byte_rent_floor,
    );
    match (disp, treasury_idx) {
        (_, Some(idx)) => Ok(CloseSurplusAction::SweepToTreasury {
            treasury_idx: idx,
            amount: surplus,
        }),
        (CreditabilityDisposition::RetainSubRentDust, None) => {
            Ok(CloseSurplusAction::SweepSubRentDustWithClose)
        }
        (CreditabilityDisposition::RedirectToFallback, None)
        | (CreditabilityDisposition::Direct, None) => {
            Err(error!(ExtensionCreditError::VaultNotDrained))
        }
    }
}

/// Backer closes a fully-recouped, drained advance, reclaiming the rent.
pub fn close_advance(ctx: Context<CloseAdvance>) -> Result<()> {
    let advance_ai = ctx.accounts.advance.to_account_info();
    let rent = Rent::get()?;
    let live_rent = rent.minimum_balance(advance_ai.data_len());
    let zero_byte_rent_floor = rent.minimum_balance(0);
    let rent_floor = ctx.accounts.advance.effective_rent_floor(live_rent);
    let balance = advance_ai.lamports();

    let action = plan_close_surplus_action(
        ctx.accounts.advance.to_core_state(),
        balance,
        rent_floor,
        ctx.accounts.backer.key() == ctx.accounts.advance.backer,
        &ctx.accounts.recipient.to_account_info(),
        ctx.remaining_accounts,
        zero_byte_rent_floor,
    )?;

    if let CloseSurplusAction::SweepToTreasury {
        treasury_idx,
        amount,
    } = action
    {
        transfer_lamports(&advance_ai, &ctx.remaining_accounts[treasury_idx], amount)?;
    }

    emit!(AdvanceClosed {
        backer: ctx.accounts.advance.backer,
        recipient: ctx.accounts.advance.recipient,
    });
    Ok(())
}

#[derive(Accounts)]
pub struct CloseAdvance<'info> {
    #[account(
        mut,
        close = backer,
        seeds = [b"advance", backer.key().as_ref(), recipient.key().as_ref()],
        bump = advance.bump,
    )]
    pub advance: Account<'info, Advance>,
    #[account(mut)]
    pub backer: Signer<'info>,
    /// CHECK: used to derive the PDA seed; bound to advance.recipient.
    pub recipient: UncheckedAccount<'info>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use anchor_lang::solana_program::bpf_loader_upgradeable;
    use extension_registry::state::GlobalState;
    use std::collections::BTreeSet;

    const RENT_FLOOR: u64 = 1_678_080;
    const ZERO_BYTE_RENT: u64 = 890_880;

    #[test]
    fn f_p0_04_close_advance_breaks_dust_and_executable_deadlocks_while_blocking_theft_from_creditable_recipient(
    ) {
        let backer_key = Pubkey::new_unique();
        let recipient_key = Pubkey::new_unique();
        let authority_key = Pubkey::new_unique();
        let treasury_key = Pubkey::new_unique();
        let (global_pda, global_bump) =
            Pubkey::find_program_address(&[b"extension_global"], &extension_registry::ID);
        let recouped = extension_credit_core::advance_state_from_live(2_000_000, 2_000_000, 100);
        let sys_owner = anchor_lang::system_program::ID;
        let reg_owner = extension_registry::ID;

        // 1. 0-lamport recipient + 1-lamport dust surplus: breaks deadlock cleanly on 3-account ABI!
        let mut dust_recip_lamports = 0u64;
        let mut dust_recip_data = vec![];
        let dust_recip_ai = AccountInfo::new(
            &recipient_key,
            false,
            false,
            &mut dust_recip_lamports,
            &mut dust_recip_data,
            &sys_owner,
            false,
            0,
        );
        assert_eq!(
            plan_close_surplus_action(
                recouped,
                RENT_FLOOR + 1,
                RENT_FLOOR,
                true,
                &dust_recip_ai,
                &[],
                ZERO_BYTE_RENT,
            )
            .unwrap(),
            CloseSurplusAction::SweepSubRentDustWithClose
        );

        // 2. 0-lamport recipient + large legitimate payout (>= ZERO_BYTE_RENT):
        //    recipient IS creditable -> MUST REJECT with VaultNotDrained!
        assert!(plan_close_surplus_action(
            recouped,
            RENT_FLOOR + ZERO_BYTE_RENT,
            RENT_FLOOR,
            true,
            &dust_recip_ai,
            &[],
            ZERO_BYTE_RENT,
        )
        .is_err());

        // 3. Funded normal recipient + 1-lamport surplus: recipient IS creditable -> MUST REJECT!
        let mut funded_recip_lamports = 1_000_000u64;
        let mut funded_recip_data = vec![];
        let funded_recip_ai = AccountInfo::new(
            &recipient_key,
            false,
            false,
            &mut funded_recip_lamports,
            &mut funded_recip_data,
            &sys_owner,
            false,
            0,
        );
        assert!(plan_close_surplus_action(
            recouped,
            RENT_FLOOR + 1,
            RENT_FLOOR,
            true,
            &funded_recip_ai,
            &[],
            ZERO_BYTE_RENT,
        )
        .is_err());

        // 4. Executable recipient + large surplus:
        //    - Without `[extension_global, treasury]` -> REJECTS VaultNotDrained (backer cannot steal).
        //    - With `[extension_global, treasury]` -> SweepToTreasury so surplus goes to treasury & backer reclaims exact rent!
        let mut exec_recip_lamports = 1_000_000u64;
        let mut exec_recip_data = vec![1u8; 36];
        let exec_recip_ai = AccountInfo::new(
            &recipient_key,
            false,
            false,
            &mut exec_recip_lamports,
            &mut exec_recip_data,
            &bpf_loader_upgradeable::ID,
            true,
            0,
        );
        assert!(plan_close_surplus_action(
            recouped,
            RENT_FLOOR + 5_000_000,
            RENT_FLOOR,
            true,
            &exec_recip_ai,
            &[],
            ZERO_BYTE_RENT,
        )
        .is_err());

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
        assert_eq!(
            plan_close_surplus_action(
                recouped,
                RENT_FLOOR + 5_000_000,
                RENT_FLOOR,
                true,
                &exec_recip_ai,
                &remaining,
                ZERO_BYTE_RENT,
            )
            .unwrap(),
            CloseSurplusAction::SweepToTreasury {
                treasury_idx: 1,
                amount: 5_000_000,
            }
        );

        // 5. Try_accounts on CloseAdvance accepts executable read-only recipient.
        let (advance_pda, bump) = Pubkey::find_program_address(
            &[b"advance", backer_key.as_ref(), recipient_key.as_ref()],
            &crate::ID,
        );
        let advance = Advance {
            backer: backer_key,
            recipient: recipient_key,
            advance_lamports: 2_000_000,
            recouped_lamports: 2_000_000,
            created_at: 1_765_000_000,
            bump,
            rent_lamports: RENT_FLOOR,
            _reserved: [0u8; 8],
        };
        let mut adv_data = vec![0u8; Advance::SPACE];
        advance.try_serialize(&mut &mut adv_data[..]).unwrap();
        let prog_owner = crate::ID;
        let mut adv_lamports = RENT_FLOOR;
        let mut backer_lamports = 5_000_000u64;
        let mut backer_data = vec![];
        let mut er_lamports = 1_000_000u64;
        let mut er_data = vec![1u8; 36];
        let accounts = vec![
            AccountInfo::new(
                &advance_pda,
                false,
                true,
                &mut adv_lamports,
                &mut adv_data,
                &prog_owner,
                false,
                0,
            ),
            AccountInfo::new(
                &backer_key,
                true,
                true,
                &mut backer_lamports,
                &mut backer_data,
                &sys_owner,
                false,
                0,
            ),
            AccountInfo::new(
                &recipient_key,
                false,
                false,
                &mut er_lamports,
                &mut er_data,
                &bpf_loader_upgradeable::ID,
                true,
                0,
            ),
        ];
        let mut slice: &[AccountInfo] = &accounts;
        let mut bumps = CloseAdvanceBumps::default();
        let mut reallocs = BTreeSet::new();
        assert!(
            CloseAdvance::try_accounts(&crate::ID, &mut slice, &[], &mut bumps, &mut reallocs)
                .is_ok()
        );
    }
}
