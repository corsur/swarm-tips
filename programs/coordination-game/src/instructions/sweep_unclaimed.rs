use crate::errors::CoordinationError;
use crate::events::UnclaimedSwept;
use crate::state::{GlobalConfig, Tournament, TournamentFinalization};
use anchor_lang::prelude::*;

/// Grace period after `max(src.end_time, finalized_at)` before unclaimed
/// lamports may be swept into the next tournament's prize pool. 90 days —
/// long enough that any legitimately-eligible player has had a fair shot
/// to claim even when tournament finalization was delayed (`CHAIN-10`).
pub const UNCLAIMED_GRACE_SECS: i64 = 90 * 24 * 60 * 60;

/// Authority-gated sweep: moves unclaimed lamports from a finalized source
/// tournament into a still-active destination tournament's prize pool.
///
/// The source PDA stays open (rent floor preserved) so its merkle_root and
/// historical fields remain readable on-chain. After the sweep, any player
/// who hadn't called claim_reward by T+grace will find their `claim_reward`
/// fails with InsufficientLamports — that's the social contract.
///
/// State after the sweep:
///   src.lamports() == rent_minimum (account stays open, but empty of pool)
///   dest.lamports() += sweepable
///   dest.prize_lamports += sweepable
pub fn sweep_unclaimed_to_next(ctx: Context<SweepUnclaimedToNext>) -> Result<()> {
    let now = Clock::get()?.unix_timestamp;
    let finalized_at = read_optional_finalized_at(
        &ctx.accounts.src_finalization.to_account_info(),
        ctx.accounts.src_tournament.tournament_id,
    )?;
    // Checks
    validate_sweep_inputs(
        &ctx.accounts.authority.key(),
        &ctx.accounts.global_config,
        &ctx.accounts.src_tournament,
        finalized_at,
        &ctx.accounts.dest_tournament,
        now,
    )?;
    // Compute the sweep amount (lamports above rent floor).
    let rent_minimum = Rent::get()?.minimum_balance(Tournament::SPACE);
    let sweepable = ctx
        .accounts
        .src_tournament
        .to_account_info()
        .lamports()
        .checked_sub(rent_minimum)
        .ok_or(CoordinationError::EmptyPrizePool)?;
    require!(sweepable > 0, CoordinationError::EmptyPrizePool);
    let src_id = ctx.accounts.src_tournament.tournament_id;
    let dest_id = ctx.accounts.dest_tournament.tournament_id;
    // Effects: update src and dest accounting first (CEI ordering).
    ctx.accounts.src_tournament.prize_lamports = 0;
    ctx.accounts.dest_tournament.prize_lamports = ctx
        .accounts
        .dest_tournament
        .prize_lamports
        .checked_add(sweepable)
        .ok_or(CoordinationError::ArithmeticOverflow)?;
    // Interactions: move lamports. Single absolute write of src balance to
    // rent_minimum + add sweepable to dest. Express the sweep directly so a
    // future reader doesn't need to verify that two reads agree.
    let src_info = ctx.accounts.src_tournament.to_account_info();
    let dest_info = ctx.accounts.dest_tournament.to_account_info();
    let dest_new = dest_info
        .lamports()
        .checked_add(sweepable)
        .ok_or(CoordinationError::ArithmeticOverflow)?;
    **src_info.try_borrow_mut_lamports()? = rent_minimum;
    **dest_info.try_borrow_mut_lamports()? = dest_new;
    require!(
        src_info.lamports() == rent_minimum,
        CoordinationError::InvalidGameState,
    );
    emit!(UnclaimedSwept {
        src_tournament_id: src_id,
        dest_tournament_id: dest_id,
        amount: sweepable,
    });
    Ok(())
}

/// Reads `finalized_at` from the canonical `TournamentFinalization` companion PDA
/// (`CHAIN-10`). If the account is uninitialized (System-owned, 0 bytes — a
/// pre-upgrade finalized tournament), returns `Ok(None)` so legacy tournaments
/// remain sweepable after `end_time + UNCLAIMED_GRACE_SECS`. Any initialized
/// program-owned account MUST deserialize cleanly with matching `tournament_id`.
pub(crate) fn read_optional_finalized_at(
    finalization_info: &AccountInfo,
    expected_tournament_id: u64,
) -> Result<Option<i64>> {
    if finalization_info.owner == &anchor_lang::system_program::ID
        && finalization_info.data_is_empty()
    {
        return Ok(None);
    }
    require!(
        finalization_info.owner == &crate::ID,
        CoordinationError::InvalidGameState
    );
    let fin =
        TournamentFinalization::try_deserialize(&mut &finalization_info.try_borrow_data()?[..])
            .map_err(|_| error!(CoordinationError::InvalidGameState))?;
    require!(
        fin.tournament_id == expected_tournament_id,
        CoordinationError::InvalidGameState
    );
    Ok(Some(fin.finalized_at))
}

/// Pure check phase. Authority match, distinct tournaments, src finalized,
/// grace period elapsed from `max(src.end_time, finalized_at)`, dest not yet
/// finalized, dest is_active.
fn validate_sweep_inputs(
    caller_key: &Pubkey,
    global_config: &GlobalConfig,
    src: &Tournament,
    finalized_at: Option<i64>,
    dest: &Tournament,
    now: i64,
) -> Result<()> {
    require!(
        *caller_key == global_config.authority,
        CoordinationError::NotAuthority,
    );
    require!(
        src.tournament_id != dest.tournament_id,
        CoordinationError::DestTournamentInvalid,
    );
    require!(src.finalized, CoordinationError::TournamentNotFinalized);
    let grace_anchor = match finalized_at {
        Some(ts) => src.end_time.max(ts),
        None => src.end_time,
    };
    let grace_deadline = grace_anchor
        .checked_add(UNCLAIMED_GRACE_SECS)
        .ok_or(CoordinationError::ArithmeticOverflow)?;
    require!(
        now > grace_deadline,
        CoordinationError::UnclaimedGracePeriodNotElapsed,
    );
    require!(!dest.finalized, CoordinationError::DestTournamentInvalid);
    require!(
        dest.is_active(now),
        CoordinationError::DestTournamentInvalid,
    );
    Ok(())
}

#[derive(Accounts)]
pub struct SweepUnclaimedToNext<'info> {
    #[account(
        mut,
        seeds = [
            b"tournament",
            src_tournament.tournament_id.to_le_bytes().as_ref(),
        ],
        bump = src_tournament.bump,
    )]
    pub src_tournament: Account<'info, Tournament>,

    #[account(
        mut,
        seeds = [
            b"tournament",
            dest_tournament.tournament_id.to_le_bytes().as_ref(),
        ],
        bump = dest_tournament.bump,
    )]
    pub dest_tournament: Account<'info, Tournament>,

    #[account(
        seeds = [b"global_config"],
        bump = global_config.bump,
    )]
    pub global_config: Account<'info, GlobalConfig>,

    pub authority: Signer<'info>,

    /// CHECK: Trailing canonical companion PDA `[b"tournament_finalization", src_tournament.tournament_id]`
    /// (preserves indices 0..3 for zero-downtime upgrade safety).
    /// Required in the account list so post-upgrade finalized tournaments cannot
    /// omit `finalized_at`; pre-upgrade uninitialized (0-byte System) PDAs fall
    /// back to `src_tournament.end_time` (`CHAIN-10`).
    #[account(
        seeds = [
            b"tournament_finalization",
            src_tournament.tournament_id.to_le_bytes().as_ref(),
        ],
        bump,
    )]
    pub src_finalization: UncheckedAccount<'info>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grace_period_is_90_days() {
        assert_eq!(UNCLAIMED_GRACE_SECS, 90 * 24 * 60 * 60);
        assert_eq!(UNCLAIMED_GRACE_SECS, 7_776_000);
        assert_eq!(Tournament::SPACE, 122);
        assert_eq!(TournamentFinalization::SPACE, 25);
    }

    #[test]
    fn grace_deadline_arithmetic_holds() {
        let end_time: i64 = 1_777_657_939; // T#1's actual end_time
        let deadline = end_time.checked_add(UNCLAIMED_GRACE_SECS).unwrap();
        assert!(deadline > end_time);
        // 90 days after T#1 ended is roughly 2026-07-30
        assert_eq!(deadline, 1_785_433_939);
    }

    #[test]
    fn chain10_sweep_grace_anchors_on_max_of_end_time_and_finalized_at() {
        let authority = Pubkey::new_unique();
        let cfg = GlobalConfig {
            authority,
            matchmaker: Pubkey::new_unique(),
            treasury: Pubkey::new_unique(),
            treasury_split_bps: 5_000,
            bump: 255,
            stake_lamports: 20_000_000,
        };
        let end_time = 1_000_000i64;
        // Tournament finalized 60 days AFTER end_time!
        let finalized_at = end_time + 60 * 24 * 60 * 60;
        let src = Tournament {
            tournament_id: 1,
            authority,
            start_time: end_time - 10_000,
            end_time,
            prize_lamports: 50_000_000,
            game_count: 10,
            finalized: true,
            prize_snapshot: 50_000_000,
            merkle_root: [1u8; 32],
            bump: 254,
        };
        let dest = Tournament {
            tournament_id: 2,
            authority,
            start_time: end_time,
            end_time: finalized_at + UNCLAIMED_GRACE_SECS + 100_000,
            prize_lamports: 0,
            game_count: 0,
            finalized: false,
            prize_snapshot: 0,
            merkle_root: [0u8; 32],
            bump: 253,
        };

        // At end_time + 90d + 1: WOULD have passed under old end_time-only logic,
        // but MUST REJECT because finalized_at + 90d has NOT elapsed yet!
        let old_deadline_plus_1 = end_time + UNCLAIMED_GRACE_SECS + 1;
        assert_eq!(
            validate_sweep_inputs(
                &authority,
                &cfg,
                &src,
                Some(finalized_at),
                &dest,
                old_deadline_plus_1
            )
            .unwrap_err(),
            CoordinationError::UnclaimedGracePeriodNotElapsed.into()
        );
        // At exact finalized_at + 90d: still rejected (strict >).
        assert_eq!(
            validate_sweep_inputs(
                &authority,
                &cfg,
                &src,
                Some(finalized_at),
                &dest,
                finalized_at + UNCLAIMED_GRACE_SECS
            )
            .unwrap_err(),
            CoordinationError::UnclaimedGracePeriodNotElapsed.into()
        );
        // At finalized_at + 90d + 1: SUCCEEDS!
        assert!(validate_sweep_inputs(
            &authority,
            &cfg,
            &src,
            Some(finalized_at),
            &dest,
            finalized_at + UNCLAIMED_GRACE_SECS + 1
        )
        .is_ok());
        // Legacy pre-upgrade tournament (None) still uses end_time + 90d.
        assert!(
            validate_sweep_inputs(&authority, &cfg, &src, None, &dest, old_deadline_plus_1).is_ok()
        );
    }
}
