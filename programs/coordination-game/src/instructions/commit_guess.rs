use crate::errors::CoordinationError;
use crate::events::GuessCommitted;
use crate::state::{Game, GameState};
use anchor_lang::prelude::*;

pub fn commit_guess(ctx: Context<CommitGuess>, commitment: [u8; 32]) -> Result<()> {
    let player_key = ctx.accounts.player.key();
    let slot = Clock::get()?.slot;
    // Checks
    let is_p1 = validate_committer(&ctx.accounts.game, &player_key, &commitment, slot)?;
    // Effects
    record_commit(&mut ctx.accounts.game, is_p1, commitment, slot)?;
    emit!(GuessCommitted {
        game_id: ctx.accounts.game.game_id,
        player: player_key,
        commit_slot: slot,
    });
    Ok(())
}

/// Pure check phase. Verifies game state, commit slot deadline (F1-3),
/// commitment-not-zero, caller is a participant, slot isn't already filled,
/// and commitment does not duplicate the opponent's commitment (F1-2).
/// Returns `true` if the caller is player_one.
pub(crate) fn validate_committer(
    game: &Game,
    player_key: &Pubkey,
    commitment: &[u8; 32],
    current_slot: u64,
) -> Result<bool> {
    require!(
        game.state == GameState::Active || game.state == GameState::Committing,
        CoordinationError::InvalidGameState,
    );
    // F1-3: Enforce commit slot deadline (exact disjoint partition with
    // `resolve_timeout.rs` `current_slot >= anchor + commit_timeout_slots`).
    if game.commit_timeout_slots > 0 {
        let anchor_slot = if game.state == GameState::Active {
            game.activated_at_slot
        } else if game.p1_commit != [0u8; 32] {
            game.p1_commit_slot
        } else {
            game.p2_commit_slot
        };
        let deadline = anchor_slot
            .checked_add(game.commit_timeout_slots)
            .ok_or(CoordinationError::ArithmeticOverflow)?;
        require!(current_slot < deadline, CoordinationError::XDeadlinePassed);
    }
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

    // F1-2: Reject copy-commit attacks (mirroring EVM CoordinationGameV4.sol).
    let opponent_commit = if is_p1 {
        game.p2_commit
    } else {
        game.p1_commit
    };
    require!(
        opponent_commit == [0u8; 32] || *commitment != opponent_commit,
        CoordinationError::CommitmentMismatch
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
    use crate::state::{COMMIT_TIMEOUT_SLOTS, GUESS_UNREVEALED, MATCHUP_TYPE_UNSET};

    fn active_game() -> Game {
        Game {
            game_id: 1,
            tournament_id: 1,
            player_one: Pubkey::new_unique(),
            player_two: Pubkey::new_unique(),
            state: GameState::Active,
            stake_lamports: 50_000_000,
            p1_commit: [0u8; 32],
            p2_commit: [0u8; 32],
            p1_guess: GUESS_UNREVEALED,
            p2_guess: GUESS_UNREVEALED,
            first_committer: 0,
            p1_commit_slot: 0,
            p2_commit_slot: 0,
            commit_timeout_slots: COMMIT_TIMEOUT_SLOTS,
            created_at: 1_700_000_000,
            resolved_at: 0,
            activated_at_slot: 100,
            matchup_commitment: [9u8; 32],
            matchup_type: MATCHUP_TYPE_UNSET,
            bump: 255,
        }
    }

    #[test]
    fn f1_2_copy_commit_is_rejected_for_second_committer() {
        let mut game = active_game();
        let p1 = game.player_one;
        let p2 = game.player_two;
        let c1 = [0xAA; 32];
        let c2 = [0xBB; 32];

        // P1 commits first within window.
        let is_p1 = validate_committer(&game, &p1, &c1, 150).unwrap();
        assert!(is_p1);
        record_commit(&mut game, true, c1, 150).unwrap();

        // P2 attempting to copy P1's exact commitment MUST be rejected (F1-2).
        assert_eq!(
            validate_committer(&game, &p2, &c1, 160).unwrap_err(),
            CoordinationError::CommitmentMismatch.into()
        );

        // Distinct commitment from P2 succeeds.
        let is_p1_second = validate_committer(&game, &p2, &c2, 160).unwrap();
        assert!(!is_p1_second);
    }

    #[test]
    fn f1_3_commit_deadline_enforced_in_active_and_committing() {
        let mut game = active_game();
        let p1 = game.player_one;
        let p2 = game.player_two;
        let c1 = [0x11; 32];
        let c2 = [0x22; 32];

        // Active: deadline = activated_at_slot (100) + COMMIT_TIMEOUT_SLOTS.
        let active_deadline = game.activated_at_slot.saturating_add(COMMIT_TIMEOUT_SLOTS);
        assert_eq!(
            validate_committer(&game, &p1, &c1, active_deadline).unwrap_err(),
            CoordinationError::XDeadlinePassed.into()
        );
        assert!(validate_committer(&game, &p1, &c1, active_deadline.saturating_sub(1)).is_ok());

        // Transition to Committing at slot 200.
        record_commit(&mut game, true, c1, 200).unwrap();
        let commit_deadline = 200u64.saturating_add(COMMIT_TIMEOUT_SLOTS);
        assert_eq!(
            validate_committer(&game, &p2, &c2, commit_deadline).unwrap_err(),
            CoordinationError::XDeadlinePassed.into()
        );
        assert!(validate_committer(&game, &p2, &c2, commit_deadline.saturating_sub(1)).is_ok());
    }
}
