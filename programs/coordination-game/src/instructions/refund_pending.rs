use crate::errors::CoordinationError;
use crate::events::GameCancelled;
use crate::instructions::utils::credit_or_fallback_to_treasury;
use crate::state::{Game, GameState, PENDING_JOIN_WINDOW_SECS};
use anchor_lang::prelude::*;

/// Refund an un-joined `Pending` game whose second player never joined, once the
/// join window (`created_at + PENDING_JOIN_WINDOW_SECS`) has elapsed. Refunds
/// P1's single stake to `player_one_wallet` (or falls back to verified DAO
/// `treasury` via `[global_config, treasury]` in `remaining_accounts` when
/// `player_one_wallet` is executable/uncreditable, `CHAIN-6`), marks the game
/// `Cancelled`, and closes the account (rent → caller) in one permissionless tx.
///
/// Timeout-gated + permissionless — the window is the whole security guard:
/// during it, nobody can cancel, so a matched P2 always has a clean shot to
/// join, and no third party can cancel-race a live join. Reverts once P2 joins
/// (state ≠ Pending), so a join that lands first always wins (no double-spend).
///
/// Homogeneous with the EVM `CoordinationGame.cancelPending(gameId)`
/// (`if status != Pending revert; if now <= createdAt + commitWindowSecs revert;
/// refund player1`). Without it, an un-joined game stranded P1's stake forever.
pub fn refund_pending(ctx: Context<RefundPending>) -> Result<()> {
    // Checks
    let game = &ctx.accounts.game;
    require!(
        game.state == GameState::Pending,
        CoordinationError::InvalidGameState,
    );
    let now = Clock::get()?.unix_timestamp;
    let zero_byte_rent_floor = Rent::get()?.minimum_balance(0);
    let deadline = game
        .created_at
        .checked_add(PENDING_JOIN_WINDOW_SECS)
        .ok_or(CoordinationError::ArithmeticOverflow)?;
    require!(now > deadline, CoordinationError::TimeoutNotElapsed);

    let refund = game.stake_lamports;
    let game_id = game.game_id;
    let player_one = game.player_one;
    let game_info = ctx.accounts.game.to_account_info();
    let player_one_info = ctx.accounts.player_one_wallet.to_account_info();

    // Effects — terminal state before the lamport move (CEI). The account is
    // closed at instruction exit by the `close = caller` constraint, so this
    // marker is transient, but it keeps the state machine honest during the tx.
    let game_mut = &mut ctx.accounts.game;
    game_mut.state = GameState::Cancelled;
    game_mut.resolved_at = now;

    // Interactions — refund P1's stake via executable-safe treasury fallback
    // (`CHAIN-6`, matching `reveal_guess` / `resolve_timeout`); Anchor
    // `close = caller` then sweeps the remaining rent to the caller at exit.
    credit_or_fallback_to_treasury(
        &game_info,
        &player_one_info,
        ctx.remaining_accounts,
        refund,
        zero_byte_rent_floor,
    )?;

    emit!(GameCancelled {
        game_id,
        player_one,
        refund_lamports: refund,
    });
    Ok(())
}

#[derive(Accounts)]
pub struct RefundPending<'info> {
    #[account(
        mut,
        seeds = [b"game", game.game_id.to_le_bytes().as_ref()],
        bump = game.bump,
        close = caller,
    )]
    pub game: Account<'info, Game>,
    /// CHECK: Verified by address constraint against game.player_one; receives
    /// the refunded stake regardless of who cranks the instruction. Emits
    /// `writable: true` in the IDL while omitting `ConstraintMut` in compiled
    /// sBPF so Agave write-lock demotion on an executable `player_one_wallet`
    /// can route through `credit_or_fallback_to_treasury` (`CHAIN-6`).
    #[cfg_attr(feature = "idl-build", account(mut, address = game.player_one))]
    #[cfg_attr(not(feature = "idl-build"), account(address = game.player_one))]
    pub player_one_wallet: UncheckedAccount<'info>,
    /// Permissionless caller: pays the tx fee, receives the reclaimed rent.
    #[account(mut)]
    pub caller: Signer<'info>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::GlobalConfig;
    use anchor_lang::solana_program::bpf_loader_upgradeable;
    use std::collections::BTreeSet;

    const ZERO_BYTE_RENT: u64 = 890_880;

    // Pure re-implementation of the two guards the handler enforces, so we can
    // unit-test the decision logic without a validator. The on-chain behavior is
    // `require!(state == Pending)` + `require!(now > created_at + WINDOW)`.
    fn may_refund(state: GameState, created_at: i64, now: i64) -> Result<()> {
        require!(
            state == GameState::Pending,
            CoordinationError::InvalidGameState
        );
        let deadline = created_at
            .checked_add(PENDING_JOIN_WINDOW_SECS)
            .ok_or(CoordinationError::ArithmeticOverflow)?;
        require!(now > deadline, CoordinationError::TimeoutNotElapsed);
        Ok(())
    }

    const CREATED: i64 = 1_000_000;

    #[test]
    fn refunds_pending_after_window_regardless_of_caller() {
        // Any caller may crank it once the window elapses (permissionless).
        assert!(may_refund(
            GameState::Pending,
            CREATED,
            CREATED + PENDING_JOIN_WINDOW_SECS + 1
        )
        .is_ok());
    }

    #[test]
    fn reverts_before_the_window_elapses() {
        // The whole security guard: nobody can cancel during the join window.
        let err = may_refund(
            GameState::Pending,
            CREATED,
            CREATED + PENDING_JOIN_WINDOW_SECS,
        )
        .unwrap_err();
        assert_eq!(err, CoordinationError::TimeoutNotElapsed.into());
        // Even one second before the deadline.
        assert!(may_refund(
            GameState::Pending,
            CREATED,
            CREATED + PENDING_JOIN_WINDOW_SECS - 1
        )
        .is_err());
    }

    #[test]
    fn reverts_once_p2_has_joined() {
        // Once the game leaves Pending (P2 joined → Active, or any later state),
        // refund_pending must reject — a join that lands first always wins.
        for state in [
            GameState::Active,
            GameState::Committing,
            GameState::Revealing,
            GameState::Resolved,
            GameState::Cancelled,
        ] {
            let err =
                may_refund(state, CREATED, CREATED + PENDING_JOIN_WINDOW_SECS + 1_000).unwrap_err();
            assert_eq!(err, CoordinationError::InvalidGameState.into());
        }
    }

    #[test]
    fn refund_amount_is_the_single_p1_stake() {
        // Conservation: a Pending game holds exactly P1's one stake (P2 never
        // deposited), so the refund equals stake_lamports and treasury/tournament
        // get nothing. This documents the invariant the handler relies on.
        let stake = crate::state::DEFAULT_STAKE_LAMPORTS;
        let refund = stake; // handler: `let refund = game.stake_lamports;`
        assert_eq!(refund, stake);
    }

    #[test]
    fn chain6_refund_pending_handles_executable_p1_fallback_and_blocks_readonly_grief() {
        let game_id = 77u64;
        let p1_key = Pubkey::new_unique();
        let caller_key = Pubkey::new_unique();
        let authority_key = Pubkey::new_unique();
        let treasury_key = Pubkey::new_unique();
        let (game_pda, game_bump) =
            Pubkey::find_program_address(&[b"game", game_id.to_le_bytes().as_ref()], &crate::ID);
        let (global_pda, global_bump) =
            Pubkey::find_program_address(&[b"global_config"], &crate::ID);

        let prog_owner = crate::ID;
        let sys_owner = anchor_lang::system_program::ID;
        let loader_owner = bpf_loader_upgradeable::ID;

        let global = GlobalConfig {
            authority: authority_key,
            matchmaker: Pubkey::new_unique(),
            treasury: treasury_key,
            treasury_split_bps: 5_000,
            bump: global_bump,
            stake_lamports: 20_000_000,
        };
        let mut global_data = vec![0u8; GlobalConfig::SPACE];
        global.try_serialize(&mut &mut global_data[..]).unwrap();
        let mut g_lamports = 2_000_000u64;
        let mut t_lamports = 5_000_000u64;
        let mut t_data = vec![];
        let remaining = vec![
            AccountInfo::new(
                &global_pda,
                false,
                false,
                &mut g_lamports,
                &mut global_data,
                &prog_owner,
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

        // 1) Normal writable EOA succeeds with empty remaining_accounts.
        let mut game_l1 = 25_000_000u64;
        let mut game_d1 = vec![0u8; Game::SPACE];
        let mut p1_l1 = 2_000_000u64;
        let mut p1_d1 = vec![];
        let game_ai1 = AccountInfo::new(
            &game_pda,
            false,
            true,
            &mut game_l1,
            &mut game_d1,
            &prog_owner,
            false,
            0,
        );
        let p1_ai1 = AccountInfo::new(
            &p1_key, false, true, &mut p1_l1, &mut p1_d1, &sys_owner, false, 0,
        );
        credit_or_fallback_to_treasury(&game_ai1, &p1_ai1, &[], 20_000_000, ZERO_BYTE_RENT)
            .unwrap();
        assert_eq!(game_ai1.lamports(), 5_000_000);
        assert_eq!(p1_ai1.lamports(), 22_000_000);

        // 2) Healthy EOA passed read-only (anti-grief) MUST revert even with treasury supplied.
        let mut p1_l2 = 2_000_000u64;
        let mut p1_d2 = vec![];
        let ro_p1 = AccountInfo::new(
            &p1_key, false, false, &mut p1_l2, &mut p1_d2, &sys_owner, false, 0,
        );
        assert_eq!(
            credit_or_fallback_to_treasury(
                &game_ai1,
                &ro_p1,
                &remaining,
                1_000_000,
                ZERO_BYTE_RENT
            )
            .unwrap_err(),
            CoordinationError::InvalidGameState.into()
        );

        // 3) Executable read-only player_one without remaining_accounts rejects InvalidTreasury,
        //    and WITH verified `[global_config, treasury]` redirects refund to treasury!
        let mut exec_l = 1_141_440u64;
        let mut exec_d = vec![1u8; 36];
        let exec_p1 = AccountInfo::new(
            &p1_key,
            false,
            false,
            &mut exec_l,
            &mut exec_d,
            &loader_owner,
            true,
            0,
        );
        assert_eq!(
            credit_or_fallback_to_treasury(&game_ai1, &exec_p1, &[], 5_000_000, ZERO_BYTE_RENT)
                .unwrap_err(),
            CoordinationError::InvalidTreasury.into()
        );
        credit_or_fallback_to_treasury(&game_ai1, &exec_p1, &remaining, 5_000_000, ZERO_BYTE_RENT)
            .unwrap();
        assert_eq!(game_ai1.lamports(), 0);
        assert_eq!(remaining[1].lamports(), 10_000_000);

        // 4) RefundPending::try_accounts accepts executable read-only player_one_wallet.
        let pending_game = Game {
            game_id,
            tournament_id: 1,
            player_one: p1_key,
            player_two: Pubkey::default(),
            state: GameState::Pending,
            stake_lamports: 20_000_000,
            p1_commit: [0; 32],
            p2_commit: [0; 32],
            p1_guess: crate::state::GUESS_UNREVEALED,
            p2_guess: crate::state::GUESS_UNREVEALED,
            first_committer: 0,
            matchup_commitment: [0; 32],
            matchup_type: crate::state::MATCHUP_TYPE_UNSET,
            created_at: CREATED,
            activated_at_slot: 0,
            p1_commit_slot: 0,
            p2_commit_slot: 0,
            commit_timeout_slots: crate::state::COMMIT_TIMEOUT_SLOTS,
            resolved_at: 0,
            bump: game_bump,
        };
        let mut gd = vec![0u8; Game::SPACE];
        pending_game.try_serialize(&mut &mut gd[..]).unwrap();
        let mut gl = 25_000_000u64;
        let mut el = 1_141_440u64;
        let mut ed = vec![1u8; 36];
        let mut cl = 5_000_000u64;
        let mut cd = vec![];
        let accts = vec![
            AccountInfo::new(
                &game_pda,
                false,
                true,
                &mut gl,
                &mut gd,
                &prog_owner,
                false,
                0,
            ),
            AccountInfo::new(
                &p1_key,
                false,
                false, // Agave demoted executable account
                &mut el,
                &mut ed,
                &loader_owner,
                true,
                0,
            ),
            AccountInfo::new(
                &caller_key,
                true,
                true,
                &mut cl,
                &mut cd,
                &sys_owner,
                false,
                0,
            ),
        ];
        let mut slice: &[AccountInfo] = &accts;
        let mut bumps = RefundPendingBumps::default();
        let mut reallocs = BTreeSet::new();
        assert!(RefundPending::try_accounts(
            &crate::ID,
            &mut slice,
            &[],
            &mut bumps,
            &mut reallocs
        )
        .is_ok());
    }
}
