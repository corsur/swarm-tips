use anchor_lang::prelude::*;

use crate::errors::ExtensionCreditError;
use crate::events::AdvanceDefaulted;
use crate::state::Advance;
use crate::transfers::transfer_lamports;

/// Backer marks a default: sweep routed earnings to itself up to the
/// outstanding principal, pay any excess to the recipient, then close (the
/// backer eats the unrecouped remainder; the rent returns to the backer).
/// Rejected once fully recouped — use close_advance. Capping the sweep stops a
/// backer from front-running route_and_recoup to seize the recipient's surplus. CEI: read → record (effect) → sweep (interaction) →
/// close at exit.
pub fn mark_default(ctx: Context<MarkDefault>) -> Result<()> {
    let advance_ai = ctx.accounts.advance.to_account_info();
    let rent_floor = Rent::get()?.minimum_balance(advance_ai.data_len());
    let balance = advance_ai.lamports();

    let backer = ctx.accounts.advance.backer;
    let recipient = ctx.accounts.advance.recipient;
    let advance_lamports = ctx.accounts.advance.advance_lamports;
    let recouped_lamports = ctx.accounts.advance.recouped_lamports;

    // SOL-02: When routed earnings already in the vault cover 100% of the
    // remaining principal, there is no default — require `route_and_recoup` +
    // `close_advance` instead of emitting a spurious `AdvanceDefaulted` event.
    let outstanding = advance_lamports.saturating_sub(recouped_lamports);
    let available = balance.saturating_sub(rent_floor);
    require!(
        available < outstanding,
        ExtensionCreditError::AlreadyFullyRecouped
    );

    // Checks + split plan via Aeneas-extracted `extension-credit-core`,
    // cross-checked against `protocol-math`.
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
            && plan.to_recipient == split.to_recipient
            && plan.new_recouped == split.new_recouped
            && plan.remaining_balance == split.remaining_balance,
        ExtensionCreditError::ArithmeticOverflow
    );

    let to_backer = plan.to_backer;
    let to_recipient = plan.to_recipient;

    let total_recouped = {
        let advance = &mut ctx.accounts.advance;
        advance.recouped_lamports = plan.new_recouped;
        advance.recouped_lamports
    };

    // Interactions: sweep backer's recoupment to backer, remainder to recipient;
    // rent returns to backer via `close`.
    if to_backer > 0 {
        transfer_lamports(
            &advance_ai,
            &ctx.accounts.backer.to_account_info(),
            to_backer,
        )?;
    }
    if to_recipient > 0 {
        transfer_lamports(
            &advance_ai,
            &ctx.accounts.recipient.to_account_info(),
            to_recipient,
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
    /// CHECK: used to derive the PDA seed; bound to advance.recipient.
    /// Writable: receives any routed earnings beyond the outstanding principal.
    #[account(mut)]
    pub recipient: UncheckedAccount<'info>,
}
