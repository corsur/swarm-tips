use anchor_lang::prelude::*;
use extension_credit_core::{classify_delivery, CreditabilityDisposition};

use crate::errors::ExtensionCreditError;
use crate::events::AdvanceRecouped;
use crate::state::Advance;
use crate::transfers::{
    is_empty_system_account, is_permanently_uncreditable, resolve_optional_registry_treasury,
    transfer_lamports,
};

/// Concrete transfer target resolved for one leg of `route_and_recoup` (`F-P0-04`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryTarget {
    Skip,
    Primary,
    RemainingTreasury(usize),
}

/// Verified delivery plan computed before mutating state or moving lamports (CEI).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecoupDeliveryPlan {
    pub backer_target: DeliveryTarget,
    pub actual_to_backer: u64,
    pub recipient_target: DeliveryTarget,
    pub actual_to_recipient: u64,
    pub new_recouped: u64,
}

/// Resolves executable-safe and dust-safe delivery targets for `route_and_recoup`
/// (`F-P0-04` / `S03-P0-01`).
///
/// - Creditable targets (`Direct`) MUST be marked writable (`is_writable`), so a
///   permissionless cranker cannot drop the write lock to skip or divert payouts.
/// - Empty System accounts receiving sub-rent dust (`< zero_byte_rent_floor`)
///   retain the dust in the vault (`Skip`) so `InsufficientFundsForRent` can never
///   block `backer` recoupment.
/// - Permanently uncreditable (`executable`/forbidden) `recipient` routes surplus
///   to verified `extension-registry` `treasury` when supplied in `remaining_accounts`,
///   or retains the surplus in the vault so `backer` still recoups on the 3-account ABI.
pub fn plan_recoup_delivery(
    backer_ai: &AccountInfo,
    recipient_ai: &AccountInfo,
    remaining_accounts: &[AccountInfo],
    plan_to_backer: u64,
    plan_to_recipient: u64,
    recouped_lamports: u64,
    zero_byte_rent_floor: u64,
) -> Result<RecoupDeliveryPlan> {
    let treasury_idx = resolve_optional_registry_treasury(remaining_accounts)?;

    let (backer_target, actual_to_backer) = if plan_to_backer == 0 {
        (DeliveryTarget::Skip, 0)
    } else {
        match classify_delivery(
            plan_to_backer,
            is_permanently_uncreditable(backer_ai),
            is_empty_system_account(backer_ai),
            backer_ai.lamports(),
            zero_byte_rent_floor,
        ) {
            CreditabilityDisposition::Direct => {
                require!(backer_ai.is_writable, ExtensionCreditError::InvalidBacker);
                (DeliveryTarget::Primary, plan_to_backer)
            }
            CreditabilityDisposition::RetainSubRentDust => (DeliveryTarget::Skip, 0),
            CreditabilityDisposition::RedirectToFallback => {
                let idx = treasury_idx.ok_or(ExtensionCreditError::InvalidBacker)?;
                (DeliveryTarget::RemainingTreasury(idx), plan_to_backer)
            }
        }
    };

    let (recipient_target, actual_to_recipient) = if plan_to_recipient == 0 {
        (DeliveryTarget::Skip, 0)
    } else {
        match classify_delivery(
            plan_to_recipient,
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
                (DeliveryTarget::Primary, plan_to_recipient)
            }
            CreditabilityDisposition::RetainSubRentDust => (DeliveryTarget::Skip, 0),
            CreditabilityDisposition::RedirectToFallback => match treasury_idx {
                Some(idx) => (DeliveryTarget::RemainingTreasury(idx), plan_to_recipient),
                None => (DeliveryTarget::Skip, 0),
            },
        }
    };

    let new_recouped = recouped_lamports
        .checked_add(actual_to_backer)
        .ok_or(ExtensionCreditError::ArithmeticOverflow)?;

    Ok(RecoupDeliveryPlan {
        backer_target,
        actual_to_backer,
        recipient_target,
        actual_to_recipient,
        new_recouped,
    })
}

/// Applies the verified `RecoupDeliveryPlan` lamport transfers out of `advance_ai`.
pub fn apply_recoup_transfers(
    advance_ai: &AccountInfo,
    backer_ai: &AccountInfo,
    recipient_ai: &AccountInfo,
    remaining_accounts: &[AccountInfo],
    delivery: RecoupDeliveryPlan,
) -> Result<()> {
    match delivery.backer_target {
        DeliveryTarget::Skip => {}
        DeliveryTarget::Primary => {
            transfer_lamports(advance_ai, backer_ai, delivery.actual_to_backer)?
        }
        DeliveryTarget::RemainingTreasury(idx) => transfer_lamports(
            advance_ai,
            &remaining_accounts[idx],
            delivery.actual_to_backer,
        )?,
    }
    match delivery.recipient_target {
        DeliveryTarget::Skip => {}
        DeliveryTarget::Primary => {
            transfer_lamports(advance_ai, recipient_ai, delivery.actual_to_recipient)?
        }
        DeliveryTarget::RemainingTreasury(idx) => transfer_lamports(
            advance_ai,
            &remaining_accounts[idx],
            delivery.actual_to_recipient,
        )?,
    }
    Ok(())
}

/// Permissionless crank: distribute the earnings sitting on the Advance PDA
/// (everything above the effective rent-exempt floor). Backer is recouped first
/// up to the outstanding advance; the recipient gets the remainder. CEI:
/// checks/plan → record recoupment (effect) → transfer (interactions).
pub fn route_and_recoup(ctx: Context<RouteAndRecoup>) -> Result<()> {
    let advance_ai = ctx.accounts.advance.to_account_info();
    let rent = Rent::get()?;
    let live_rent = rent.minimum_balance(advance_ai.data_len());
    let zero_byte_rent_floor = rent.minimum_balance(0);
    let rent_floor = ctx.accounts.advance.effective_rent_floor(live_rent);
    let balance = advance_ai.lamports();

    let backer = ctx.accounts.advance.backer;
    let recipient = ctx.accounts.advance.recipient;
    let advance_lamports = ctx.accounts.advance.advance_lamports;
    let recouped_lamports = ctx.accounts.advance.recouped_lamports;

    // Delegate full state-transition + split planning to the Aeneas-extracted
    // `extension-credit-core` crate, and cross-check against `protocol-math`.
    let plan = extension_credit_core::plan_recoup(
        ctx.accounts.advance.to_core_state(),
        balance,
        rent_floor,
    )
    .map_err(|err| error!(ExtensionCreditError::from(err)))?;
    let split = protocol_math::compute_route_and_recoup(
        balance,
        rent_floor,
        advance_lamports,
        recouped_lamports,
    )
    .ok_or(ExtensionCreditError::ArithmeticOverflow)?;
    require!(
        plan.to_backer == split.to_backer
            && plan.to_recipient == split.to_recipient
            && plan.new_recouped == split.new_recouped
            && plan.remaining_balance == split.remaining_balance,
        ExtensionCreditError::ArithmeticOverflow
    );

    let backer_ai = ctx.accounts.backer.to_account_info();
    let recipient_ai = ctx.accounts.recipient.to_account_info();
    let delivery = plan_recoup_delivery(
        &backer_ai,
        &recipient_ai,
        ctx.remaining_accounts,
        plan.to_backer,
        plan.to_recipient,
        recouped_lamports,
        zero_byte_rent_floor,
    )?;

    // Effects: record actual recouped lamports before moving lamports.
    ctx.accounts.advance.recouped_lamports = delivery.new_recouped;

    // Interactions
    apply_recoup_transfers(
        &advance_ai,
        &backer_ai,
        &recipient_ai,
        ctx.remaining_accounts,
        delivery,
    )?;

    emit!(AdvanceRecouped {
        backer,
        recipient,
        to_backer: delivery.actual_to_backer,
        to_recipient: delivery.actual_to_recipient,
        total_recouped: delivery.new_recouped,
        advance_lamports,
    });
    Ok(())
}

#[derive(Accounts)]
pub struct RouteAndRecoup<'info> {
    #[account(
        mut,
        seeds = [b"advance", backer.key().as_ref(), recipient.key().as_ref()],
        bump = advance.bump,
    )]
    pub advance: Account<'info, Advance>,
    /// CHECK: recouped first when writable/creditable; bound to `advance.backer`
    /// by the PDA seeds. Emits `writable: true` in the IDL so standard Anchor
    /// clients request a write lock for normal EOAs, while omitting `ConstraintMut`
    /// in the compiled sBPF runtime so Agave write-lock demotion on executable
    /// accounts cannot permanently freeze the vault (`F-P0-04`).
    #[cfg_attr(feature = "idl-build", account(mut))]
    pub backer: UncheckedAccount<'info>,
    /// CHECK: receives the remainder when writable/creditable; bound to
    /// `advance.recipient` by the PDA seeds. Emits `writable: true` in the IDL
    /// while omitting `ConstraintMut` in the compiled sBPF runtime so an
    /// executable `recipient` cannot block `backer` recoupment (`F-P0-04` / `S03-P0-01`).
    #[cfg_attr(feature = "idl-build", account(mut))]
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
    fn f_p0_04_route_and_recoup_try_accounts_accepts_executable_readonly_recipient() {
        let backer_key = Pubkey::new_unique();
        let recipient_key = Pubkey::new_unique();
        let (advance_pda, bump) = Pubkey::find_program_address(
            &[b"advance", backer_key.as_ref(), recipient_key.as_ref()],
            &crate::ID,
        );

        let advance = Advance {
            backer: backer_key,
            recipient: recipient_key,
            advance_lamports: 2_000_000,
            recouped_lamports: 0,
            created_at: 1_765_000_000,
            bump,
            rent_lamports: RENT_FLOOR,
            _reserved: [0u8; 8],
        };
        let mut advance_data = vec![0u8; Advance::SPACE];
        advance.try_serialize(&mut &mut advance_data[..]).unwrap();

        let prog_owner = crate::ID;
        let sys_owner = anchor_lang::system_program::ID;
        let mut advance_lamports = RENT_FLOOR + 2_500_000;
        let mut backer_lamports = 5_000_000u64;
        let mut backer_data = vec![];
        let mut recipient_lamports = 1_000_000u64;
        let mut recipient_data = vec![1u8; 36];

        let accounts = vec![
            AccountInfo::new(
                &advance_pda,
                false,
                true,
                &mut advance_lamports,
                &mut advance_data,
                &prog_owner,
                false,
                0,
            ),
            AccountInfo::new(
                &backer_key,
                false,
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
                false, // Agave demotes executable accounts to read-only
                &mut recipient_lamports,
                &mut recipient_data,
                &bpf_loader_upgradeable::ID,
                true, // executable!
                0,
            ),
        ];

        let mut slice: &[AccountInfo] = &accounts;
        let mut bumps = RouteAndRecoupBumps::default();
        let mut reallocs = BTreeSet::new();
        let parsed =
            RouteAndRecoup::try_accounts(&crate::ID, &mut slice, &[], &mut bumps, &mut reallocs);
        assert!(
            parsed.is_ok(),
            "RouteAndRecoup::try_accounts must accept executable read-only recipient: {:?}",
            parsed.err()
        );
    }

    #[test]
    fn f_p0_04_route_and_recoup_handles_zero_lamport_dust_executable_recipient_and_ro_anti_grief() {
        let pda_key = Pubkey::new_unique();
        let backer_key = Pubkey::new_unique();
        let recipient_key = Pubkey::new_unique();
        let authority_key = Pubkey::new_unique();
        let treasury_key = Pubkey::new_unique();
        let (global_pda, global_bump) =
            Pubkey::find_program_address(&[b"extension_global"], &extension_registry::ID);

        let prog_owner = crate::ID;
        let reg_owner = extension_registry::ID;
        let sys_owner = anchor_lang::system_program::ID;

        // 1. 0-lamport recipient + 1-lamport dust surplus: backer STILL recoups full 2_000_000,
        //    1-lamport dust is retained cleanly in the vault (zero InsufficientFundsForRent).
        let mut vault_lamports = RENT_FLOOR + 2_000_001;
        let mut vault_data = vec![0u8; Advance::SPACE];
        let vault_ai = AccountInfo::new(
            &pda_key,
            false,
            true,
            &mut vault_lamports,
            &mut vault_data,
            &prog_owner,
            false,
            0,
        );
        let mut backer_lamports = 5_000_000u64;
        let mut backer_data = vec![];
        let backer_ai = AccountInfo::new(
            &backer_key,
            false,
            true,
            &mut backer_lamports,
            &mut backer_data,
            &sys_owner,
            false,
            0,
        );
        let mut dust_recip_lamports = 0u64;
        let mut dust_recip_data = vec![];
        let dust_recip_ai = AccountInfo::new(
            &recipient_key,
            false,
            true,
            &mut dust_recip_lamports,
            &mut dust_recip_data,
            &sys_owner,
            false,
            0,
        );

        let delivery = plan_recoup_delivery(
            &backer_ai,
            &dust_recip_ai,
            &[],
            2_000_000,
            1,
            0,
            ZERO_BYTE_RENT,
        )
        .unwrap();
        assert_eq!(delivery.backer_target, DeliveryTarget::Primary);
        assert_eq!(delivery.actual_to_backer, 2_000_000);
        assert_eq!(delivery.recipient_target, DeliveryTarget::Skip);
        assert_eq!(delivery.actual_to_recipient, 0);
        assert_eq!(delivery.new_recouped, 2_000_000);
        apply_recoup_transfers(&vault_ai, &backer_ai, &dust_recip_ai, &[], delivery).unwrap();
        assert_eq!(backer_ai.lamports(), 7_000_000);
        assert_eq!(dust_recip_ai.lamports(), 0);
        assert_eq!(vault_ai.lamports(), RENT_FLOOR + 1);

        // 2. Executable recipient with verified `[extension_global, treasury]` redirects surplus to treasury.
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
        let global = GlobalState {
            authority: authority_key,
            treasury: treasury_key,
            bump: global_bump,
            pending_authority: Pubkey::default(),
        };
        let mut global_data = vec![0u8; GlobalState::SPACE];
        global.try_serialize(&mut &mut global_data[..]).unwrap();
        let mut global_lamports = 1_622_400u64;
        let mut treasury_lamports = 10_000_000u64;
        let mut treasury_data = vec![];
        let remaining = vec![
            AccountInfo::new(
                &global_pda,
                false,
                false,
                &mut global_lamports,
                &mut global_data,
                &reg_owner,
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
        ];

        let mut vault2_lamports = RENT_FLOOR + 3_000_000;
        let mut vault2_data = vec![0u8; Advance::SPACE];
        let vault2_ai = AccountInfo::new(
            &pda_key,
            false,
            true,
            &mut vault2_lamports,
            &mut vault2_data,
            &prog_owner,
            false,
            0,
        );
        let delivery_exec = plan_recoup_delivery(
            &backer_ai,
            &exec_recip_ai,
            &remaining,
            2_000_000,
            1_000_000,
            0,
            ZERO_BYTE_RENT,
        )
        .unwrap();
        assert_eq!(delivery_exec.backer_target, DeliveryTarget::Primary);
        assert_eq!(
            delivery_exec.recipient_target,
            DeliveryTarget::RemainingTreasury(1)
        );
        apply_recoup_transfers(
            &vault2_ai,
            &backer_ai,
            &exec_recip_ai,
            &remaining,
            delivery_exec,
        )
        .unwrap();
        assert_eq!(vault2_ai.lamports(), RENT_FLOOR);
        assert_eq!(backer_ai.lamports(), 9_000_000);
        assert_eq!(remaining[1].lamports(), 11_000_000);

        // 3. Anti-grief: normal creditable recipient passed read-only (`is_writable = false`)
        //    with `plan_to_recipient > 0` MUST be rejected.
        let mut ro_recip_lamports = 2_000_000u64;
        let mut ro_recip_data = vec![];
        let ro_recip_ai = AccountInfo::new(
            &recipient_key,
            false,
            false, // dropped write lock on normal wallet!
            &mut ro_recip_lamports,
            &mut ro_recip_data,
            &sys_owner,
            false,
            0,
        );
        assert!(plan_recoup_delivery(
            &backer_ai,
            &ro_recip_ai,
            &[],
            0,
            1_000_000,
            2_000_000,
            ZERO_BYTE_RENT,
        )
        .is_err());
    }
}
