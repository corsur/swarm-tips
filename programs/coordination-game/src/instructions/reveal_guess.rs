use crate::errors::CoordinationError;
use crate::events::{GameResolved, GuessRevealed};
use crate::instructions::utils::{
    apply_finalize_effects, compute_finalization, distribute_finalize_lamports,
};
use crate::state::{
    Game, GameState, GlobalConfig, PlayerProfile, Tournament, GUESS_UNREVEALED, MATCHUP_TYPE_UNSET,
    REVEAL_TIMEOUT_SLOTS,
};
use anchor_lang::prelude::*;
use solana_sha256_hasher::hashv;

/// Reveal a guess. The first revealer must also provide `r_matchup` to reveal
/// the matchup type (if still unset). The second revealer may pass `None` or
/// the matching `r_matchup` preimage (idempotent under concurrent reveals, F1-10).
pub fn reveal_guess(
    ctx: Context<RevealGuess>,
    r: [u8; 32],
    r_matchup: Option<[u8; 32]>,
) -> Result<()> {
    let player_key = ctx.accounts.player.key();
    let slot = Clock::get()?.slot;

    // Checks: state + reveal deadline + participant + commitment match.
    let is_p1 = validate_revealer(&ctx.accounts.game, &player_key, slot)?;
    let guess = verify_and_extract_guess(&ctx.accounts.game, is_p1, &r)?;

    // Effects: record the player's guess and (if first revealer) the matchup.
    let game = &mut ctx.accounts.game;
    record_revealed_guess(game, is_p1, guess);
    reveal_matchup_if_first(game, r_matchup)?;

    emit!(GuessRevealed {
        game_id: game.game_id,
        player: player_key
    });

    // Interactions: if both revealed, finalize (transfers + state).
    let both_revealed = game.p1_guess != GUESS_UNREVEALED && game.p2_guess != GUESS_UNREVEALED;
    if both_revealed {
        finalize_game(ctx)?;
    }

    Ok(())
}

/// Pure check: game is in the right state, reveal window has not elapsed (F1-3),
/// the caller is a participant, and they haven't revealed yet. Returns `true`
/// if the caller is player_one.
pub(crate) fn validate_revealer(
    game: &Game,
    player_key: &Pubkey,
    current_slot: u64,
) -> Result<bool> {
    require!(
        game.state == GameState::Revealing,
        CoordinationError::InvalidGameState,
    );
    // F1-3: Enforce reveal slot deadline (exact disjoint partition with
    // `resolve_timeout.rs` `current_slot >= max(p1_commit_slot, p2_commit_slot) + REVEAL_TIMEOUT_SLOTS`).
    let anchor_slot = game.p1_commit_slot.max(game.p2_commit_slot);
    let deadline = anchor_slot
        .checked_add(REVEAL_TIMEOUT_SLOTS)
        .ok_or(CoordinationError::ArithmeticOverflow)?;
    require!(current_slot < deadline, CoordinationError::XDeadlinePassed);

    let is_p1 = *player_key == game.player_one;
    let is_p2 = *player_key == game.player_two;
    require!(is_p1 || is_p2, CoordinationError::NotAParticipant);
    let already_revealed = if is_p1 {
        game.p1_guess != GUESS_UNREVEALED
    } else {
        game.p2_guess != GUESS_UNREVEALED
    };
    require!(!already_revealed, CoordinationError::AlreadyRevealed);
    Ok(is_p1)
}

/// Verify the caller's commitment matches `sha256(r)` and extract the
/// guess bit. Returns the 0/1 guess.
pub(crate) fn verify_and_extract_guess(game: &Game, is_p1: bool, r: &[u8; 32]) -> Result<u8> {
    let computed: [u8; 32] = hashv(&[r.as_ref()]).to_bytes();
    let stored = if is_p1 {
        game.p1_commit
    } else {
        game.p2_commit
    };
    require!(computed == stored, CoordinationError::CommitmentMismatch);
    let guess = r[31] & 1;
    require!(guess <= 1, CoordinationError::InvalidGuessValue);
    Ok(guess)
}

/// Pure effect: store the revealed guess on the correct player slot.
pub(crate) fn record_revealed_guess(game: &mut Game, is_p1: bool, guess: u8) {
    if is_p1 {
        game.p1_guess = guess;
    } else {
        game.p2_guess = guess;
    }
}

/// First revealer provides `r_matchup` to reveal the matchup type. Second
/// revealer may pass `None` OR the exact valid `r_matchup` preimage committed
/// in `game.matchup_commitment` so concurrent reveals do not spuriously revert
/// (`F1-10`, parity with EVM `CoordinationGameV4.sol` EVM-11). Any mismatched
/// `Some(bad)` still reverts `RMatchupMismatch`.
pub(crate) fn reveal_matchup_if_first(game: &mut Game, r_matchup: Option<[u8; 32]>) -> Result<()> {
    if game.matchup_type == MATCHUP_TYPE_UNSET {
        let r_mu = r_matchup.ok_or(error!(CoordinationError::InvalidGameState))?;
        let computed_commitment: [u8; 32] = hashv(&[r_mu.as_ref()]).to_bytes();
        require!(
            computed_commitment == game.matchup_commitment,
            CoordinationError::CommitmentMismatch
        );
        let matchup_type = r_mu[31] & 1;
        require!(matchup_type <= 1, CoordinationError::InvalidGameState);
        game.matchup_type = matchup_type;
    } else if let Some(r_mu) = r_matchup {
        let computed_commitment: [u8; 32] = hashv(&[r_mu.as_ref()]).to_bytes();
        require!(
            computed_commitment == game.matchup_commitment && (r_mu[31] & 1) == game.matchup_type,
            CoordinationError::RMatchupMismatch
        );
    }
    Ok(())
}

fn finalize_game(ctx: Context<RevealGuess>) -> Result<()> {
    let now = Clock::get()?.unix_timestamp;
    let zero_byte_rent_floor = Rent::get()?.minimum_balance(0);
    let game_id = ctx.accounts.game.game_id;
    let tournament_id = ctx.accounts.game.tournament_id;
    let outcome = compute_finalization(
        &ctx.accounts.game,
        ctx.accounts.tournament.finalized,
        ctx.accounts.global_config.treasury_split_bps,
    )?;
    apply_finalize_effects(
        &mut ctx.accounts.tournament,
        &mut ctx.accounts.p1_profile,
        &mut ctx.accounts.p2_profile,
        &mut ctx.accounts.game,
        &outcome,
        tournament_id,
        now,
    )?;
    let p1_guess = ctx.accounts.game.p1_guess;
    let p2_guess = ctx.accounts.game.p2_guess;
    distribute_finalize_lamports(
        &ctx.accounts.game.to_account_info(),
        &ctx.accounts.player_one_wallet.to_account_info(),
        &ctx.accounts.player_two_wallet.to_account_info(),
        &ctx.accounts.treasury.to_account_info(),
        &ctx.accounts.tournament.to_account_info(),
        &outcome,
        zero_byte_rent_floor,
    )?;
    emit!(GameResolved {
        game_id,
        p1_guess,
        p2_guess,
        p1_return: outcome.p1_return,
        p2_return: outcome.p2_return,
        tournament_gain: outcome.tournament_gain,
        treasury_gain: outcome.treasury_share,
    });
    Ok(())
}

#[derive(Accounts)]
pub struct RevealGuess<'info> {
    #[account(
        mut,
        seeds = [b"game", game.game_id.to_le_bytes().as_ref()],
        bump = game.bump,
    )]
    pub game: Account<'info, Game>,
    pub player: Signer<'info>,
    #[account(
        mut,
        seeds = [
            b"player",
            tournament.tournament_id.to_le_bytes().as_ref(),
            game.player_one.as_ref(),
        ],
        bump = p1_profile.bump,
        constraint = p1_profile.wallet == game.player_one,
    )]
    pub p1_profile: Account<'info, PlayerProfile>,
    #[account(
        mut,
        seeds = [
            b"player",
            tournament.tournament_id.to_le_bytes().as_ref(),
            game.player_two.as_ref(),
        ],
        bump = p2_profile.bump,
        constraint = p2_profile.wallet == game.player_two,
    )]
    pub p2_profile: Account<'info, PlayerProfile>,
    #[account(
        mut,
        seeds = [b"tournament", game.tournament_id.to_le_bytes().as_ref()],
        bump = tournament.bump,
    )]
    pub tournament: Account<'info, Tournament>,
    #[account(
        seeds = [b"global_config"],
        bump = global_config.bump,
    )]
    pub global_config: Account<'info, GlobalConfig>,
    /// CHECK: DAO treasury — validated against global_config.treasury
    #[account(mut, address = global_config.treasury)]
    pub treasury: UncheckedAccount<'info>,
    /// CHECK: Destination for player one's stake return — verified by game.player_one.
    /// Emits `writable: true` in the IDL while omitting `ConstraintMut` in the
    /// compiled sBPF runtime so an executable player demoted by Agave cannot freeze
    /// `2× stake` (`F-P0-03` / `PROTO-P0-01`); writability is enforced when paid > 0.
    #[cfg_attr(feature = "idl-build", account(mut, address = game.player_one))]
    #[cfg_attr(not(feature = "idl-build"), account(address = game.player_one))]
    pub player_one_wallet: UncheckedAccount<'info>,
    /// CHECK: Destination for player two's stake return — verified by game.player_two.
    /// Emits `writable: true` in the IDL while omitting `ConstraintMut` in the
    /// compiled sBPF runtime so an executable player demoted by Agave cannot freeze
    /// `2× stake` (`F-P0-03` / `PROTO-P0-01`); writability is enforced when paid > 0.
    #[cfg_attr(feature = "idl-build", account(mut, address = game.player_two))]
    #[cfg_attr(not(feature = "idl-build"), account(address = game.player_two))]
    pub player_two_wallet: UncheckedAccount<'info>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::COMMIT_TIMEOUT_SLOTS;

    fn revealing_game(r_matchup: &[u8; 32]) -> Game {
        let matchup_commitment: [u8; 32] = hashv(&[r_matchup.as_ref()]).to_bytes();
        Game {
            game_id: 1,
            tournament_id: 1,
            player_one: Pubkey::new_unique(),
            player_two: Pubkey::new_unique(),
            state: GameState::Revealing,
            stake_lamports: 50_000_000,
            p1_commit: [0x11; 32],
            p2_commit: [0x22; 32],
            p1_guess: GUESS_UNREVEALED,
            p2_guess: GUESS_UNREVEALED,
            first_committer: 1,
            p1_commit_slot: 200,
            p2_commit_slot: 250,
            commit_timeout_slots: COMMIT_TIMEOUT_SLOTS,
            created_at: 1_700_000_000,
            resolved_at: 0,
            activated_at_slot: 100,
            matchup_commitment,
            matchup_type: MATCHUP_TYPE_UNSET,
            bump: 255,
        }
    }

    #[test]
    fn f1_3_reveal_deadline_enforced_from_latest_commit_slot() {
        let r_mu = [0x01; 32];
        let game = revealing_game(&r_mu);
        let p1 = game.player_one;
        // anchor_slot = max(200, 250) = 250; deadline = 250 + REVEAL_TIMEOUT_SLOTS
        let deadline = 250u64.saturating_add(REVEAL_TIMEOUT_SLOTS);
        assert!(validate_revealer(&game, &p1, deadline.saturating_sub(1)).is_ok());
        assert_eq!(
            validate_revealer(&game, &p1, deadline).unwrap_err(),
            CoordinationError::XDeadlinePassed.into()
        );
    }

    #[test]
    fn f1_10_concurrent_reveal_with_matching_r_matchup_is_idempotent() {
        let mut r_mu = [0x42; 32];
        r_mu[31] = 1; // matchup_type = 1
        let mut game = revealing_game(&r_mu);

        // First revealer reveals matchup_type = 1.
        reveal_matchup_if_first(&mut game, Some(r_mu)).unwrap();
        assert_eq!(game.matchup_type, 1);

        // Second revealer passing None succeeds (backwards compatible).
        reveal_matchup_if_first(&mut game, None).unwrap();

        // Second revealer concurrently passing the EXACT same valid r_matchup succeeds idempotently (F1-10).
        reveal_matchup_if_first(&mut game, Some(r_mu)).unwrap();
        assert_eq!(game.matchup_type, 1);

        // Second revealer passing a wrong/mismatched r_matchup still reverts RMatchupMismatch.
        let mut bad_mu = r_mu;
        bad_mu[0] ^= 0xFF;
        assert_eq!(
            reveal_matchup_if_first(&mut game, Some(bad_mu)).unwrap_err(),
            CoordinationError::RMatchupMismatch.into()
        );
    }
}
