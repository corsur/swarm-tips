use crate::errors::CoordinationError;
use crate::payoff::resolve_game;
use crate::state::{
    Game, GameState, PlayerProfile, Tournament, COMMIT_TIMEOUT_SLOTS, GUESS_SAME_TEAM,
    GUESS_UNREVEALED, MATCHUP_TYPE_UNSET, REVEAL_TIMEOUT_SLOTS,
};
use anchor_lang::prelude::*;

/// Transfer lamports directly out of a program-owned PDA.
///
/// Used by reveal_guess, resolve_timeout, claim_reward, and xchain to move
/// lamports out of PDAs. Enforces program ownership, writable non-executable
/// destination, distinct accounts, and sufficient source balance.
pub fn transfer_lamports(from: &AccountInfo, to: &AccountInfo, lamports: u64) -> Result<()> {
    if lamports == 0 {
        return Ok(());
    }
    require!(
        *from.owner == crate::ID,
        CoordinationError::InvalidGameState
    );
    require_keys_neq!(from.key(), to.key(), CoordinationError::InvalidGameState);
    require!(
        to.is_writable && !to.executable,
        CoordinationError::InvalidGameState
    );
    // Precondition: source account must have enough lamports
    require!(
        from.lamports() >= lamports,
        CoordinationError::InsufficientLamports
    );
    **from.try_borrow_mut_lamports()? = from
        .lamports()
        .checked_sub(lamports)
        .ok_or(CoordinationError::ArithmeticOverflow)?;
    **to.try_borrow_mut_lamports()? = to
        .lamports()
        .checked_add(lamports)
        .ok_or(CoordinationError::ArithmeticOverflow)?;
    Ok(())
}

/// Rejects zero, program IDs, native loaders, builtin programs, and sysvars
/// (covering every non-executable account whose write lock Agave demotes).
pub fn is_forbidden_payout_pubkey(pk: &Pubkey) -> bool {
    use anchor_lang::solana_program::{bpf_loader_upgradeable, sysvar};
    const ED25519_ID: Pubkey =
        Pubkey::from_str_const("Ed25519SigVerify111111111111111111111111111");
    const SECP256K1_ID: Pubkey =
        Pubkey::from_str_const("KeccakSecp256k11111111111111111111111111111");
    const BPF_LOADER_ID: Pubkey =
        Pubkey::from_str_const("BPFLoader2111111111111111111111111111111111");
    const BPF_LOADER_DEPRECATED_ID: Pubkey =
        Pubkey::from_str_const("BPFLoader1111111111111111111111111111111111");
    const LOADER_V4_ID: Pubkey =
        Pubkey::from_str_const("LoaderV411111111111111111111111111111111111");
    const COMPUTE_BUDGET_ID: Pubkey =
        Pubkey::from_str_const("ComputeBudget111111111111111111111111111111");
    const CONFIG_ID: Pubkey = Pubkey::from_str_const("Config1111111111111111111111111111111111111");
    const STAKE_ID: Pubkey = Pubkey::from_str_const("Stake11111111111111111111111111111111111111");
    const VOTE_ID: Pubkey = Pubkey::from_str_const("Vote111111111111111111111111111111111111111");
    const ADDRESS_LOOKUP_TABLE_ID: Pubkey =
        Pubkey::from_str_const("AddressLookupTab1e1111111111111111111111111");
    const LAST_RESTART_SLOT_SYSVAR_ID: Pubkey =
        Pubkey::from_str_const("SysvarLastRestartS1ot1111111111111111111111");
    const EPOCH_REWARDS_SYSVAR_ID: Pubkey =
        Pubkey::from_str_const("SysvarEpochRewards1111111111111111111111111");

    *pk == Pubkey::default()
        || *pk == crate::ID
        || *pk == anchor_lang::system_program::ID
        || *pk == sysvar::clock::ID
        || *pk == sysvar::rent::ID
        || *pk == sysvar::slot_hashes::ID
        || *pk == sysvar::instructions::ID
        || *pk == sysvar::epoch_schedule::ID
        || *pk == sysvar::stake_history::ID
        || *pk == sysvar::recent_blockhashes::ID
        || *pk == sysvar::fees::ID
        || *pk == sysvar::rewards::ID
        || *pk == sysvar::slot_history::ID
        || *pk == LAST_RESTART_SLOT_SYSVAR_ID
        || *pk == EPOCH_REWARDS_SYSVAR_ID
        || *pk == ED25519_ID
        || *pk == SECP256K1_ID
        || *pk == BPF_LOADER_ID
        || *pk == BPF_LOADER_DEPRECATED_ID
        || *pk == LOADER_V4_ID
        || *pk == COMPUTE_BUDGET_ID
        || *pk == CONFIG_ID
        || *pk == STAKE_ID
        || *pk == VOTE_ID
        || *pk == ADDRESS_LOOKUP_TABLE_ID
        || *pk == bpf_loader_upgradeable::ID
}

/// Returns `true` iff `dest` cannot be credited `amount` lamports by the Solana
/// runtime under any write-lock configuration (`F-P0-03` / `PROTO-P0-01`).
pub fn is_intrinsically_uncreditable(
    dest: &AccountInfo,
    amount: u64,
    zero_byte_rent_floor: u64,
) -> bool {
    if dest.executable || is_forbidden_payout_pubkey(&dest.key()) {
        return true;
    }
    dest.owner == &anchor_lang::system_program::ID
        && dest.data_is_empty()
        && dest.lamports().saturating_add(amount) < zero_byte_rent_floor
}

/// Destination selector for executable-safe payouts (`F-P0-03` / `PROTO-P0-01`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CreditDestination {
    Primary,
    TreasuryFallback,
}

/// Resolves whether `amount` lamports credit `primary` directly or redirect to
/// `treasury` when `primary` is executable/forbidden/sub-rent uncreditable.
/// Requires `primary.is_writable` whenever `primary` IS creditable so a
/// malicious permissionless caller cannot divert an honest player's payout.
pub fn resolve_credit_destination(
    primary: &AccountInfo,
    treasury: &AccountInfo,
    amount: u64,
    zero_byte_rent_floor: u64,
) -> Result<CreditDestination> {
    if is_intrinsically_uncreditable(primary, amount, zero_byte_rent_floor) {
        require!(
            treasury.is_writable && !treasury.executable,
            CoordinationError::InvalidTreasury
        );
        return Ok(CreditDestination::TreasuryFallback);
    }
    require!(primary.is_writable, CoordinationError::InvalidGameState);
    Ok(CreditDestination::Primary)
}

/// Transfer `lamports` to `primary_to` if creditable, or redirect to `treasury`
/// when `primary_to` is executable or otherwise intrinsically uncreditable.
/// Skips `primary_to` completely when `lamports == 0`.
pub fn transfer_lamports_or_fallback(
    from: &AccountInfo,
    primary_to: &AccountInfo,
    treasury: &AccountInfo,
    lamports: u64,
    zero_byte_rent_floor: u64,
) -> Result<()> {
    if lamports == 0 {
        return Ok(());
    }
    match resolve_credit_destination(primary_to, treasury, lamports, zero_byte_rent_floor)? {
        CreditDestination::Primary => transfer_lamports(from, primary_to, lamports),
        CreditDestination::TreasuryFallback => transfer_lamports(from, treasury, lamports),
    }
}

/// Upper bound on `remaining_accounts` inspected when resolving verified
/// `[global_config, treasury]` fallback accounts (Anchor Rule 2).
const MAX_FALLBACK_SCAN_ACCOUNTS: usize = 6;

/// Credit `lamports` from PDA `from` to `primary_to`, or fall back to the
/// protocol `treasury` verified via `[global_config, treasury]` in
/// `remaining_accounts` when `primary_to` is executable or intrinsically
/// uncreditable (`CHAIN-6` / `F-P0-03`).
///
/// Anti-grief guarantee: when `primary_to` IS creditable, it MUST be writable
/// (`primary_to.is_writable`); a permissionless cranker cannot strip the write
/// lock on an honest EOA to divert its refund to `treasury`.
pub fn credit_or_fallback_to_treasury(
    from: &AccountInfo,
    primary_to: &AccountInfo,
    remaining_accounts: &[AccountInfo],
    lamports: u64,
    zero_byte_rent_floor: u64,
) -> Result<()> {
    if lamports == 0 {
        return Ok(());
    }
    if !is_intrinsically_uncreditable(primary_to, lamports, zero_byte_rent_floor) {
        require!(primary_to.is_writable, CoordinationError::InvalidGameState);
        return transfer_lamports(from, primary_to, lamports);
    }
    let (expected_global, _) = Pubkey::find_program_address(&[b"global_config"], &crate::ID);
    let mut global_opt: Option<crate::state::GlobalConfig> = None;
    for info in remaining_accounts.iter().take(MAX_FALLBACK_SCAN_ACCOUNTS) {
        if info.owner == &crate::ID && info.key() == expected_global {
            let parsed =
                crate::state::GlobalConfig::try_deserialize(&mut &info.try_borrow_data()?[..])
                    .map_err(|_| error!(CoordinationError::InvalidTreasury))?;
            global_opt = Some(parsed);
            break;
        }
    }
    let global = global_opt.ok_or_else(|| error!(CoordinationError::InvalidTreasury))?;
    let treasury_info = remaining_accounts
        .iter()
        .take(MAX_FALLBACK_SCAN_ACCOUNTS)
        .find(|info| info.key() == global.treasury && info.is_writable && !info.executable)
        .ok_or_else(|| error!(CoordinationError::InvalidTreasury))?;
    transfer_lamports(from, treasury_info, lamports)
}

/// Safely closes a program-owned PDA, transferring 100% of its lamports to `dest`,
/// zeroing data in a scoped borrow (Q1 rule), reassigning to System, and resizing to 0.
pub fn close_pda(from: &AccountInfo, dest: &AccountInfo) -> Result<()> {
    require!(
        *from.owner == crate::ID,
        CoordinationError::InvalidGameState
    );
    require_keys_neq!(from.key(), dest.key(), CoordinationError::InvalidGameState);
    require!(
        dest.is_writable && !dest.executable,
        CoordinationError::InvalidGameState
    );

    let lamports = from.lamports();
    let new_dest = dest
        .lamports()
        .checked_add(lamports)
        .ok_or(CoordinationError::ArithmeticOverflow)?;
    {
        from.try_borrow_mut_data()?.fill(0);
    }
    **from.try_borrow_mut_lamports()? = 0;
    **dest.try_borrow_mut_lamports()? = new_dest;

    from.assign(&anchor_lang::system_program::ID);
    from.resize(0)?;

    require!(
        from.lamports() == 0 && from.owner == &anchor_lang::system_program::ID,
        CoordinationError::InvalidGameState
    );
    Ok(())
}

/// Split result from `compute_treasury_split`.
pub struct TreasurySplit {
    pub treasury_share: u64,
    pub tournament_share: u64,
}

/// Compute the treasury/tournament split for pool gains.
///
/// Uses u128 intermediate to prevent overflow on large amounts.
/// Postcondition: `treasury_share + tournament_share == total`.
pub fn compute_treasury_split(total: u64, treasury_split_bps: u16) -> Result<TreasurySplit> {
    // Preconditions: total > 0 and bps within valid range
    require!(total > 0, CoordinationError::ArithmeticOverflow);
    require!(
        (crate::state::MIN_TREASURY_SPLIT_BPS..=crate::state::MAX_TREASURY_SPLIT_BPS)
            .contains(&treasury_split_bps),
        CoordinationError::InvalidTreasurySplitBps,
    );

    let total_128 = u128::from(total);
    let bps_128 = u128::from(treasury_split_bps);
    let treasury_128 = total_128
        .checked_mul(bps_128)
        .ok_or(CoordinationError::ArithmeticOverflow)?
        .checked_div(10_000)
        .ok_or(CoordinationError::ArithmeticOverflow)?;

    let treasury_share =
        u64::try_from(treasury_128).map_err(|_| CoordinationError::ArithmeticOverflow)?;
    let tournament_share = total
        .checked_sub(treasury_share)
        .ok_or(CoordinationError::ArithmeticOverflow)?;

    // Postcondition: shares sum to total
    require!(
        treasury_share
            .checked_add(tournament_share)
            .ok_or(CoordinationError::ArithmeticOverflow)?
            == total,
        CoordinationError::ArithmeticOverflow,
    );

    Ok(TreasurySplit {
        treasury_share,
        tournament_share,
    })
}

/// Outcome of `compute_finalization` — the values both `reveal_guess` and
/// `reveal_guess_session` need to commit. Computed once before any state
/// mutation; the caller hands the same values to `apply_finalize_effects`
/// (state) and `distribute_finalize_lamports` (interactions).
pub struct FinalizeOutcome {
    pub p1_return: u64,
    pub p2_return: u64,
    pub tournament_gain: u64,
    pub treasury_share: u64,
    pub tournament_share: u64,
    pub p1_won: bool,
    pub p2_won: bool,
    pub tournament_finalized: bool,
}

/// Pure-compute step shared by both reveal handlers. Always evaluates the real
/// payoff matrix (removing the `now > tournament_end_time` free-roll refund
/// where a losing second revealer could stall past `end_time` for a full
/// stake refund). If the tournament was already finalized before resolution,
/// any `tournament_gain` routes to `treasury_share` so lamports are never
/// stranded above `prize_snapshot`.
pub fn compute_finalization(
    game: &Game,
    tournament_finalized: bool,
    treasury_split_bps: u16,
) -> Result<FinalizeOutcome> {
    let resolution = resolve_game(
        game.matchup_type,
        game.p1_guess,
        game.p2_guess,
        game.stake_lamports,
        game.first_committer,
    )?;
    let p1_return = resolution.p1_return;
    let p2_return = resolution.p2_return;
    let tournament_gain = resolution.tournament_gain;

    let correct_guess = if game.matchup_type == 0 {
        GUESS_SAME_TEAM
    } else {
        crate::state::GUESS_DIFF_TEAM
    };
    let p1_correct = game.p1_guess == correct_guess;
    let p2_correct = game.p2_guess == correct_guess;
    let (p1_won, p2_won) = if game.matchup_type == 1 && p1_correct && p2_correct {
        // Heterogeneous both-correct: only pot-winner earns a win.
        (p1_return > p2_return, p2_return > p1_return)
    } else {
        (p1_correct, p2_correct)
    };

    // Compute treasury/tournament split exactly once.
    let (treasury_share, tournament_share) = if tournament_gain > 0 {
        if tournament_finalized {
            (tournament_gain, 0)
        } else {
            let split = compute_treasury_split(tournament_gain, treasury_split_bps)?;
            (split.treasury_share, split.tournament_share)
        }
    } else {
        (0, 0)
    };

    Ok(FinalizeOutcome {
        p1_return,
        p2_return,
        tournament_gain,
        treasury_share,
        tournament_share,
        p1_won,
        p2_won,
        tournament_finalized,
    })
}

/// Apply the state mutations for a finalized reveal: tournament
/// counters, player profile updates, and the Game state transition.
/// Pure CEI Effects step — no I/O.
pub fn apply_finalize_effects(
    tournament: &mut Tournament,
    p1_profile: &mut PlayerProfile,
    p2_profile: &mut PlayerProfile,
    game: &mut Game,
    outcome: &FinalizeOutcome,
    tournament_id: u64,
    now: i64,
) -> Result<()> {
    if !outcome.tournament_finalized {
        tournament.game_count = tournament
            .game_count
            .checked_add(1)
            .ok_or(CoordinationError::ArithmeticOverflow)?;
        if outcome.tournament_share > 0 {
            tournament.prize_lamports = tournament
                .prize_lamports
                .checked_add(outcome.tournament_share)
                .ok_or(CoordinationError::ArithmeticOverflow)?;
        }
        require!(
            tournament.game_count >= 1,
            CoordinationError::ArithmeticOverflow,
        );
        p1_profile.update_after_game(outcome.p1_won, tournament_id)?;
        p2_profile.update_after_game(outcome.p2_won, tournament_id)?;
    }
    game.state = GameState::Resolved;
    game.resolved_at = now;
    require!(
        game.state == GameState::Resolved,
        CoordinationError::InvalidGameState
    );
    require!(game.resolved_at == now, CoordinationError::InvalidGameState);
    Ok(())
}

/// Lamport interactions for a finalized reveal. Caller passes the
/// `AccountInfo`s rather than typed accounts because the two reveal
/// variants have different `Accounts` structs. Executable/uncreditable
/// player accounts fall back to `treasury` so a losing or winning executable
/// EOA can never freeze `2× stake + rent` (`F-P0-03` / `PROTO-P0-01`).
pub fn distribute_finalize_lamports(
    game_info: &AccountInfo,
    p1_wallet: &AccountInfo,
    p2_wallet: &AccountInfo,
    treasury_info: &AccountInfo,
    tournament_info: &AccountInfo,
    outcome: &FinalizeOutcome,
    zero_byte_rent_floor: u64,
) -> Result<()> {
    transfer_lamports_or_fallback(
        game_info,
        p1_wallet,
        treasury_info,
        outcome.p1_return,
        zero_byte_rent_floor,
    )?;
    transfer_lamports_or_fallback(
        game_info,
        p2_wallet,
        treasury_info,
        outcome.p2_return,
        zero_byte_rent_floor,
    )?;
    if outcome.tournament_gain > 0 {
        transfer_lamports(game_info, treasury_info, outcome.treasury_share)?;
        transfer_lamports(game_info, tournament_info, outcome.tournament_share)?;
    }
    Ok(())
}

/// Validate the end-of-tournament cutoff: no games may start within
/// `commit_timeout + reveal_timeout` of the tournament's end_time. Used
/// by both `create_game` and `create_game_session`.
pub fn validate_tournament_cutoff(now: i64, end_time: i64) -> Result<()> {
    let cutoff_slots = COMMIT_TIMEOUT_SLOTS
        .checked_add(REVEAL_TIMEOUT_SLOTS)
        .ok_or(CoordinationError::ArithmeticOverflow)?;
    let slots_per_second: u64 = 2;
    let cutoff_seconds = cutoff_slots
        .checked_div(slots_per_second)
        .ok_or(CoordinationError::ArithmeticOverflow)?;
    let cutoff_seconds_i64 =
        i64::try_from(cutoff_seconds).map_err(|_| CoordinationError::ArithmeticOverflow)?;
    let cutoff_timestamp = now
        .checked_add(cutoff_seconds_i64)
        .ok_or(CoordinationError::ArithmeticOverflow)?;
    require!(
        cutoff_timestamp < end_time,
        CoordinationError::OutsideTournamentWindow,
    );
    Ok(())
}

/// Initialize a freshly-allocated `Game` PDA with the same field set
/// regardless of which entry point (`create_game` or
/// `create_game_session`) created it. The two handlers were ~95%
/// duplicate before this helper was added — keep them in lockstep
/// here.
#[allow(clippy::too_many_arguments)]
pub fn init_game(
    game: &mut Game,
    game_id: u64,
    tournament_id: u64,
    player_one: Pubkey,
    stake_lamports: u64,
    matchup_commitment: [u8; 32],
    now: i64,
    bump: u8,
) {
    game.game_id = game_id;
    game.tournament_id = tournament_id;
    game.player_one = player_one;
    game.player_two = Pubkey::default();
    game.state = GameState::Pending;
    game.stake_lamports = stake_lamports;
    game.p1_commit = [0u8; 32];
    game.p2_commit = [0u8; 32];
    game.p1_guess = GUESS_UNREVEALED;
    game.p2_guess = GUESS_UNREVEALED;
    game.first_committer = 0;
    game.p1_commit_slot = 0;
    game.p2_commit_slot = 0;
    game.commit_timeout_slots = COMMIT_TIMEOUT_SLOTS;
    game.created_at = now;
    game.resolved_at = 0;
    game.activated_at_slot = 0;
    game.matchup_commitment = matchup_commitment;
    game.matchup_type = MATCHUP_TYPE_UNSET;
    game.bump = bump;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_50_50_even_amount() {
        // 100_000_000 lamports at 5000 bps = 50/50
        let result = compute_treasury_split(100_000_000, 5_000).unwrap();
        assert_eq!(result.treasury_share, 50_000_000);
        assert_eq!(result.tournament_share, 50_000_000);
        assert_eq!(result.treasury_share + result.tournament_share, 100_000_000);
    }

    #[test]
    fn split_20_80_minimum_bps() {
        // 100_000_000 at 2000 bps (minimum) = 20% treasury, 80% tournament
        let result = compute_treasury_split(100_000_000, 2_000).unwrap();
        assert_eq!(result.treasury_share, 20_000_000);
        assert_eq!(result.tournament_share, 80_000_000);
    }

    #[test]
    fn split_80_20_maximum_bps() {
        // 100_000_000 at 8000 bps (maximum) = 80% treasury, 20% tournament
        let result = compute_treasury_split(100_000_000, 8_000).unwrap();
        assert_eq!(result.treasury_share, 80_000_000);
        assert_eq!(result.tournament_share, 20_000_000);
    }

    #[test]
    fn split_odd_amount_truncates_treasury_remainder_to_tournament() {
        // 3 lamports at 5000 bps: treasury = 3*5000/10000 = 1, tournament = 2
        let result = compute_treasury_split(3, 5_000).unwrap();
        assert_eq!(result.treasury_share, 1);
        assert_eq!(result.tournament_share, 2);
        assert_eq!(result.treasury_share + result.tournament_share, 3);
    }

    #[test]
    fn split_single_lamport() {
        // 1 lamport at 5000 bps: treasury = 0, tournament = 1
        let result = compute_treasury_split(1, 5_000).unwrap();
        assert_eq!(result.treasury_share, 0);
        assert_eq!(result.tournament_share, 1);
    }

    #[test]
    fn split_large_amount_no_overflow() {
        // u64::MAX / 2 to avoid overflow in the test assertion itself
        let large = u64::MAX / 2;
        let result = compute_treasury_split(large, 5_000).unwrap();
        assert_eq!(result.treasury_share + result.tournament_share, large);
    }

    #[test]
    fn split_rejects_zero_total() {
        let result = compute_treasury_split(0, 5_000);
        assert!(result.is_err());
    }

    #[test]
    fn split_rejects_bps_below_minimum() {
        let result = compute_treasury_split(100_000, 1_999);
        assert!(result.is_err());
    }

    #[test]
    fn split_rejects_bps_above_maximum() {
        let result = compute_treasury_split(100_000, 8_001);
        assert!(result.is_err());
    }

    #[test]
    fn split_typical_game_stake() {
        // 0.05 SOL = 50_000_000 lamports per player, 2S = 100_000_000
        // At default 5000 bps: 50M treasury, 50M tournament
        let two_s = 100_000_000u64;
        let result = compute_treasury_split(two_s, 5_000).unwrap();
        assert_eq!(result.treasury_share, 50_000_000);
        assert_eq!(result.tournament_share, 50_000_000);
    }

    #[test]
    fn compute_finalization_evaluates_real_payoff_and_routes_finalized_gain_to_treasury() {
        let mut game = Game {
            game_id: 1,
            tournament_id: 1,
            player_one: Pubkey::new_unique(),
            player_two: Pubkey::new_unique(),
            state: GameState::Active,
            stake_lamports: 50_000_000,
            p1_commit: [0u8; 32],
            p2_commit: [0u8; 32],
            p1_guess: crate::state::GUESS_DIFF_TEAM,
            p2_guess: crate::state::GUESS_DIFF_TEAM,
            first_committer: 1,
            p1_commit_slot: 10,
            p2_commit_slot: 11,
            commit_timeout_slots: COMMIT_TIMEOUT_SLOTS,
            created_at: 1_000,
            resolved_at: 0,
            activated_at_slot: 9,
            matchup_commitment: [0u8; 32],
            matchup_type: 0, // homogeneous, so both guesses are wrong -> 2S = 100M gain
            bump: 255,
        };

        // Active tournament: 50/50 split between treasury and tournament pool (no free-roll refund).
        let active_outcome = compute_finalization(&game, false, 5_000).unwrap();
        assert_eq!(active_outcome.p1_return, 0);
        assert_eq!(active_outcome.p2_return, 0);
        assert_eq!(active_outcome.tournament_gain, 100_000_000);
        assert_eq!(active_outcome.treasury_share, 50_000_000);
        assert_eq!(active_outcome.tournament_share, 50_000_000);

        // Already-finalized tournament: real payoff still applies, and all pool gain routes to treasury
        // so zero lamports are stranded above prize_snapshot.
        let finalized_outcome = compute_finalization(&game, true, 5_000).unwrap();
        assert_eq!(finalized_outcome.p1_return, 0);
        assert_eq!(finalized_outcome.p2_return, 0);
        assert_eq!(finalized_outcome.tournament_gain, 100_000_000);
        assert_eq!(finalized_outcome.treasury_share, 100_000_000);
        assert_eq!(finalized_outcome.tournament_share, 0);

        // Heterogeneous pot-winner still wins 2S even if tournament already finalized.
        game.matchup_type = 1;
        let het_outcome = compute_finalization(&game, true, 5_000).unwrap();
        assert_eq!(het_outcome.p1_return, 100_000_000);
        assert_eq!(het_outcome.p2_return, 0);
        assert!(het_outcome.p1_won && !het_outcome.p2_won);
    }

    #[test]
    fn f_p0_03_distribute_finalize_lamports_handles_executable_players_and_blocks_ro_grief() {
        use anchor_lang::solana_program::bpf_loader_upgradeable;

        const ZERO_BYTE_RENT: u64 = 890_880;
        let game_key = Pubkey::new_unique();
        let p1_key = Pubkey::new_unique();
        let p2_key = Pubkey::new_unique();
        let treasury_key = Pubkey::new_unique();
        let tournament_key = Pubkey::new_unique();
        let prog_owner = crate::ID;
        let sys_owner = anchor_lang::system_program::ID;
        let loader_owner = bpf_loader_upgradeable::ID;

        // 1. Executable P1 wins 2S while executable P2 receives 0 -> P1's 2S redirects to treasury,
        //    P2 (0 payout) is skipped cleanly, total lamports strictly conserved.
        //    Use Solana-layout-aligned backing for `game_ai` because `close_pda` calls
        //    `AccountInfo::resize(0)` which reads `*(key - 4)` and writes `*(data - 8)`.
        #[repr(C, align(8))]
        struct ResizableAccountBacking {
            _pad: u32,
            original_data_len: u32,
            key: Pubkey,
            owner: Pubkey,
            lamports: u64,
            data_len_prefix: u64,
            data: [u8; 64],
        }
        assert_eq!(
            std::mem::offset_of!(ResizableAccountBacking, key).checked_sub(std::mem::offset_of!(
                ResizableAccountBacking,
                original_data_len
            )),
            Some(4)
        );
        assert_eq!(
            std::mem::offset_of!(ResizableAccountBacking, data).checked_sub(std::mem::offset_of!(
                ResizableAccountBacking,
                data_len_prefix
            )),
            Some(8)
        );
        let mut game_backing = ResizableAccountBacking {
            _pad: 0,
            original_data_len: 64,
            key: game_key,
            owner: prog_owner,
            lamports: 102_000_000u64,
            data_len_prefix: 64,
            data: [0u8; 64],
        };
        let mut p1_l = 1_141_440u64;
        let mut p1_d = vec![1u8; 36];
        let mut p2_l = 1_141_440u64;
        let mut p2_d = vec![1u8; 36];
        let mut tr_l = 5_000_000u64;
        let mut tr_d = vec![];
        let mut tn_l = 10_000_000u64;
        let mut tn_d = vec![0u8; 64];

        let game_ai = AccountInfo::new(
            &game_backing.key,
            false,
            true,
            &mut game_backing.lamports,
            &mut game_backing.data[..],
            &game_backing.owner,
            false,
            0,
        );
        let p1_exec_ai = AccountInfo::new(
            &p1_key,
            false,
            false,
            &mut p1_l,
            &mut p1_d,
            &loader_owner,
            true,
            0,
        );
        let p2_exec_ai = AccountInfo::new(
            &p2_key,
            false,
            false,
            &mut p2_l,
            &mut p2_d,
            &loader_owner,
            true,
            0,
        );
        let tr_ai = AccountInfo::new(
            &treasury_key,
            false,
            true,
            &mut tr_l,
            &mut tr_d,
            &sys_owner,
            false,
            0,
        );
        let tn_ai = AccountInfo::new(
            &tournament_key,
            false,
            true,
            &mut tn_l,
            &mut tn_d,
            &prog_owner,
            false,
            0,
        );

        let outcome = FinalizeOutcome {
            p1_return: 100_000_000,
            p2_return: 0,
            tournament_gain: 0,
            treasury_share: 0,
            tournament_share: 0,
            p1_won: true,
            p2_won: false,
            tournament_finalized: false,
        };
        distribute_finalize_lamports(
            &game_ai,
            &p1_exec_ai,
            &p2_exec_ai,
            &tr_ai,
            &tn_ai,
            &outcome,
            ZERO_BYTE_RENT,
        )
        .unwrap();
        assert_eq!(game_ai.lamports(), 2_000_000);
        assert_eq!(p1_exec_ai.lamports(), 1_141_440);
        assert_eq!(p2_exec_ai.lamports(), 1_141_440);
        assert_eq!(tr_ai.lamports(), 105_000_000);

        // 2. Anti-grief: normal non-executable winner passed read-only (`is_writable = false`)
        //    MUST REVERT so a malicious caller cannot divert an honest winner's 2S to treasury.
        let mut g2_l = 102_000_000u64;
        let mut g2_d = vec![0u8; 64];
        let mut ro_p1_l = 2_000_000u64;
        let mut ro_p1_d = vec![];
        let g2_ai = AccountInfo::new(
            &game_key,
            false,
            true,
            &mut g2_l,
            &mut g2_d,
            &prog_owner,
            false,
            0,
        );
        let ro_p1_ai = AccountInfo::new(
            &p1_key,
            false,
            false,
            &mut ro_p1_l,
            &mut ro_p1_d,
            &sys_owner,
            false,
            0,
        );
        assert!(distribute_finalize_lamports(
            &g2_ai,
            &ro_p1_ai,
            &p2_exec_ai,
            &tr_ai,
            &tn_ai,
            &outcome,
            ZERO_BYTE_RENT,
        )
        .is_err());

        // 3. close_pda zeroes data, transfers all lamports, reassigns System, and resizes to 0.
        close_pda(&game_ai, &tr_ai).unwrap();
        assert_eq!(game_ai.lamports(), 0);
        assert_eq!(*game_ai.owner, sys_owner);
        assert!(game_ai.data_is_empty());
        assert_eq!(tr_ai.lamports(), 107_000_000);
    }

    #[test]
    fn f_p0_03_same_chain_settlement_contexts_accept_executable_readonly_players() {
        use crate::instructions::{
            ResolveTimeout, ResolveTimeoutBumps, RevealGuess, RevealGuessBumps, RevealGuessSession,
            RevealGuessSessionBumps,
        };
        use crate::state::{GlobalConfig, SessionAuthority};
        use anchor_lang::solana_program::bpf_loader_upgradeable;
        use std::collections::BTreeSet;

        let game_id = 7u64;
        let tournament_id = 3u64;
        let authority_key = Pubkey::new_unique();
        let treasury_key = Pubkey::new_unique();
        let p1_key = Pubkey::new_unique();
        let p2_key = Pubkey::new_unique();
        let session_signer_key = Pubkey::new_unique();
        let caller_key = Pubkey::new_unique();

        let (game_pda, game_bump) =
            Pubkey::find_program_address(&[b"game", game_id.to_le_bytes().as_ref()], &crate::ID);
        let (tournament_pda, tournament_bump) = Pubkey::find_program_address(
            &[b"tournament", tournament_id.to_le_bytes().as_ref()],
            &crate::ID,
        );
        let (p1_prof_pda, p1_prof_bump) = Pubkey::find_program_address(
            &[
                b"player",
                tournament_id.to_le_bytes().as_ref(),
                p1_key.as_ref(),
            ],
            &crate::ID,
        );
        let (p2_prof_pda, p2_prof_bump) = Pubkey::find_program_address(
            &[
                b"player",
                tournament_id.to_le_bytes().as_ref(),
                p2_key.as_ref(),
            ],
            &crate::ID,
        );
        let (global_pda, global_bump) =
            Pubkey::find_program_address(&[b"global_config"], &crate::ID);
        let (session_pda, session_bump) = Pubkey::find_program_address(
            &[
                b"game_session",
                p1_key.as_ref(),
                session_signer_key.as_ref(),
            ],
            &crate::ID,
        );

        let game = Game {
            game_id,
            tournament_id,
            player_one: p1_key,
            player_two: p2_key,
            state: GameState::Revealing,
            stake_lamports: 50_000_000,
            p1_commit: [1u8; 32],
            p2_commit: [2u8; 32],
            p1_guess: GUESS_UNREVEALED,
            p2_guess: GUESS_UNREVEALED,
            first_committer: 1,
            p1_commit_slot: 10,
            p2_commit_slot: 11,
            commit_timeout_slots: COMMIT_TIMEOUT_SLOTS,
            created_at: 1_000,
            resolved_at: 0,
            activated_at_slot: 9,
            matchup_commitment: [0u8; 32],
            matchup_type: MATCHUP_TYPE_UNSET,
            bump: game_bump,
        };
        let mut game_data = vec![0u8; Game::SPACE];
        game.try_serialize(&mut &mut game_data[..]).unwrap();

        let p1_prof = PlayerProfile {
            wallet: p1_key,
            tournament_id,
            wins: 0,
            total_games: 0,
            score: 0,
            claimed: false,
            bump: p1_prof_bump,
        };
        let mut p1_prof_data = vec![0u8; PlayerProfile::SPACE];
        p1_prof.try_serialize(&mut &mut p1_prof_data[..]).unwrap();

        let p2_prof = PlayerProfile {
            wallet: p2_key,
            tournament_id,
            wins: 0,
            total_games: 0,
            score: 0,
            claimed: false,
            bump: p2_prof_bump,
        };
        let mut p2_prof_data = vec![0u8; PlayerProfile::SPACE];
        p2_prof.try_serialize(&mut &mut p2_prof_data[..]).unwrap();

        let tournament = Tournament {
            tournament_id,
            authority: authority_key,
            start_time: 0,
            end_time: 10_000,
            prize_lamports: 0,
            game_count: 0,
            finalized: false,
            prize_snapshot: 0,
            merkle_root: [0u8; 32],
            bump: tournament_bump,
        };
        let mut tournament_data = vec![0u8; Tournament::SPACE];
        tournament
            .try_serialize(&mut &mut tournament_data[..])
            .unwrap();

        let global = GlobalConfig {
            authority: authority_key,
            matchmaker: authority_key,
            treasury: treasury_key,
            treasury_split_bps: 5_000,
            bump: global_bump,
            stake_lamports: 50_000_000,
        };
        let mut global_data = vec![0u8; GlobalConfig::SPACE];
        global.try_serialize(&mut &mut global_data[..]).unwrap();

        let session = SessionAuthority {
            player: p1_key,
            session_key: session_signer_key,
            expires_at: 999_999,
            bump: session_bump,
        };
        let mut session_data = vec![0u8; SessionAuthority::SPACE];
        session.try_serialize(&mut &mut session_data[..]).unwrap();

        let prog_owner = crate::ID;
        let sys_owner = anchor_lang::system_program::ID;
        let loader_owner = bpf_loader_upgradeable::ID;

        // 1. RevealGuess: p1 & p2 wallets executable + read-only
        {
            let mut g_l = 102_000_000u64;
            let mut g_d = game_data.clone();
            let mut pl_l = 1_000_000u64;
            let mut pl_d = vec![];
            let mut p1p_l = 2_000_000u64;
            let mut p1p_d = p1_prof_data.clone();
            let mut p2p_l = 2_000_000u64;
            let mut p2p_d = p2_prof_data.clone();
            let mut tn_l = 2_000_000u64;
            let mut tn_d = tournament_data.clone();
            let mut gl_l = 2_000_000u64;
            let mut gl_d = global_data.clone();
            let mut tr_l = 5_000_000u64;
            let mut tr_d = vec![];
            let mut p1w_l = 1_141_440u64;
            let mut p1w_d = vec![1u8; 36];
            let mut p2w_l = 1_141_440u64;
            let mut p2w_d = vec![1u8; 36];
            let infos = vec![
                AccountInfo::new(
                    &game_pda,
                    false,
                    true,
                    &mut g_l,
                    &mut g_d,
                    &prog_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &p1_key, true, false, &mut pl_l, &mut pl_d, &sys_owner, false, 0,
                ),
                AccountInfo::new(
                    &p1_prof_pda,
                    false,
                    true,
                    &mut p1p_l,
                    &mut p1p_d,
                    &prog_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &p2_prof_pda,
                    false,
                    true,
                    &mut p2p_l,
                    &mut p2p_d,
                    &prog_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &tournament_pda,
                    false,
                    true,
                    &mut tn_l,
                    &mut tn_d,
                    &prog_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &global_pda,
                    false,
                    false,
                    &mut gl_l,
                    &mut gl_d,
                    &prog_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &treasury_key,
                    false,
                    true,
                    &mut tr_l,
                    &mut tr_d,
                    &sys_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &p1_key,
                    false,
                    false,
                    &mut p1w_l,
                    &mut p1w_d,
                    &loader_owner,
                    true,
                    0,
                ),
                AccountInfo::new(
                    &p2_key,
                    false,
                    false,
                    &mut p2w_l,
                    &mut p2w_d,
                    &loader_owner,
                    true,
                    0,
                ),
            ];
            let mut slice: &[AccountInfo] = &infos;
            let mut bumps = RevealGuessBumps::default();
            let mut reallocs = BTreeSet::new();
            assert!(RevealGuess::try_accounts(
                &crate::ID,
                &mut slice,
                &[],
                &mut bumps,
                &mut reallocs
            )
            .is_ok());
        }

        // 2. RevealGuessSession: p1 & p2 wallets executable + read-only
        {
            let mut g_l = 102_000_000u64;
            let mut g_d = game_data.clone();
            let mut pl_l = 1_141_440u64;
            let mut pl_d = vec![1u8; 36];
            let mut sa_l = 2_000_000u64;
            let mut sa_d = session_data;
            let mut ss_l = 1_000_000u64;
            let mut ss_d = vec![];
            let mut p1p_l = 2_000_000u64;
            let mut p1p_d = p1_prof_data.clone();
            let mut p2p_l = 2_000_000u64;
            let mut p2p_d = p2_prof_data.clone();
            let mut tn_l = 2_000_000u64;
            let mut tn_d = tournament_data.clone();
            let mut gl_l = 2_000_000u64;
            let mut gl_d = global_data.clone();
            let mut tr_l = 5_000_000u64;
            let mut tr_d = vec![];
            let mut p1w_l = 1_141_440u64;
            let mut p1w_d = vec![1u8; 36];
            let mut p2w_l = 1_141_440u64;
            let mut p2w_d = vec![1u8; 36];
            let infos = vec![
                AccountInfo::new(
                    &game_pda,
                    false,
                    true,
                    &mut g_l,
                    &mut g_d,
                    &prog_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &p1_key,
                    false,
                    false,
                    &mut pl_l,
                    &mut pl_d,
                    &loader_owner,
                    true,
                    0,
                ),
                AccountInfo::new(
                    &session_pda,
                    false,
                    false,
                    &mut sa_l,
                    &mut sa_d,
                    &prog_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &session_signer_key,
                    true,
                    false,
                    &mut ss_l,
                    &mut ss_d,
                    &sys_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &p1_prof_pda,
                    false,
                    true,
                    &mut p1p_l,
                    &mut p1p_d,
                    &prog_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &p2_prof_pda,
                    false,
                    true,
                    &mut p2p_l,
                    &mut p2p_d,
                    &prog_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &tournament_pda,
                    false,
                    true,
                    &mut tn_l,
                    &mut tn_d,
                    &prog_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &global_pda,
                    false,
                    false,
                    &mut gl_l,
                    &mut gl_d,
                    &prog_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &treasury_key,
                    false,
                    true,
                    &mut tr_l,
                    &mut tr_d,
                    &sys_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &p1_key,
                    false,
                    false,
                    &mut p1w_l,
                    &mut p1w_d,
                    &loader_owner,
                    true,
                    0,
                ),
                AccountInfo::new(
                    &p2_key,
                    false,
                    false,
                    &mut p2w_l,
                    &mut p2w_d,
                    &loader_owner,
                    true,
                    0,
                ),
            ];
            let mut slice: &[AccountInfo] = &infos;
            let mut bumps = RevealGuessSessionBumps::default();
            let mut reallocs = BTreeSet::new();
            assert!(RevealGuessSession::try_accounts(
                &crate::ID,
                &mut slice,
                &[],
                &mut bumps,
                &mut reallocs
            )
            .is_ok());
        }

        // 3. ResolveTimeout: p1 & p2 wallets executable + read-only
        {
            let mut g_l = 102_000_000u64;
            let mut g_d = game_data;
            let mut p1p_l = 2_000_000u64;
            let mut p1p_d = p1_prof_data;
            let mut p2p_l = 2_000_000u64;
            let mut p2p_d = p2_prof_data;
            let mut tn_l = 2_000_000u64;
            let mut tn_d = tournament_data;
            let mut gl_l = 2_000_000u64;
            let mut gl_d = global_data;
            let mut tr_l = 5_000_000u64;
            let mut tr_d = vec![];
            let mut p1w_l = 1_141_440u64;
            let mut p1w_d = vec![1u8; 36];
            let mut p2w_l = 1_141_440u64;
            let mut p2w_d = vec![1u8; 36];
            let mut c_l = 1_000_000u64;
            let mut c_d = vec![];
            let infos = vec![
                AccountInfo::new(
                    &game_pda,
                    false,
                    true,
                    &mut g_l,
                    &mut g_d,
                    &prog_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &p1_prof_pda,
                    false,
                    true,
                    &mut p1p_l,
                    &mut p1p_d,
                    &prog_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &p2_prof_pda,
                    false,
                    true,
                    &mut p2p_l,
                    &mut p2p_d,
                    &prog_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &tournament_pda,
                    false,
                    true,
                    &mut tn_l,
                    &mut tn_d,
                    &prog_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &global_pda,
                    false,
                    false,
                    &mut gl_l,
                    &mut gl_d,
                    &prog_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &treasury_key,
                    false,
                    true,
                    &mut tr_l,
                    &mut tr_d,
                    &sys_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &p1_key,
                    false,
                    false,
                    &mut p1w_l,
                    &mut p1w_d,
                    &loader_owner,
                    true,
                    0,
                ),
                AccountInfo::new(
                    &p2_key,
                    false,
                    false,
                    &mut p2w_l,
                    &mut p2w_d,
                    &loader_owner,
                    true,
                    0,
                ),
                AccountInfo::new(
                    &caller_key,
                    true,
                    false,
                    &mut c_l,
                    &mut c_d,
                    &sys_owner,
                    false,
                    0,
                ),
            ];
            let mut slice: &[AccountInfo] = &infos;
            let mut bumps = ResolveTimeoutBumps::default();
            let mut reallocs = BTreeSet::new();
            assert!(ResolveTimeout::try_accounts(
                &crate::ID,
                &mut slice,
                &[],
                &mut bumps,
                &mut reallocs
            )
            .is_ok());
        }
    }
}
