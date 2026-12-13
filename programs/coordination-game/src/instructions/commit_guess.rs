use crate::errors::CoordinationError;
use crate::events::GuessCommitted;
use crate::state::{Game, GameState};
use anchor_lang::prelude::*;

pub fn commit_guess(ctx: Context<CommitGuess>, commitment: [u8; 32]) -> Result<()> {
    let player_key = ctx.accounts.player.key();
    // Checks
    let is_p1 = validate_committer(&ctx.accounts.game, &player_key, &commitment)?;
    // Effects
    let slot = Clock::get()?.slot;
    record_commit(&mut ctx.accounts.game, is_p1, commitment, slot)?;
    emit!(GuessCommitted {
        game_id: ctx.accounts.game.game_id,
        player: player_key,
        commit_slot: slot,
    });
    Ok(())
}

/// Pure check phase. Verifies game state, commitment-not-zero, caller is
/// a participant, and the slot they'd write isn't already filled. Returns
/// `true` if the caller is player_one.
pub(crate) fn validate_committer(
    game: &Game,
    player_key: &Pubkey,
    commitment: &[u8; 32],
) -> Result<bool> {
    require!(
        game.state == GameState::Active || game.state == GameState::Committing,
        CoordinationError::InvalidGameState,
    );
    // The all-zeros sentinel is reserved for "not yet committed"; rejecting
    // it means a player who tries to submit it can't commit a second time.
    require!(
        *commitment != [0u8; 32],
        CoordinationError::InvalidGameState
    );

    let is_p1 = *player_key == game.player_one;
    let is_p2 = *player_key == game.player_two;
    require!(is_p1 || is_p2, CoordinationError::NotAParticipant);

    let already = if is_p1 {
        game.p1_commit != [0u8; 32]
    } else {
        game.p2_commit != [0u8; 32]
    };
    require!(!already, CoordinationError::AlreadyCommitted);

    // Reject copy-commits against an already-committed opponent (F1-2).
    let opponent_commit = if is_p1 {
        game.p2_commit
    } else {
        game.p1_commit
    };
    require!(
        opponent_commit == [0u8; 32] || *commitment != opponent_commit,
        CoordinationError::InvalidGameState
    );
    Ok(is_p1)
}

/// Pure effect phase. Stores the commitment, transitions state to
/// Committing or Revealing, sets first_committer the first time through,
/// and asserts the postcondition (caller's slot now equals `commitment`).
pub(crate) fn record_commit(
    game: &mut Game,
    is_p1: bool,
    commitment: [u8; 32],
    slot: u64,
) -> Result<()> {
    if is_p1 {
        game.p1_commit = commitment;
        game.p1_commit_slot = slot;
    } else {
        game.p2_commit = commitment;
        game.p2_commit_slot = slot;
    }
    let both_committed = game.p1_commit != [0u8; 32] && game.p2_commit != [0u8; 32];
    if game.first_committer == 0 {
        game.first_committer = if is_p1 { 1 } else { 2 };
    }
    game.state = if both_committed {
        GameState::Revealing
    } else {
        GameState::Committing
    };
    require!(
        game.state == GameState::Revealing || game.state == GameState::Committing,
        CoordinationError::InvalidGameState,
    );
    let stored = if is_p1 {
        game.p1_commit
    } else {
        game.p2_commit
    };
    require!(stored == commitment, CoordinationError::InvalidGameState);
    Ok(())
}

#[derive(Accounts)]
pub struct CommitGuess<'info> {
    #[account(
        mut,
        seeds = [b"game", game.game_id.to_le_bytes().as_ref()],
        bump = game.bump,
    )]
    pub game: Account<'info, Game>,
    pub player: Signer<'info>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_game(p1: Pubkey, p2: Pubkey) -> Game {
        Game {
            game_id: 7,
            tournament_id: 1,
            player_one: p1,
            player_two: p2,
            state: GameState::Active,
            stake_lamports: 1_000_000,
            p1_commit: [0u8; 32],
            p2_commit: [0u8; 32],
            p1_guess: 0,
            p2_guess: 0,
            first_committer: 0,
            p1_commit_slot: 0,
            p2_commit_slot: 0,
            commit_timeout_slots: 100,
            created_at: 10,
            resolved_at: 0,
            activated_at_slot: 50,
            matchup_commitment: [9u8; 32],
            matchup_type: 255,
            bump: 255,
        }
    }

    #[test]
    fn f1_2_rejects_copy_commit_against_opponent_and_allows_distinct_commits() {
        let p1 = Pubkey::new_unique();
        let p2 = Pubkey::new_unique();
        let c1 = [0xAAu8; 32];
        let c2 = [0xBBu8; 32];

        // P1 commits first -> ok.
        let mut game = sample_game(p1, p2);
        assert_eq!(validate_committer(&game, &p1, &c1).unwrap(), true);
        record_commit(&mut game, true, c1, 100).unwrap();

        // P2 attempts to copy P1's exact commitment -> rejected with InvalidGameState.
        let copy_err = validate_committer(&game, &p2, &c1).unwrap_err();
        assert_eq!(copy_err, error!(CoordinationError::InvalidGameState));

        // P2 submits a distinct non-zero commitment -> succeeds.
        assert_eq!(validate_committer(&game, &p2, &c2).unwrap(), false);

        // Symmetric check: P2 commits first, P1 attempts to copy P2 -> rejected with InvalidGameState.
        let mut game2 = sample_game(p1, p2);
        assert_eq!(validate_committer(&game2, &p2, &c2).unwrap(), false);
        record_commit(&mut game2, false, c2, 100).unwrap();
        let copy_err_p1 = validate_committer(&game2, &p1, &c2).unwrap_err();
        assert_eq!(copy_err_p1, error!(CoordinationError::InvalidGameState));
        assert_eq!(validate_committer(&game2, &p1, &c1).unwrap(), true);
    }
}
