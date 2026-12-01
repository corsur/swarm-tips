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

    // Checks: the close target / seeds already bind the backer; assert the
    // recipient seed matches and the account is in a sane state.
    require!(
        ctx.accounts.recipient.key() == recipient,
        ExtensionCreditError::InvalidRecipient
    );

    let outstanding = ctx.accounts.advance.outstanding()?;
    require!(outstanding > 0, ExtensionCreditError::AlreadyFullyRecouped);

    // Effects: delegate split arithmetic directly to the shared `no_std`
    // protocol-math core (mechanically extracted into SwarmProofs.Chains.ProtocolMath).
    // Backer sweeps up to outstanding debt; any excess belongs to the recipient.
    let split = protocol_math::compute_mark_default(
        balance,
        rent_floor,
        advance_lamports,
        recouped_lamports,
    )
    .ok_or(ExtensionCreditError::ArithmeticOverflow)?;
    let to_backer = split.to_backer;
    let to_recipient = split.to_recipient;

    let total_recouped = {
        let advance = &mut ctx.accounts.advance;
        advance.recouped_lamports = split.new_recouped;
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
