use anchor_lang::prelude::*;

use crate::errors::ExtensionCreditError;
use crate::events::AdvanceDefaulted;
use crate::state::Advance;
use crate::transfers::transfer_lamports;

/// Enforces the minimum maturity window (`MIN_DEFAULT_MATURITY_SECS`) before a
/// backer can declare default on an advance (P2-03).
pub(crate) fn check_default_maturity(created_at: i64, now: i64) -> Result<()> {
    let mature = extension_credit_core::is_default_mature(created_at, now)
        .map_err(|err| error!(ExtensionCreditError::from(err)))?;
    require!(mature, ExtensionCreditError::DefaultMaturityNotReached);
    Ok(())
}

/// Backer marks a default: sweep routed earnings to itself (strictly less than
/// outstanding principal), then close (the backer eats the unrecouped remainder;
/// the rent returns to the backer). Rejected once fully recouped or when
/// available balance already covers remaining principal (`SOL-02`) — use
/// `route_and_recoup` + `close_advance` — or before the minimum 24h maturity
/// window has elapsed (`P2-03`). CEI: checks → record (effect) → sweep
/// (interaction) → close at exit.
pub fn mark_default(ctx: Context<MarkDefault>) -> Result<()> {
    let advance_ai = ctx.accounts.advance.to_account_info();
    let live_rent = Rent::get()?.minimum_balance(advance_ai.data_len());
    let rent_floor = ctx.accounts.advance.effective_rent_floor(live_rent);
    let balance = advance_ai.lamports();

    let backer = ctx.accounts.advance.backer;
    let recipient = ctx.accounts.advance.recipient;
    let advance_lamports = ctx.accounts.advance.advance_lamports;
    let recouped_lamports = ctx.accounts.advance.recouped_lamports;
    let created_at = ctx.accounts.advance.created_at;

    // Checks + split plan via Aeneas-extracted `extension-credit-core`,
    // cross-checked against `protocol-math` (enforces `available < outstanding`).
    let plan = extension_credit_core::plan_mark_default(
        ctx.accounts.advance.to_core_state(),
        balance,
        rent_floor,
        ctx.accounts.backer.key() == backer,
        ctx.accounts.recipient.key() == recipient,
    )
    .map_err(|err| error!(ExtensionCreditError::from(err)))?;
    let split = protocol_math::compute_mark_default(
        balance,
        rent_floor,
        advance_lamports,
        recouped_lamports,
    )
    .ok_or(ExtensionCreditError::ArithmeticOverflow)?;
    require!(
        plan.to_backer == split.to_backer
            && plan.to_recipient == 0
            && split.to_recipient == 0
            && plan.new_recouped == split.new_recouped
            && plan.remaining_balance == split.remaining_balance,
        ExtensionCreditError::ArithmeticOverflow
    );

    // Enforce minimum maturity window after `AlreadyFullyRecouped` / ownership checks (P2-03).
    let now = Clock::get()?.unix_timestamp;
    check_default_maturity(created_at, now)?;

    let to_backer = plan.to_backer;

    let total_recouped = {
        let advance = &mut ctx.accounts.advance;
        advance.recouped_lamports = plan.new_recouped;
        advance.recouped_lamports
    };

    // Interactions: sweep partial recoupment to backer; rent returns to backer
    // via `close`. `recipient` receives 0 lamports on default and is read-only
    // so an executable `recipient` cannot block default resolution (`F-P0-04`).
    if to_backer > 0 {
        transfer_lamports(
            &advance_ai,
            &ctx.accounts.backer.to_account_info(),
            to_backer,
        )?;
    }

    emit!(AdvanceDefaulted {
        backer,
        recipient,
        swept_to_backer: to_backer,
        total_recouped,
        advance_lamports,
    });
    Ok(())
}

#[derive(Accounts)]
pub struct MarkDefault<'info> {
    #[account(
        mut,
        close = backer,
        seeds = [b"advance", backer.key().as_ref(), recipient.key().as_ref()],
        bump = advance.bump,
    )]
    pub advance: Account<'info, Advance>,
    #[account(mut)]
    pub backer: Signer<'info>,
    /// CHECK: used only to derive the PDA seed and verify `advance.recipient`.
    /// Read-only so an executable `recipient` (Agave write-lock demotion)
    /// cannot freeze `mark_default` (`F-P0-04` / `S03-P0-01`).
    pub recipient: UncheckedAccount<'info>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use anchor_lang::solana_program::bpf_loader_upgradeable;
    use std::collections::BTreeSet;

    #[test]
    fn p2_03_check_default_maturity_rejects_fresh_advance_and_allows_after_24h() {
        let created_at: i64 = 1_765_000_000;
        let maturity = crate::constants::MIN_DEFAULT_MATURITY_SECS;

        assert_eq!(
            check_default_maturity(created_at, created_at).unwrap_err(),
            ExtensionCreditError::DefaultMaturityNotReached.into()
        );
        assert_eq!(
            check_default_maturity(
                created_at,
                created_at
                    .checked_add(maturity)
                    .unwrap()
                    .checked_sub(1)
                    .unwrap()
            )
            .unwrap_err(),
            ExtensionCreditError::DefaultMaturityNotReached.into()
        );
        assert!(
            check_default_maturity(created_at, created_at.checked_add(maturity).unwrap()).is_ok()
        );
    }

    #[test]
    fn f_p0_04_mark_default_try_accounts_accepts_executable_readonly_recipient() {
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
            rent_lamports: 1_678_080,
            _reserved: [0u8; 8],
        };
        let mut advance_data = vec![0u8; Advance::SPACE];
        advance.try_serialize(&mut &mut advance_data[..]).unwrap();

        let prog_owner = crate::ID;
        let sys_owner = anchor_lang::system_program::ID;
        let mut advance_lamports = 2_178_080u64;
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
                false, // Agave demotes executable accounts to read-only
                &mut recipient_lamports,
                &mut recipient_data,
                &bpf_loader_upgradeable::ID,
                true, // executable!
                0,
            ),
        ];

        let mut slice: &[AccountInfo] = &accounts;
        let mut bumps = MarkDefaultBumps::default();
        let mut reallocs = BTreeSet::new();
        let parsed =
            MarkDefault::try_accounts(&crate::ID, &mut slice, &[], &mut bumps, &mut reallocs);
        assert!(
            parsed.is_ok(),
            "MarkDefault::try_accounts must accept executable read-only recipient: {:?}",
            parsed.err()
        );
    }
}
