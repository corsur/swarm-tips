//! Cross-chain match instructions — the Solana leg of Solana↔EVM matches.
//! The Solana program is ALWAYS leg A in the certificate (the EVM contract
//! is leg B). This module mirrors evm/src/CrossChainGame.sol, translated to
//! Anchor; the cryptographic core (cert digest + signer recovery) lives in
//! `crate::cert`, and the pure `no_std` state-machine transitions, bit-packed
//! flag helpers, claim/supersede/equivocation/late-mirror/refund logic, and
//! pool solvency accounting live in `xchain_core`.

use crate::cert::{
    recover_eth_address, require_signer, CertLegArg, CheckpointArg, MatchLiveCertArg,
    MatchLiveCertNoA, OutcomeCertArg,
};
use crate::errors::CoordinationError;
use crate::events::{
    XClaimOpened, XClaimSuperseded, XEquivocationProven, XLocalEquivocationProven, XMatchCreated,
    XMatchRefunded, XMatchSettled, XPoolDailyCapUpdated, XPoolDeposited, XPoolWithdrawn,
    XTrancheLocked,
};
use crate::instructions::utils::transfer_lamports;
use crate::state::{
    GlobalConfig, PlayerProfile, Tournament, XChainMatch, XChainStatus, XPayoutPool,
    XPoolDailyWindow,
};
use anchor_lang::prelude::*;

#[cfg(test)]
const XKIND_TIMEOUT_P1_WINS: u8 = 6;
#[cfg(test)]
const XKIND_TIMEOUT_P2_WINS: u8 = 7;
#[cfg(test)]
const XKIND_TIMEOUT_BOTH_FORFEIT: u8 = 8;

/// Maps pure `xchain_core::XChainCoreError` onto the exact live `CoordinationError`
/// variant (preserving 100% identical Anchor error codes).
fn map_xchain_core_err(err: xchain_core::XChainCoreError) -> Error {
    match err {
        xchain_core::XChainCoreError::InvalidStatus => error!(CoordinationError::XInvalidStatus),
        xchain_core::XChainCoreError::CertMismatch => error!(CoordinationError::XCertMismatch),
        xchain_core::XChainCoreError::StaleQuote => error!(CoordinationError::XStaleQuote),
        xchain_core::XChainCoreError::DeadlineNotReached => {
            error!(CoordinationError::XDeadlineNotReached)
        }
        xchain_core::XChainCoreError::DeadlinePassed => error!(CoordinationError::XDeadlinePassed),
        xchain_core::XChainCoreError::PoolInsufficient => {
            error!(CoordinationError::XPoolInsufficient)
        }
        xchain_core::XChainCoreError::TrancheTooLarge
        | xchain_core::XChainCoreError::DailyTrancheCapExceeded => {
            error!(CoordinationError::XTrancheTooLarge)
        }
        xchain_core::XChainCoreError::BadConfig => error!(CoordinationError::XBadConfig),
        xchain_core::XChainCoreError::BadOutcome => error!(CoordinationError::XBadOutcome),
        xchain_core::XChainCoreError::ArithmeticOverflow => {
            error!(CoordinationError::ArithmeticOverflow)
        }
        xchain_core::XChainCoreError::InsufficientLamports => {
            error!(CoordinationError::InsufficientLamports)
        }
        xchain_core::XChainCoreError::InvalidGameState => {
            error!(CoordinationError::InvalidGameState)
        }
    }
}

// ---------------------------------------------------------------------------
// Pool initialization + float management
// ---------------------------------------------------------------------------

pub fn initialize_xpool(
    ctx: Context<InitializeXPool>,
    operator: Pubkey,
    operator_signer: [u8; 20],
    max_tranche_lamports: u64,
    max_claim_window_secs: u32,
    skew_margin_secs: u32,
) -> Result<()> {
    require!(operator != Pubkey::default(), CoordinationError::XBadConfig);
    require!(operator_signer != [0u8; 20], CoordinationError::XBadConfig);
    let core_pool = xchain_core::plan_initialize_xpool(
        max_tranche_lamports,
        max_claim_window_secs,
        skew_margin_secs,
    )
    .map_err(map_xchain_core_err)?;
    let pool = &mut ctx.accounts.pool;
    pool.operator = operator;
    pool.operator_signer = operator_signer;
    pool.apply_core(core_pool);
    pool.bump = ctx.bumps.pool;
    require!(pool.locked_lamports == 0, CoordinationError::XBadConfig);
    Ok(())
}

pub fn xpool_deposit(ctx: Context<XPoolDeposit>, amount: u64) -> Result<()> {
    let next_pool = xchain_core::plan_pool_deposit(ctx.accounts.pool.to_core(), amount)
        .map_err(map_xchain_core_err)?;
    // Funder is a System-owned wallet: credit the pool PDA via a System CPI
    // (a program cannot debit an account it does not own).
    anchor_lang::system_program::transfer(
        CpiContext::new(
            ctx.accounts.system_program.to_account_info(),
            anchor_lang::system_program::Transfer {
                from: ctx.accounts.funder.to_account_info(),
                to: ctx.accounts.pool.to_account_info(),
            },
        ),
        amount,
    )?;
    ctx.accounts.pool.apply_core(next_pool);
    emit!(XPoolDeposited {
        funder: ctx.accounts.funder.key(),
        amount,
    });
    Ok(())
}

pub fn xpool_withdraw(ctx: Context<XPoolWithdraw>, amount: u64) -> Result<()> {
    let pool_ai = ctx.accounts.pool.to_account_info();
    let pool_rent_floor = Rent::get()?.minimum_balance(pool_ai.data_len());
    let next_pool = xchain_core::plan_pool_withdraw(
        ctx.accounts.pool.to_core(),
        amount,
        pool_ai.lamports(),
        pool_rent_floor,
    )
    .map_err(map_xchain_core_err)?;
    ctx.accounts.pool.apply_core(next_pool);
    transfer_lamports(&pool_ai, &ctx.accounts.operator.to_account_info(), amount)?;
    emit!(XPoolWithdrawn { amount });
    Ok(())
}

pub fn initialize_xpool_daily_window(
    ctx: Context<InitializeXPoolDailyWindow>,
    daily_tranche_cap: u64,
) -> Result<()> {
    require!(
        daily_tranche_cap >= ctx.accounts.pool.max_tranche_lamports,
        CoordinationError::XBadConfig
    );
    let now = Clock::get()?.unix_timestamp;
    let dw = &mut ctx.accounts.daily_window;
    dw.daily_tranche_cap = daily_tranche_cap;
    dw.window_start = now;
    dw.locked_in_window = 0;
    dw.bump = ctx.bumps.daily_window;
    emit!(XPoolDailyCapUpdated { daily_tranche_cap });
    Ok(())
}

pub fn set_xpool_daily_cap(ctx: Context<SetXPoolDailyCap>, daily_tranche_cap: u64) -> Result<()> {
    require!(
        daily_tranche_cap >= ctx.accounts.pool.max_tranche_lamports,
        CoordinationError::XBadConfig
    );
    ctx.accounts.daily_window.daily_tranche_cap = daily_tranche_cap;
    emit!(XPoolDailyCapUpdated { daily_tranche_cap });
    Ok(())
}

// ---------------------------------------------------------------------------
// Match lifecycle — funding and locking
// ---------------------------------------------------------------------------

/// Args for `create_xmatch`, bundled so the instruction stays within the
/// argument-count budget.
#[derive(AnchorSerialize, AnchorDeserialize, Clone)]
pub struct CreateXMatchArgs {
    pub tournament_id: u64,
    pub player_is_p1: bool,
    pub session_key: [u8; 20],
    pub counter_session_key: [u8; 20],
    pub stake_lamports: u64,
    pub fund_deadline: i64,
    pub match_deadline: i64,
}

pub fn create_xmatch(
    ctx: Context<CreateXMatch>,
    match_id: [u8; 32],
    args: CreateXMatchArgs,
) -> Result<()> {
    let now = Clock::get()?.unix_timestamp;
    require!(
        ctx.accounts.matchmaker.key() == ctx.accounts.global_config.matchmaker,
        CoordinationError::NotMatchmaker
    );
    require!(args.stake_lamports > 0, CoordinationError::XBadConfig);
    require!(
        args.session_key != [0u8; 20] && args.counter_session_key != [0u8; 20],
        CoordinationError::XBadConfig
    );
    // Distinct seats: equivocation + dual-signature model assume two parties.
    require!(
        args.session_key != args.counter_session_key,
        CoordinationError::XBadConfig
    );
    let core_match = xchain_core::plan_create_xmatch(
        args.player_is_p1,
        args.stake_lamports,
        args.fund_deadline,
        args.match_deadline,
        now,
    )
    .map_err(map_xchain_core_err)?;

    // Optional trailing `Tournament` PDA validation (HIGH-15): when provided
    // (non-program-ID), require program ownership, canonical PDA derivation,
    // valid `Tournament` discriminator/deserialization, and active window.
    if let Some(t_info) = ctx.remaining_accounts.first() {
        if t_info.key() != crate::ID {
            require!(t_info.owner == &crate::ID, CoordinationError::XBadConfig);
            let (expected_pda, _) = Pubkey::find_program_address(
                &[b"tournament", &args.tournament_id.to_le_bytes()],
                &crate::ID,
            );
            require_keys_eq!(t_info.key(), expected_pda, CoordinationError::XBadConfig);
            let tournament = Tournament::try_deserialize(&mut &t_info.try_borrow_data()?[..])
                .map_err(|_| error!(CoordinationError::XBadConfig))?;
            require!(
                tournament.tournament_id == args.tournament_id,
                CoordinationError::XBadConfig
            );
            require!(
                tournament.is_active(now),
                CoordinationError::OutsideTournamentWindow
            );
        }
    }

    let player_key = ctx.accounts.player.key();
    let m = &mut ctx.accounts.xmatch;
    m.match_id = match_id;
    m.tournament_id = args.tournament_id;
    m.player = player_key;
    m.session_key = args.session_key;
    m.counter_session_key = args.counter_session_key;
    m.apply_core(core_match);
    m.bump = ctx.bumps.xmatch;

    // Player is a System-owned wallet: credit the match PDA via a System CPI.
    anchor_lang::system_program::transfer(
        CpiContext::new(
            ctx.accounts.system_program.to_account_info(),
            anchor_lang::system_program::Transfer {
                from: ctx.accounts.player.to_account_info(),
                to: ctx.accounts.xmatch.to_account_info(),
            },
        ),
        args.stake_lamports,
    )?;
    require!(
        ctx.accounts.xmatch.status == XChainStatus::Funded,
        CoordinationError::XInvalidStatus
    );
    emit!(XMatchCreated {
        match_id,
        player: player_key,
        stake_lamports: args.stake_lamports,
    });
    Ok(())
}

/// Permissionless tranche lock. Authorization is the operator's match-live
/// signature over the cert (the same signature relayed at pairing — no new
/// operator action); the locked amount is `cert.leg_a.tranche`, so the operator
/// commits the exact tranche by signing. Anyone may submit + pay the fee; the
/// operator never pays to run the lock (gas is external by default). Mirrors the
/// EVM `lockTranche` and the permissionless settle/operator-sig model.
///
/// Unlike settle, the lock takes the FULL cert (not `MatchLiveCertNoA`): leg A's
/// tranche is not yet on-chain (`m.tranche_lamports` is 0 until THIS call sets
/// it), so it cannot be rebuilt — the caller supplies it and the operator sig
/// binds it.
pub fn lock_xtranche(
    ctx: Context<LockXTranche>,
    cert: MatchLiveCertArg,
    operator_sig: [u8; 65],
) -> Result<()> {
    let now = Clock::get()?.unix_timestamp;
    require!(
        xchain_core::can_lock_xtranche(ctx.accounts.xmatch.to_core()),
        CoordinationError::XInvalidStatus
    );
    let is_operator = ctx.accounts.cranker.key() == ctx.accounts.pool.operator;
    let tranche_lamports = verify_lock_authorization(
        &ctx.accounts.xmatch,
        &cert,
        &operator_sig,
        &ctx.accounts.pool,
        solana_chain_tag(),
        now,
        is_operator,
    )?;
    let plan = xchain_core::plan_lock_tranche(
        ctx.accounts.xmatch.to_core(),
        ctx.accounts.pool.to_core(),
        Some(ctx.accounts.daily_window.to_core()),
        tranche_lamports,
        cert.claim_window_secs,
        cert.quote_timestamp,
        cert.quote_max_age_secs,
        now,
        is_operator,
    )
    .map_err(map_xchain_core_err)?;
    let live_digest = cert.digest();

    ctx.accounts.pool.apply_core(plan.pool);
    if let Some(next_daily_window) = plan.daily_window {
        ctx.accounts.daily_window.apply_core(next_daily_window);
    }
    let m = &mut ctx.accounts.xmatch;
    m.apply_core(plan.xmatch);
    m.match_live_digest = live_digest;
    emit!(XTrancheLocked {
        match_id: m.match_id,
        tranche_lamports,
    });
    Ok(())
}

/// Bind the cert's leg A to the funded match and verify the operator's match-live
/// signature, returning the leg-A tranche to lock. Mirrors `verify_match_live`
/// EXCEPT: (1) it omits the `leg.tranche == m.tranche_lamports` check (THIS call
/// sets the tranche — the operator sig over the full cert is what fixes it);
/// (2) quote freshness is anchored at `now`, not `m.locked_at` (0 pre-lock);
/// (3) only the operator signature is checked — the lock precedes the players'
/// match-live session signatures.
#[allow(clippy::too_many_arguments)]
fn verify_lock_authorization(
    m: &XChainMatch,
    cert: &MatchLiveCertArg,
    operator_sig: &[u8; 65],
    pool: &XPayoutPool,
    chain_tag: [u8; 32],
    now: i64,
    is_operator: bool,
) -> Result<u64> {
    let leg = &cert.leg_a; // leg A is ALWAYS the Solana leg
    require!(
        cert.match_id == m.match_id
            && cert.tournament_id == m.tournament_id
            && cert.a_is_p1 <= 1
            && leg.chain_tag == chain_tag
            && leg.contract == crate::ID.to_bytes()
            && leg.player == m.player.to_bytes()
            && leg.session_key == m.session_key
            && cert.leg_b.session_key == m.counter_session_key
            && u64::try_from(leg.stake).unwrap_or(u64::MAX) == m.stake_lamports
            && cert.match_deadline == u64::try_from(m.match_deadline).unwrap_or(0)
            && (cert.a_is_p1 == 1) == m.is_p1(),
        CoordinationError::XCertMismatch
    );
    if is_operator {
        // W2-CRIT-1 split lock window: operator/watchtower gets an exclusive
        // mirror-lock grace window `(fund_deadline - 2*skew, fund_deadline]`,
        // bypassing `quote_valid_until` and the `2*skew` player buffer.
        require!(
            m.fund_deadline >= 0 && now <= m.fund_deadline && now < m.match_deadline,
            CoordinationError::XDeadlinePassed
        );
    } else {
        xchain_core::check_quote_freshness(cert.quote_timestamp, cert.quote_max_age_secs, now)
            .map_err(map_xchain_core_err)?;
        let quote_valid_until = u128::from(cert.quote_timestamp)
            .checked_add(u128::from(cert.quote_max_age_secs))
            .ok_or(CoordinationError::ArithmeticOverflow)?;
        let two_skew = 2i64
            .checked_mul(i64::from(pool.skew_margin_secs))
            .ok_or(CoordinationError::ArithmeticOverflow)?;
        let lock_skew_limit = now
            .checked_add(two_skew)
            .ok_or(CoordinationError::ArithmeticOverflow)?;
        require!(
            m.fund_deadline >= 0
                && now <= m.fund_deadline
                && lock_skew_limit <= m.fund_deadline
                && quote_valid_until <= u128::try_from(m.fund_deadline).unwrap_or(0)
                && now < m.match_deadline,
            CoordinationError::XDeadlinePassed
        );
    }

    require_signer(&cert.digest(), operator_sig, &pool.operator_signer)?;
    xchain_core::checked_tranche_u64(leg.tranche).map_err(map_xchain_core_err)
}

// ---------------------------------------------------------------------------
// Settlement — terminal certificates (instant path)
// ---------------------------------------------------------------------------

pub(crate) fn can_settle_xmatch_in_status(m: &XChainMatch) -> bool {
    xchain_core::can_settle_xmatch(m.to_core())
}

pub fn settle_xmatch(
    ctx: Context<SettleXMatch>,
    cert_no_a: MatchLiveCertNoA,
    outcome: OutcomeCertArg,
    live_sigs: [[u8; 65]; 3],
    oc_sigs: [[u8; 65]; 3],
) -> Result<()> {
    let now = Clock::get()?.unix_timestamp;
    // Checks (read-only). Matches EVM `CrossChainGame.settle` (CRIT-1):
    // - Must be `Locked` or `Claiming`.
    // - `counter_equivocated` never blocks a 3-of-3 co-signed OutcomeCert.
    // - Even when `local_equivocated`, a 3-of-3 `LoseAll` OutcomeCert is still
    //   accepted so the float pool is reimbursed 100% of stake.
    // - `WinAll` OutcomeCerts are gated to `now <= dispute_close_deadline(D, W)`.
    require!(
        matches!(
            ctx.accounts.xmatch.status,
            XChainStatus::Locked | XChainStatus::Claiming
        ),
        CoordinationError::XInvalidStatus
    );
    // Reject out-of-range kinds and invalid step counts at the boundary before
    // signature verification so signed and executed values always agree.
    let outcome_core =
        xchain_core::validate_terminal_outcome(outcome.outcome_kind, outcome.step_count)
            .map_err(map_xchain_core_err)?;
    let local_is_p1 = ctx.accounts.xmatch.is_p1();
    require!(
        can_settle_xmatch_in_status(&ctx.accounts.xmatch)
            || xchain_core::is_xleg_lose_all(outcome_core, local_is_p1),
        CoordinationError::XInvalidStatus
    );
    if xchain_core::is_xleg_win_all(outcome_core, local_is_p1) {
        let dispute_end = xchain_core::dispute_close_deadline(
            ctx.accounts.xmatch.match_deadline,
            ctx.accounts.xmatch.claim_window_secs,
        )
        .map_err(map_xchain_core_err)?;
        require!(now <= dispute_end, CoordinationError::XDeadlinePassed);
    }
    // Reconstruct leg A from authoritative on-chain state (saves 148 bytes
    // and removes the leg-A tamper surface entirely).
    let cert = cert_no_a.with_leg_a(rebuild_leg_a(&ctx.accounts.xmatch, solana_chain_tag()));
    let live_digest = verify_match_live(
        &ctx.accounts.xmatch,
        &cert,
        &live_sigs,
        &ctx.accounts.pool,
        solana_chain_tag(),
    )?;
    require!(
        live_digest == ctx.accounts.xmatch.match_live_digest
            && outcome.match_live_digest == live_digest
            && outcome.match_id == cert.match_id,
        CoordinationError::XCertMismatch
    );
    let oc_digest = outcome.digest();
    require_signer(&oc_digest, &oc_sigs[0], &cert.leg_a.session_key)?;
    require_signer(&oc_digest, &oc_sigs[1], &cert.leg_b.session_key)?;
    require_signer(&oc_digest, &oc_sigs[2], &ctx.accounts.pool.operator_signer)?;

    let rent = Rent::get()?;
    let pool_ai = ctx.accounts.pool.to_account_info();
    let xmatch_ai = ctx.accounts.xmatch.to_account_info();
    let plan = xchain_core::plan_settle_xmatch(
        ctx.accounts.xmatch.to_core(),
        ctx.accounts.pool.to_core(),
        outcome.outcome_kind,
        outcome.step_count,
        now,
        ctx.accounts.global_config.treasury_split_bps,
        ctx.accounts.tournament.finalized,
        pool_ai.lamports(),
        rent.minimum_balance(pool_ai.data_len()),
        xmatch_ai.lamports(),
        rent.minimum_balance(xmatch_ai.data_len()),
    )
    .map_err(map_xchain_core_err)?;

    // Effects.
    ctx.accounts.xmatch.apply_core(plan.xmatch);
    ctx.accounts.xmatch.match_live_digest = live_digest;
    ctx.accounts.pool.apply_core(plan.pool);
    ctx.accounts.player_profile.init_if_new(
        ctx.accounts.xmatch.player,
        ctx.accounts.xmatch.tournament_id,
        ctx.bumps.player_profile,
    );

    // Interactions.
    apply_settlement_transfers(
        plan,
        &ctx.accounts.xmatch,
        &pool_ai,
        &xmatch_ai,
        &mut ctx.accounts.tournament,
        &mut ctx.accounts.player_profile,
        &ctx.accounts.treasury,
        &ctx.accounts.player,
    )
}

// ---------------------------------------------------------------------------
// Settlement — contested / timeout claims (optimistic path)
// ---------------------------------------------------------------------------

/// Validates a checkpoint step count on `open_xclaim` (0..=TERMINAL_STEP_COUNT).
pub(crate) fn validate_open_claim_step(step_count: u8) -> Result<()> {
    xchain_core::validate_open_claim_step(step_count).map_err(map_xchain_core_err)
}

/// Validates a checkpoint step count on `supersede_xclaim`: equivocation
/// verdicts are final, and step count must strictly increase within
/// `0..=TERMINAL_STEP_COUNT` (so at most 4 supersedes can ever occur).
pub(crate) fn validate_supersede_step(m: &XChainMatch, step_count: u8) -> Result<()> {
    xchain_core::validate_supersede_step(m.to_core(), step_count).map_err(map_xchain_core_err)
}

/// Returns `true` iff `submit_equivocation_proof` may execute for `m`.
/// Rejecting repeated counter-equivocation proofs (`!m.counter_equivocated`)
/// ensures equivocation can extend the claim window at most once per match.
pub(crate) fn can_submit_counter_equivocation(m: &XChainMatch) -> bool {
    xchain_core::can_submit_counter_equivocation(m.to_core())
}

/// Caps a `WinAll` outcome to `HomogBothCorrect` (`KeepStake`) when a match
/// entered `Claiming` via the post-step-window cross-leg mirror window.
/// This guarantees a late-mirrored leg can never draw from operator float while
/// still letting an honest player recover 100% of their stake if challenged
/// with a stale losing checkpoint.
#[cfg(test)]
pub(crate) fn cap_late_mirror_outcome(
    is_late_mirror: bool,
    outcome_kind: u8,
    local_is_p1: bool,
) -> u8 {
    match xchain_core::outcome_from_u8(outcome_kind) {
        Some(outcome) => xchain_core::outcome_to_u8(xchain_core::cap_late_mirror_outcome(
            is_late_mirror,
            outcome,
            local_is_p1,
        )),
        None => outcome_kind,
    }
}

pub fn open_xclaim(
    ctx: Context<OpenXClaim>,
    cert: MatchLiveCertArg,
    cp: CheckpointArg,
    live_sigs: [[u8; 65]; 3],
    cp_sigs: [[u8; 65]; 2],
) -> Result<()> {
    let now = Clock::get()?.unix_timestamp;
    xchain_core::validate_open_xclaim_window(
        ctx.accounts.xmatch.to_core(),
        ctx.accounts.pool.to_core(),
        cp.step_count,
        now,
    )
    .map_err(map_xchain_core_err)?;

    let live_digest = verify_match_live(
        &ctx.accounts.xmatch,
        &cert,
        &live_sigs,
        &ctx.accounts.pool,
        solana_chain_tag(),
    )?;
    require!(
        live_digest == ctx.accounts.xmatch.match_live_digest && cp.match_live_digest == live_digest,
        CoordinationError::XCertMismatch
    );
    validate_open_claim_step(cp.step_count)?;
    verify_checkpoint(&cert, &cp, &cp_sigs)?;
    // Bind matchup_type to the cert's commitment so a colluding pair can't
    // settle a fabricated matchup on this operator-less path.
    cp.verify_matchup_binding(&cert.matchup_commitment)?;

    let next_match = xchain_core::plan_open_xclaim(
        ctx.accounts.xmatch.to_core(),
        ctx.accounts.pool.to_core(),
        cp.to_core(),
        now,
    )
    .map_err(map_xchain_core_err)?;
    let m = &mut ctx.accounts.xmatch;
    m.apply_core(next_match);
    m.match_live_digest = live_digest;
    emit!(XClaimOpened {
        match_id: m.match_id,
        claimed_outcome: m.best_outcome_kind,
        claim_window_end: m.claim_window_end,
    });
    Ok(())
}

pub fn supersede_xclaim(
    ctx: Context<SupersedeXClaim>,
    cert: MatchLiveCertArg,
    cp: CheckpointArg,
    cp_sigs: [[u8; 65]; 2],
) -> Result<()> {
    let now = Clock::get()?.unix_timestamp;
    let m = &ctx.accounts.xmatch;
    xchain_core::validate_supersede_window(m.to_core(), now).map_err(map_xchain_core_err)?;
    require!(
        cert.digest() == m.match_live_digest && cp.match_live_digest == m.match_live_digest,
        CoordinationError::XCertMismatch
    );
    // An equivocation verdict (best_step_count == MAX or local_equivocated) is final,
    // and step_count must strictly advance within 0..=TERMINAL_STEP_COUNT.
    validate_supersede_step(m, cp.step_count)?;
    verify_checkpoint(&cert, &cp, &cp_sigs)?;
    cp.verify_matchup_binding(&cert.matchup_commitment)?;

    let next_match =
        xchain_core::plan_supersede_xclaim(ctx.accounts.xmatch.to_core(), cp.to_core(), now)
            .map_err(map_xchain_core_err)?;
    let m = &mut ctx.accounts.xmatch;
    m.apply_core(next_match);
    emit!(XClaimSuperseded {
        match_id: m.match_id,
        step_count: m.best_step_count,
        claimed_outcome: m.best_outcome_kind,
    });
    Ok(())
}

/// Two distinct checkpoints at the same step signed by the counterparty session
/// key = counterparty equivocation. Executable at most once per match
/// (`!m.counter_equivocated`) up to the fixed global dispute-close deadline
/// (`match_deadline + 6 * claim_window_secs`).
pub fn submit_equivocation_proof(
    ctx: Context<SubmitEquivocation>,
    cert: MatchLiveCertArg,
    cp_a: CheckpointArg,
    cp_b: CheckpointArg,
    sig_a: [u8; 65],
    sig_b: [u8; 65],
) -> Result<()> {
    let now = Clock::get()?.unix_timestamp;
    let m = &ctx.accounts.xmatch;
    require!(
        can_submit_counter_equivocation(m),
        CoordinationError::XInvalidStatus
    );
    let live_digest = cert.digest();
    require!(
        cert.match_deadline == u64::try_from(m.match_deadline).unwrap_or(0),
        CoordinationError::XCertMismatch
    );
    // Unconditionally bind `cert` to the operator-signed digest snapshotted at
    // `lock_xtranche` and enforce the fixed global dispute-close deadline
    // (`match_deadline + 6 * claim_window_secs`, NEW-CRIT-01).
    require!(
        m.match_live_digest == live_digest,
        CoordinationError::XCertMismatch
    );
    let dispute_end = xchain_core::dispute_close_deadline(m.match_deadline, m.claim_window_secs)
        .map_err(map_xchain_core_err)?;
    require!(now <= dispute_end, CoordinationError::XDeadlinePassed);
    require!(
        cp_a.match_live_digest == live_digest && cp_b.match_live_digest == live_digest,
        CoordinationError::XCertMismatch
    );
    require!(
        cp_a.step_count <= xchain_core::TERMINAL_STEP_COUNT && cp_a.step_count == cp_b.step_count,
        CoordinationError::XBadOutcome
    );
    let digest_a = cp_a.digest();
    let digest_b = cp_b.digest();
    let digests_distinct = digest_a != digest_b;
    require!(digests_distinct, CoordinationError::XBadOutcome);

    let signer_a = recover_eth_address(&digest_a, &sig_a)?;
    let signer_b = recover_eth_address(&digest_b, &sig_b)?;
    require!(
        signer_a == signer_b && signer_a == m.counter_session_key,
        CoordinationError::XBadSignature
    );

    let next_match = xchain_core::plan_counter_equivocation(
        ctx.accounts.xmatch.to_core(),
        cp_a.step_count,
        cp_b.step_count,
        digests_distinct,
        now,
    )
    .map_err(map_xchain_core_err)?;
    let m = &mut ctx.accounts.xmatch;
    m.apply_core(next_match);
    emit!(XEquivocationProven {
        match_id: m.match_id,
        new_best_outcome: m.best_outcome_kind,
    });
    Ok(())
}

/// Prove that the LOCAL player's session key (`m.session_key`) signed two
/// distinct checkpoints at the same `(match_live_digest, step_count)` (CRIT-10).
/// Mirrors EVM `CrossChainGame.proveLocalEquivocation`: records
/// `m.local_equivocated = true`, sets an un-supersedable forfeiture verdict,
/// blocks the equivocating local player from `open_xclaim`, `supersede_xclaim`,
/// non-`LoseAll` `settle_xmatch`, and `refund_xmatch_timeout`, and allows immediate
/// settlement via `settle_xclaim` when `!counter_equivocated`.
pub fn prove_local_equivocation(
    ctx: Context<ProveLocalEquivocation>,
    _match_id: [u8; 32],
    cp_a: CheckpointArg,
    cp_b: CheckpointArg,
    sig_a: [u8; 65],
    sig_b: [u8; 65],
) -> Result<()> {
    let m = &ctx.accounts.xmatch;
    require!(
        xchain_core::can_prove_local_equivocation(m.to_core()),
        CoordinationError::XInvalidStatus
    );
    let live_digest = m.match_live_digest;
    require!(live_digest != [0u8; 32], CoordinationError::XCertMismatch);
    require!(
        cp_a.match_live_digest == live_digest && cp_b.match_live_digest == live_digest,
        CoordinationError::XCertMismatch
    );
    require!(
        cp_a.step_count <= xchain_core::TERMINAL_STEP_COUNT && cp_a.step_count == cp_b.step_count,
        CoordinationError::XBadOutcome
    );
    let digest_a = cp_a.digest();
    let digest_b = cp_b.digest();
    let digests_distinct = digest_a != digest_b;
    require!(digests_distinct, CoordinationError::XBadOutcome);

    let signer_a = recover_eth_address(&digest_a, &sig_a)?;
    let signer_b = recover_eth_address(&digest_b, &sig_b)?;
    require!(
        signer_a == signer_b && signer_a == m.session_key,
        CoordinationError::XBadSignature
    );

    let next_match = xchain_core::plan_local_equivocation(
        ctx.accounts.xmatch.to_core(),
        cp_a.step_count,
        cp_b.step_count,
        digests_distinct,
    )
    .map_err(map_xchain_core_err)?;
    let m = &mut ctx.accounts.xmatch;
    m.apply_core(next_match);
    emit!(XLocalEquivocationProven {
        match_id: m.match_id,
        session_key: signer_a,
        new_best_outcome: m.best_outcome_kind,
    });
    emit!(XEquivocationProven {
        match_id: m.match_id,
        new_best_outcome: m.best_outcome_kind,
    });
    Ok(())
}

pub fn settle_xclaim(ctx: Context<SettleXClaim>) -> Result<()> {
    let now = Clock::get()?.unix_timestamp;
    let rent = Rent::get()?;
    let pool_ai = ctx.accounts.pool.to_account_info();
    let xmatch_ai = ctx.accounts.xmatch.to_account_info();
    let plan = xchain_core::plan_settle_xclaim(
        ctx.accounts.xmatch.to_core(),
        ctx.accounts.pool.to_core(),
        now,
        ctx.accounts.global_config.treasury_split_bps,
        ctx.accounts.tournament.finalized,
        pool_ai.lamports(),
        rent.minimum_balance(pool_ai.data_len()),
        xmatch_ai.lamports(),
        rent.minimum_balance(xmatch_ai.data_len()),
    )
    .map_err(map_xchain_core_err)?;

    // Effects.
    ctx.accounts.xmatch.apply_core(plan.xmatch);
    ctx.accounts.pool.apply_core(plan.pool);
    ctx.accounts.player_profile.init_if_new(
        ctx.accounts.xmatch.player,
        ctx.accounts.xmatch.tournament_id,
        ctx.bumps.player_profile,
    );

    // Interactions.
    apply_settlement_transfers(
        plan,
        &ctx.accounts.xmatch,
        &pool_ai,
        &xmatch_ai,
        &mut ctx.accounts.tournament,
        &mut ctx.accounts.player_profile,
        &ctx.accounts.treasury,
        &ctx.accounts.player,
    )
}

/// local-only → local forfeits (counterparty wins this leg); counter-only →
/// local wins; both → both forfeit.
#[cfg(test)]
fn equivocation_outcome(local_is_p1: bool, local_eq: bool, counter_eq: bool) -> u8 {
    xchain_core::outcome_to_u8(xchain_core::equivocation_outcome(
        local_is_p1,
        local_eq,
        counter_eq,
    ))
}

// ---------------------------------------------------------------------------
// Refund paths — every non-happy path conserves value
// ---------------------------------------------------------------------------

pub fn refund_xmatch_nocert(ctx: Context<RefundXMatch>) -> Result<()> {
    let now = Clock::get()?.unix_timestamp;
    let xmatch_ai = ctx.accounts.xmatch.to_account_info();
    let xmatch_rent_floor = Rent::get()?.minimum_balance(xmatch_ai.data_len());
    let plan = xchain_core::plan_refund_xmatch(
        ctx.accounts.xmatch.to_core(),
        ctx.accounts.pool.to_core(),
        xchain_core::RefundKindCore::NoCert,
        now,
        0,
        0,
        xmatch_ai.lamports(),
        xmatch_rent_floor,
    )
    .map_err(map_xchain_core_err)?;
    ctx.accounts.xmatch.apply_core(plan.xmatch);
    transfer_lamports(&xmatch_ai, &ctx.accounts.player, plan.to_player)?;
    emit!(XMatchRefunded {
        match_id: ctx.accounts.xmatch.match_id,
        to_player: plan.to_player,
    });
    Ok(())
}

/// Worst-case number of `claim_window_secs` intervals a contested leg can span:
/// 1 initial window (`match_deadline + W`) + 1 `open_xclaim` (step 0)
/// + 4 `supersede_xclaim` steps (`1..=TERMINAL_STEP_COUNT`)
/// + 1 `submit_equivocation_proof` = 7.
#[cfg(test)]
pub(crate) const MAX_CLAIM_WINDOW_MULTIPLIER: u32 = xchain_core::MAX_CLAIM_WINDOW_MULTIPLIER;

/// Computes the earliest unix timestamp (exclusive) when `refund_xmatch_timeout`
/// may execute on a `Locked` match. Anchoring the pool backstop to
/// `match_deadline + MAX_CLAIM_WINDOW_MULTIPLIER * max_claim_window_secs + 2 * skew`
/// guarantees that an untouched `Locked` leg can NEVER flat-refund while the
/// opposite leg is still within a valid extended claim chain (SF1).
#[cfg(test)]
pub(crate) fn compute_refund_timeout_opens_at(
    match_deadline: i64,
    max_claim_window_secs: u32,
    skew_margin_secs: u32,
    claim_window_end: i64,
) -> Result<i128> {
    xchain_core::compute_refund_timeout_opens_at(
        match_deadline,
        max_claim_window_secs,
        skew_margin_secs,
        claim_window_end,
    )
    .map_err(map_xchain_core_err)
}

pub fn refund_xmatch_timeout(ctx: Context<RefundXMatchTimeout>) -> Result<()> {
    let now = Clock::get()?.unix_timestamp;
    let rent = Rent::get()?;
    let pool_ai = ctx.accounts.pool.to_account_info();
    let xmatch_ai = ctx.accounts.xmatch.to_account_info();
    let plan = xchain_core::plan_refund_xmatch(
        ctx.accounts.xmatch.to_core(),
        ctx.accounts.pool.to_core(),
        xchain_core::RefundKindCore::Timeout,
        now,
        pool_ai.lamports(),
        rent.minimum_balance(pool_ai.data_len()),
        xmatch_ai.lamports(),
        rent.minimum_balance(xmatch_ai.data_len()),
    )
    .map_err(map_xchain_core_err)?;
    ctx.accounts.xmatch.apply_core(plan.xmatch);
    ctx.accounts.pool.apply_core(plan.pool);
    transfer_lamports(&xmatch_ai, &ctx.accounts.player, plan.to_player)?;
    emit!(XMatchRefunded {
        match_id: ctx.accounts.xmatch.match_id,
        to_player: plan.to_player,
    });
    Ok(())
}

// ---------------------------------------------------------------------------
// Shared verification + execution
// ---------------------------------------------------------------------------

fn verify_checkpoint(
    cert: &MatchLiveCertArg,
    cp: &CheckpointArg,
    sigs: &[[u8; 65]; 2],
) -> Result<()> {
    let digest = cp.digest();
    require_signer(&digest, &sigs[0], &cert.leg_a.session_key)?;
    require_signer(&digest, &sigs[1], &cert.leg_b.session_key)?;
    Ok(())
}

/// keccak256 of this Solana cluster's CAIP-2 chain string — the chain tag a
/// cert's leg A must carry. Mirrors crates/chain-registry (the matching Solana
/// row); a cert for any other chain fails the leg-A check. The program ID is
/// the contract binding.
///
/// A program binary can't observe its own cluster's genesis at runtime, so the
/// cluster is selected at BUILD time: the CI mainnet deploy builds with
/// `--features mainnet`, devnet builds without it. Without this, a mainnet
/// cross-chain match's cert (mainnet tag) never matched the constant and every
/// `lock_xtranche`/`settle_xmatch` failed with `XCertMismatch`.
fn solana_chain_tag() -> [u8; 32] {
    #[cfg(feature = "mainnet")]
    let genesis: &[u8] = b"solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp";
    #[cfg(not(feature = "mainnet"))]
    let genesis: &[u8] = b"solana:EtWTRABZaYq6iMfeYKouRu166VU2xqa1";
    crate::cert::keccak256(genesis)
}

/// Reconstruct leg A (the Solana leg) from authoritative on-chain match
/// state. Every field is determined by the program ID + recorded match, so
/// the caller never supplies it — `settle_xmatch` rebuilds it here.
fn rebuild_leg_a(m: &XChainMatch, chain_tag: [u8; 32]) -> CertLegArg {
    CertLegArg {
        chain_tag,
        contract: crate::ID.to_bytes(),
        player: m.player.to_bytes(),
        session_key: m.session_key,
        stake: u128::from(m.stake_lamports),
        tranche: u128::from(m.tranche_lamports),
    }
}

/// Verify the match-live cert's leg A against locally recorded escrow state
/// (existence != agreement), domain binding, quote freshness, and the three
/// signatures (both session keys + operator). Returns the cert digest.
fn verify_match_live(
    m: &XChainMatch,
    cert: &MatchLiveCertArg,
    sigs: &[[u8; 65]; 3],
    pool: &XPayoutPool,
    chain_tag: [u8; 32],
) -> Result<[u8; 32]> {
    let leg = &cert.leg_a; // leg A is ALWAYS the Solana leg
    let program_id = crate::ID.to_bytes();
    require!(
        cert.match_id == m.match_id
            && cert.tournament_id == m.tournament_id
            && cert.a_is_p1 <= 1
            && leg.chain_tag == chain_tag
            && leg.contract == program_id
            && leg.player == m.player.to_bytes()
            && leg.session_key == m.session_key
            && cert.leg_b.session_key == m.counter_session_key
            && u64::try_from(leg.stake).unwrap_or(u64::MAX) == m.stake_lamports
            && u64::try_from(leg.tranche).unwrap_or(u64::MAX) == m.tranche_lamports
            && cert.match_deadline == u64::try_from(m.match_deadline).unwrap_or(0)
            && (cert.a_is_p1 == 1) == m.is_p1(),
        CoordinationError::XCertMismatch
    );
    let digest = cert.digest();
    // Quote freshness: quoted no earlier than max_age before the lock, except
    // for the exact digest-pinned cert already accepted by an operator mirror-lock
    // during the exclusive grace window (W2-CRIT-1).
    if digest != m.match_live_digest {
        xchain_core::check_quote_freshness(
            cert.quote_timestamp,
            cert.quote_max_age_secs,
            m.locked_at,
        )
        .map_err(map_xchain_core_err)?;
    }

    require_signer(&digest, &sigs[0], &cert.leg_a.session_key)?;
    require_signer(&digest, &sigs[1], &cert.leg_b.session_key)?;
    require_signer(&digest, &sigs[2], &pool.operator_signer)?;
    Ok(digest)
}

/// Execute the lamport transfers, tournament prize update, player profile update,
/// and settlement event planned by `xchain_core::plan_settle_xmatch` /
/// `plan_settle_xclaim` (CEI: state already updated by caller).
#[allow(clippy::too_many_arguments)]
fn apply_settlement_transfers<'info>(
    plan: xchain_core::SettleXMatchPlan,
    xmatch: &Account<'info, XChainMatch>,
    pool_ai: &AccountInfo<'info>,
    xmatch_ai: &AccountInfo<'info>,
    tournament: &mut Account<'info, Tournament>,
    player_profile: &mut Account<'info, PlayerProfile>,
    treasury: &AccountInfo<'info>,
    player: &AccountInfo<'info>,
) -> Result<()> {
    if plan.tranche_consumed > 0 {
        transfer_lamports(pool_ai, player, plan.tranche_consumed)?;
    }
    if plan.from_match_to_player > 0 {
        transfer_lamports(xmatch_ai, player, plan.from_match_to_player)?;
    }
    if plan.effective_to_treasury > 0 {
        transfer_lamports(xmatch_ai, treasury, plan.effective_to_treasury)?;
    }
    if plan.split.to_pool_reimburse > 0 {
        transfer_lamports(xmatch_ai, pool_ai, plan.split.to_pool_reimburse)?;
    }
    if plan.effective_to_prize > 0 {
        transfer_lamports(
            xmatch_ai,
            &tournament.to_account_info(),
            plan.effective_to_prize,
        )?;
        tournament.prize_lamports = tournament
            .prize_lamports
            .checked_add(plan.effective_to_prize)
            .ok_or(CoordinationError::ArithmeticOverflow)?;
    }

    // Update the local player's profile only if the tournament has not already
    // finalized (P2-03, matching same-chain utils.rs & resolve_timeout.rs so
    // post-finalization settles cannot inflate eligibility or strand lamports).
    if !tournament.finalized {
        tournament.game_count = tournament
            .game_count
            .checked_add(1)
            .ok_or(CoordinationError::ArithmeticOverflow)?;
        player_profile.update_after_game(plan.local_player_won, xmatch.tournament_id)?;
    }

    emit!(XMatchSettled {
        match_id: xmatch.match_id,
        outcome_kind: xchain_core::outcome_to_u8(plan.outcome),
        to_player: plan.split.to_player,
        to_treasury: plan.effective_to_treasury,
    });
    Ok(())
}

/// If the match's tournament was already finalized before cross-chain settlement,
/// redirect `to_prize` into `treasury` so no lamports are stranded above the
/// finalized `prize_snapshot` (P2-03).
#[cfg(test)]
pub(crate) fn route_xleg_prize_for_tournament(
    to_treasury: u64,
    to_prize: u64,
    tournament_finalized: bool,
) -> Result<(u64, u64)> {
    xchain_core::route_xleg_prize_for_tournament(to_treasury, to_prize, tournament_finalized)
        .map_err(map_xchain_core_err)
}

// ---------------------------------------------------------------------------
// Account contexts
// ---------------------------------------------------------------------------

#[derive(Accounts)]
pub struct InitializeXPool<'info> {
    #[account(
        init,
        payer = authority,
        space = XPayoutPool::SPACE,
        seeds = [b"xpool"],
        bump,
    )]
    pub pool: Account<'info, XPayoutPool>,
    #[account(
        seeds = [b"global_config"],
        bump = global_config.bump,
        constraint = global_config.authority == authority.key() @ CoordinationError::XBadConfig,
    )]
    pub global_config: Account<'info, GlobalConfig>,
    #[account(mut)]
    pub authority: Signer<'info>,
    pub system_program: Program<'info, System>,
}

#[derive(Accounts)]
pub struct XPoolDeposit<'info> {
    #[account(mut, seeds = [b"xpool"], bump = pool.bump)]
    pub pool: Account<'info, XPayoutPool>,
    #[account(mut)]
    pub funder: Signer<'info>,
    pub system_program: Program<'info, System>,
}

#[derive(Accounts)]
pub struct XPoolWithdraw<'info> {
    #[account(
        mut,
        seeds = [b"xpool"],
        bump = pool.bump,
        constraint = pool.operator == operator.key() @ CoordinationError::XBadConfig,
    )]
    pub pool: Account<'info, XPayoutPool>,
    #[account(mut)]
    pub operator: Signer<'info>,
}

#[derive(Accounts)]
pub struct InitializeXPoolDailyWindow<'info> {
    #[account(seeds = [b"xpool"], bump = pool.bump)]
    pub pool: Account<'info, XPayoutPool>,
    #[account(
        init,
        payer = authority,
        space = XPoolDailyWindow::SPACE,
        seeds = [b"xpool_daily"],
        bump,
    )]
    pub daily_window: Account<'info, XPoolDailyWindow>,
    #[account(
        seeds = [b"global_config"],
        bump = global_config.bump,
        constraint = global_config.authority == authority.key() @ CoordinationError::XBadConfig,
    )]
    pub global_config: Account<'info, GlobalConfig>,
    #[account(mut)]
    pub authority: Signer<'info>,
    pub system_program: Program<'info, System>,
}

#[derive(Accounts)]
pub struct SetXPoolDailyCap<'info> {
    #[account(
        seeds = [b"xpool"],
        bump = pool.bump,
        constraint = pool.operator == operator.key() @ CoordinationError::XBadConfig,
    )]
    pub pool: Account<'info, XPayoutPool>,
    #[account(mut, seeds = [b"xpool_daily"], bump = daily_window.bump)]
    pub daily_window: Account<'info, XPoolDailyWindow>,
    pub operator: Signer<'info>,
}

#[derive(Accounts)]
#[instruction(match_id: [u8; 32])]
pub struct CreateXMatch<'info> {
    #[account(
        init,
        payer = player,
        space = XChainMatch::SPACE,
        seeds = [b"xmatch", match_id.as_ref()],
        bump,
    )]
    pub xmatch: Account<'info, XChainMatch>,
    #[account(seeds = [b"global_config"], bump = global_config.bump)]
    pub global_config: Account<'info, GlobalConfig>,
    /// Matchmaker co-signs; does not pay gas.
    pub matchmaker: Signer<'info>,
    #[account(mut)]
    pub player: Signer<'info>,
    pub system_program: Program<'info, System>,
}

#[derive(Accounts)]
#[instruction(cert: MatchLiveCertArg)]
pub struct LockXTranche<'info> {
    #[account(
        mut,
        seeds = [b"xmatch", cert.match_id.as_ref()],
        bump = xmatch.bump,
    )]
    pub xmatch: Account<'info, XChainMatch>,
    #[account(
        mut,
        seeds = [b"xpool"],
        bump = pool.bump,
    )]
    pub pool: Account<'info, XPayoutPool>,
    #[account(
        mut,
        seeds = [b"xpool_daily"],
        bump = daily_window.bump,
    )]
    pub daily_window: Account<'info, XPoolDailyWindow>,
    /// Permissionless fee payer — authorization is the operator signature on the
    /// cert, not this account. The caller pays the tx fee (gas external).
    pub cranker: Signer<'info>,
}

#[derive(Accounts)]
#[instruction(cert_no_a: MatchLiveCertNoA)]
pub struct SettleXMatch<'info> {
    #[account(
        mut,
        seeds = [b"xmatch", cert_no_a.match_id.as_ref()],
        bump = xmatch.bump,
    )]
    pub xmatch: Account<'info, XChainMatch>,
    #[account(mut, seeds = [b"xpool"], bump = pool.bump)]
    pub pool: Account<'info, XPayoutPool>,
    #[account(
        mut,
        seeds = [b"tournament", xmatch.tournament_id.to_le_bytes().as_ref()],
        bump = tournament.bump,
    )]
    pub tournament: Account<'info, Tournament>,
    #[account(
        init_if_needed,
        payer = cranker,
        space = PlayerProfile::SPACE,
        seeds = [
            b"player",
            xmatch.tournament_id.to_le_bytes().as_ref(),
            xmatch.player.as_ref(),
        ],
        bump,
    )]
    pub player_profile: Account<'info, PlayerProfile>,
    #[account(
        seeds = [b"global_config"],
        bump = global_config.bump,
        constraint = global_config.treasury == treasury.key() @ CoordinationError::XCertMismatch,
    )]
    pub global_config: Account<'info, GlobalConfig>,
    /// CHECK: validated to equal global_config.treasury above.
    #[account(mut)]
    pub treasury: AccountInfo<'info>,
    /// CHECK: validated to equal the recorded match player below.
    #[account(mut, constraint = player.key() == xmatch.player @ CoordinationError::XCertMismatch)]
    pub player: AccountInfo<'info>,
    /// Pays profile rent if the cross-chain player has none yet for this
    /// tournament. Settle stays permissionless — anyone can crank.
    #[account(mut)]
    pub cranker: Signer<'info>,
    pub system_program: Program<'info, System>,
}

/// Terminal match whose stake/tranche have been distributed: reclaim rent.
/// Permissionless; rent returns to the recorded player.
///
/// `P1-06` (`SOL-01`): Gated on `now >= match_deadline` so a settled/refunded
/// `match_id` PDA cannot be closed and re-created before its signed quote/cert
/// deadline expires.
pub fn close_xmatch(ctx: Context<CloseXMatch>) -> Result<()> {
    require!(
        xchain_core::can_close_xmatch(ctx.accounts.xmatch.status.to_core()),
        CoordinationError::XInvalidStatus
    );
    let now = Clock::get()?.unix_timestamp;
    require!(
        now >= ctx.accounts.xmatch.match_deadline,
        CoordinationError::XDeadlineNotReached
    );
    Ok(())
}

#[derive(Accounts)]
#[instruction(cert: MatchLiveCertArg)]
pub struct OpenXClaim<'info> {
    #[account(mut, seeds = [b"xmatch", cert.match_id.as_ref()], bump = xmatch.bump)]
    pub xmatch: Account<'info, XChainMatch>,
    #[account(seeds = [b"xpool"], bump = pool.bump)]
    pub pool: Account<'info, XPayoutPool>,
}

#[derive(Accounts)]
#[instruction(cert: MatchLiveCertArg)]
pub struct SupersedeXClaim<'info> {
    #[account(mut, seeds = [b"xmatch", cert.match_id.as_ref()], bump = xmatch.bump)]
    pub xmatch: Account<'info, XChainMatch>,
}

#[derive(Accounts)]
#[instruction(cert: MatchLiveCertArg)]
pub struct SubmitEquivocation<'info> {
    #[account(mut, seeds = [b"xmatch", cert.match_id.as_ref()], bump = xmatch.bump)]
    pub xmatch: Account<'info, XChainMatch>,
    #[account(seeds = [b"xpool"], bump = pool.bump)]
    pub pool: Account<'info, XPayoutPool>,
}

#[derive(Accounts)]
#[instruction(match_id: [u8; 32])]
pub struct ProveLocalEquivocation<'info> {
    #[account(mut, seeds = [b"xmatch", match_id.as_ref()], bump = xmatch.bump)]
    pub xmatch: Account<'info, XChainMatch>,
}

#[derive(Accounts)]
pub struct SettleXClaim<'info> {
    #[account(
        mut,
        seeds = [b"xmatch", xmatch.match_id.as_ref()],
        bump = xmatch.bump,
    )]
    pub xmatch: Account<'info, XChainMatch>,
    #[account(mut, seeds = [b"xpool"], bump = pool.bump)]
    pub pool: Account<'info, XPayoutPool>,
    #[account(
        mut,
        seeds = [b"tournament", xmatch.tournament_id.to_le_bytes().as_ref()],
        bump = tournament.bump,
    )]
    pub tournament: Account<'info, Tournament>,
    #[account(
        init_if_needed,
        payer = cranker,
        space = PlayerProfile::SPACE,
        seeds = [
            b"player",
            xmatch.tournament_id.to_le_bytes().as_ref(),
            xmatch.player.as_ref(),
        ],
        bump,
    )]
    pub player_profile: Account<'info, PlayerProfile>,
    #[account(
        seeds = [b"global_config"],
        bump = global_config.bump,
        constraint = global_config.treasury == treasury.key() @ CoordinationError::XCertMismatch,
    )]
    pub global_config: Account<'info, GlobalConfig>,
    /// CHECK: validated to equal global_config.treasury above.
    #[account(mut)]
    pub treasury: AccountInfo<'info>,
    /// CHECK: validated to equal the recorded match player below.
    #[account(mut, constraint = player.key() == xmatch.player @ CoordinationError::XCertMismatch)]
    pub player: AccountInfo<'info>,
    /// Pays profile rent if the cross-chain player has none yet for this
    /// tournament. Settle stays permissionless — anyone can crank.
    #[account(mut)]
    pub cranker: Signer<'info>,
    pub system_program: Program<'info, System>,
}

#[derive(Accounts)]
pub struct RefundXMatch<'info> {
    #[account(
        mut,
        seeds = [b"xmatch", xmatch.match_id.as_ref()],
        bump = xmatch.bump,
    )]
    pub xmatch: Account<'info, XChainMatch>,
    /// CHECK: validated to equal the recorded match player.
    #[account(mut, constraint = player.key() == xmatch.player @ CoordinationError::XCertMismatch)]
    pub player: AccountInfo<'info>,
    /// Read-only pool PDA supplying `skew_margin_secs` so `refund_xmatch_nocert`
    /// enforces `now > fund_deadline + 2 * skew_margin_secs` (W2-CRIT-1 EVM parity).
    #[account(seeds = [b"xpool"], bump = pool.bump)]
    pub pool: Account<'info, XPayoutPool>,
}

#[derive(Accounts)]
pub struct RefundXMatchTimeout<'info> {
    #[account(
        mut,
        seeds = [b"xmatch", xmatch.match_id.as_ref()],
        bump = xmatch.bump,
    )]
    pub xmatch: Account<'info, XChainMatch>,
    #[account(mut, seeds = [b"xpool"], bump = pool.bump)]
    pub pool: Account<'info, XPayoutPool>,
    /// CHECK: validated to equal the recorded match player.
    #[account(mut, constraint = player.key() == xmatch.player @ CoordinationError::XCertMismatch)]
    pub player: AccountInfo<'info>,
}

#[derive(Accounts)]
pub struct CloseXMatch<'info> {
    #[account(
        mut,
        seeds = [b"xmatch", xmatch.match_id.as_ref()],
        bump = xmatch.bump,
        close = player,
    )]
    pub xmatch: Account<'info, XChainMatch>,
    /// CHECK: rent recipient, validated to equal the recorded match player.
    #[account(mut, constraint = player.key() == xmatch.player @ CoordinationError::XCertMismatch)]
    pub player: AccountInfo<'info>,
}

#[cfg(test)]
mod chain_tag_tests {
    use super::{
        can_settle_xmatch_in_status, can_submit_counter_equivocation,
        compute_refund_timeout_opens_at, equivocation_outcome, route_xleg_prize_for_tournament,
        solana_chain_tag, validate_open_claim_step, validate_supersede_step,
        verify_lock_authorization, verify_match_live, MAX_CLAIM_WINDOW_MULTIPLIER,
        XKIND_TIMEOUT_BOTH_FORFEIT, XKIND_TIMEOUT_P1_WINS, XKIND_TIMEOUT_P2_WINS,
    };
    use crate::cert::{keccak256, CertLegArg, MatchLiveCertArg, TERMINAL_STEP_COUNT};
    use crate::errors::CoordinationError;
    use crate::state::{XChainMatch, XChainStatus, XPayoutPool, XPoolDailyWindow};
    use anchor_lang::prelude::Pubkey;

    // The two cluster CAIP-2 strings (must mirror crates/chain-registry).
    const DEVNET: &[u8] = b"solana:EtWTRABZaYq6iMfeYKouRu166VU2xqa1";
    const MAINNET: &[u8] = b"solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp";

    fn dummy_xmatch() -> XChainMatch {
        XChainMatch {
            match_id: [0x11; 32],
            tournament_id: 1,
            player: Pubkey::default(),
            player_is_p1: 1,
            session_key: [0x22; 20],
            counter_session_key: [0x33; 20],
            stake_lamports: 50_000_000,
            tranche_lamports: 40_000_000,
            fund_deadline: 1_000,
            match_deadline: 2_000,
            locked_at: 1_500,
            // Fixed global settlement-open boundary: D + 7*W = 2_000 + 7*3_600 = 27_200.
            claim_window_end: 27_200,
            claim_window_secs: 3_600,
            match_live_digest: [0x44; 32],
            best_step_count: 1,
            best_outcome_kind: 6,
            local_equivocated: false,
            counter_equivocated: false,
            status: XChainStatus::Claiming,
            bump: 255,
        }
    }

    #[test]
    fn tag_matches_the_build_feature_cluster() {
        let expected = if cfg!(feature = "mainnet") {
            MAINNET
        } else {
            DEVNET
        };
        assert_eq!(solana_chain_tag(), keccak256(expected));
    }

    #[test]
    fn the_two_clusters_produce_distinct_tags() {
        assert_ne!(keccak256(DEVNET), keccak256(MAINNET));
    }

    #[test]
    fn fixed_global_step_schedule_guarantees_full_response_window_without_leg_desync() {
        let m = dummy_xmatch();
        let d = m.match_deadline;
        let w = m.claim_window_secs;

        // Every step k in 0..=4 closes at D + (k+1)*W, guaranteeing a full W
        // response window for any higher step k' > k or equivocation at D + 6*W.
        for step in 0..=TERMINAL_STEP_COUNT {
            let expected =
                d.saturating_add(i64::from(step.saturating_add(1)).saturating_mul(i64::from(w)));
            assert_eq!(
                xchain_core::step_claim_deadline(d, w, step).unwrap(),
                expected
            );
        }
        assert_eq!(
            xchain_core::dispute_close_deadline(d, w).unwrap(),
            d.saturating_add(6i64.saturating_mul(i64::from(w)))
        );
        assert_eq!(
            xchain_core::claim_window_end(d, w, w).unwrap(),
            d.saturating_add(7i64.saturating_mul(i64::from(w)))
        );
        assert_eq!(XPoolDailyWindow::SPACE, 33);
    }

    #[test]
    fn step_count_bounds_and_single_counter_equivocation_prevent_unbounded_extensions() {
        // open_xclaim accepts 0..=TERMINAL_STEP_COUNT and rejects > TERMINAL_STEP_COUNT.
        for step in 0..=TERMINAL_STEP_COUNT {
            assert!(validate_open_claim_step(step).is_ok());
        }
        assert!(validate_open_claim_step(5).is_err());
        assert!(validate_open_claim_step(u8::MAX).is_err());

        // supersede_xclaim requires strictly increasing step within 0..=4.
        let mut m = dummy_xmatch();
        m.best_step_count = 1;
        assert!(validate_supersede_step(&m, 1).is_err());
        assert!(validate_supersede_step(&m, 2).is_ok());
        assert!(validate_supersede_step(&m, 4).is_ok());
        assert!(validate_supersede_step(&m, 5).is_err());
        m.best_step_count = 4;
        assert!(validate_supersede_step(&m, 4).is_err());
        assert!(validate_supersede_step(&m, 5).is_err());

        // Equivocation verdict blocks further supersedes.
        m.best_step_count = u8::MAX;
        assert!(validate_supersede_step(&m, 4).is_err());

        // submit_equivocation_proof may execute at most once per match.
        let mut eq_m = dummy_xmatch();
        eq_m.status = XChainStatus::Locked;
        assert!(can_submit_counter_equivocation(&eq_m));
        eq_m.status = XChainStatus::Claiming;
        assert!(can_submit_counter_equivocation(&eq_m));
        eq_m.counter_equivocated = true;
        assert!(!can_submit_counter_equivocation(&eq_m));
    }

    #[test]
    fn finalized_tournament_redirects_xleg_prize_to_treasury() {
        // Active tournament keeps treasury/prize split intact.
        let (tr, pr) = route_xleg_prize_for_tournament(25_000_000, 25_000_000, false).unwrap();
        assert_eq!(tr, 25_000_000);
        assert_eq!(pr, 25_000_000);

        // Finalized tournament routes all prize lamports into treasury (P2-03).
        let (tr_fin, pr_fin) =
            route_xleg_prize_for_tournament(25_000_000, 25_000_000, true).unwrap();
        assert_eq!(tr_fin, 50_000_000);
        assert_eq!(pr_fin, 0);
    }

    #[test]
    fn equivocation_verdict_and_settle_xmatch_claiming_guard_are_symmetric() {
        assert_eq!(
            equivocation_outcome(true, true, false),
            XKIND_TIMEOUT_P2_WINS
        );
        assert_eq!(
            equivocation_outcome(false, true, false),
            XKIND_TIMEOUT_P1_WINS
        );
        assert_eq!(
            equivocation_outcome(true, false, true),
            XKIND_TIMEOUT_P1_WINS
        );
        assert_eq!(
            equivocation_outcome(false, false, true),
            XKIND_TIMEOUT_P2_WINS
        );
        assert_eq!(
            equivocation_outcome(true, true, true),
            XKIND_TIMEOUT_BOTH_FORFEIT
        );
        assert_eq!(
            equivocation_outcome(false, true, true),
            XKIND_TIMEOUT_BOTH_FORFEIT
        );

        let mut m = dummy_xmatch();
        m.status = XChainStatus::Locked;
        assert!(can_settle_xmatch_in_status(&m));

        m.status = XChainStatus::Claiming;
        assert!(can_settle_xmatch_in_status(&m));

        m.local_equivocated = true;
        assert!(!can_settle_xmatch_in_status(&m));

        // CRIT-1: counter_equivocated no longer blocks 3-of-3 terminal OutcomeCert settlement.
        m.local_equivocated = false;
        m.counter_equivocated = true;
        assert!(can_settle_xmatch_in_status(&m));
    }

    #[test]
    fn fixed_claim_window_never_races_locked_leg_refund_timeout() {
        let leg_a = dummy_xmatch();
        let max_claim_window_secs = leg_a.claim_window_secs;
        let skew_margin_secs: u32 = 900;

        let expected_settle_open = i128::from(leg_a.match_deadline).saturating_add(
            i128::from(MAX_CLAIM_WINDOW_MULTIPLIER)
                .saturating_mul(i128::from(max_claim_window_secs)),
        );
        assert_eq!(i128::from(leg_a.claim_window_end), expected_settle_open);

        // Untouched Locked Leg B has the identical fixed global claim_window_end = D + 7*W,
        // and its refund_xmatch_timeout backstop opens strictly AFTER D + 7*max_W + 2*S (SF1).
        let leg_b_timeout_opens_at = compute_refund_timeout_opens_at(
            leg_a.match_deadline,
            max_claim_window_secs,
            skew_margin_secs,
            leg_a.claim_window_end,
        )
        .unwrap();
        assert_eq!(
            leg_b_timeout_opens_at,
            expected_settle_open.saturating_add(2i128.saturating_mul(i128::from(skew_margin_secs)))
        );
        assert!(
            leg_b_timeout_opens_at
                >= i128::from(leg_a.claim_window_end)
                    .saturating_add(2i128.saturating_mul(i128::from(skew_margin_secs)))
        );
    }

    #[test]
    fn late_mirror_claim_flag_and_win_cap_preserve_zero_float_drain() {
        let mut m = dummy_xmatch();
        assert!(m.is_p1());
        assert!(!m.claim_extended());
        assert!(!m.is_late_mirror_claim());

        m.set_claim_extended();
        m.set_late_mirror_claim();
        assert!(m.is_p1(), "p1 bit preserved");
        assert!(m.claim_extended(), "claim_extended bit preserved");
        assert!(m.is_late_mirror_claim(), "late_mirror bit set");
        assert_eq!(XChainMatch::SPACE, 211);

        // Normal window: WinAll is preserved.
        assert_eq!(
            super::cap_late_mirror_outcome(false, crate::payoff::XKIND_TIMEOUT_P1_WINS, true),
            crate::payoff::XKIND_TIMEOUT_P1_WINS
        );
        // Late mirror: WinAll for local seat is capped to HomogBothCorrect (KeepStake, 0 tranche drawn).
        assert_eq!(
            super::cap_late_mirror_outcome(true, crate::payoff::XKIND_TIMEOUT_P1_WINS, true),
            crate::payoff::XKIND_HOMOG_BOTH_CORRECT
        );
        assert_eq!(
            super::cap_late_mirror_outcome(true, crate::payoff::XKIND_HETERO_P1_WINS, true),
            crate::payoff::XKIND_HOMOG_BOTH_CORRECT
        );
        assert_eq!(
            super::cap_late_mirror_outcome(true, crate::payoff::XKIND_TIMEOUT_P2_WINS, false),
            crate::payoff::XKIND_HOMOG_BOTH_CORRECT
        );
        // Late mirror: LoseAll and non-WinAll outcomes remain unchanged.
        assert_eq!(
            super::cap_late_mirror_outcome(true, crate::payoff::XKIND_TIMEOUT_P2_WINS, true),
            crate::payoff::XKIND_TIMEOUT_P2_WINS
        );
        assert_eq!(
            super::cap_late_mirror_outcome(true, crate::payoff::XKIND_HOMOG_P1_CORRECT, true),
            crate::payoff::XKIND_HOMOG_P1_CORRECT
        );
        assert_eq!(
            super::cap_late_mirror_outcome(true, crate::payoff::XKIND_BOTH_WRONG, true),
            crate::payoff::XKIND_BOTH_WRONG
        );
    }

    #[test]
    fn low03_and_crit2_verify_lock_and_match_live_reject_bad_tournament_role_and_deadlines() {
        let mut m = dummy_xmatch();
        m.fund_deadline = 10_000;
        m.match_deadline = 20_000;
        m.locked_at = 5_000;
        m.player_is_p1 = 0; // P2 seat: previously cert.a_is_p1 == 2 bypassed `(a_is_p1 == 1) == false`!

        let pool = XPayoutPool {
            operator: Pubkey::default(),
            operator_signer: [0x55; 20],
            free_lamports: 500_000_000,
            locked_lamports: 0,
            max_tranche_lamports: 100_000_000,
            max_claim_window_secs: 3_600,
            skew_margin_secs: 900,
            bump: 255,
        };
        let chain_tag = solana_chain_tag();
        let base_cert = MatchLiveCertArg {
            match_id: m.match_id,
            tournament_id: m.tournament_id,
            matchup_commitment: [0xaa; 32],
            leg_a: CertLegArg {
                chain_tag,
                contract: crate::ID.to_bytes(),
                player: m.player.to_bytes(),
                session_key: m.session_key,
                stake: u128::from(m.stake_lamports),
                tranche: u128::from(m.tranche_lamports),
            },
            leg_b: CertLegArg {
                chain_tag: [0xbb; 32],
                contract: [0xcc; 32],
                player: [0xdd; 32],
                session_key: m.counter_session_key,
                stake: u128::from(m.stake_lamports),
                tranche: u128::from(m.tranche_lamports),
            },
            quote_timestamp: 5_000,
            quote_max_age_secs: 600,
            match_deadline: 20_000,
            claim_window_secs: 3_600,
            a_is_p1: 0,
        };
        let zero_sig = [0u8; 65];
        let zero_sigs = [zero_sig; 3];

        // LOW-03: mismatched tournament_id rejected on both lock and match-live paths.
        let mut bad_tid = base_cert.clone();
        bad_tid.tournament_id = m.tournament_id.saturating_add(1);
        assert_eq!(
            verify_lock_authorization(&m, &bad_tid, &zero_sig, &pool, chain_tag, 5_000, false)
                .unwrap_err(),
            CoordinationError::XCertMismatch.into()
        );
        assert_eq!(
            verify_match_live(&m, &bad_tid, &zero_sigs, &pool, chain_tag).unwrap_err(),
            CoordinationError::XCertMismatch.into()
        );

        // LOW-03: non-boolean a_is_p1 == 2 rejected even when local player is P2 (is_p1 == false).
        let mut bad_role = base_cert.clone();
        bad_role.a_is_p1 = 2;
        assert_eq!(
            verify_lock_authorization(&m, &bad_role, &zero_sig, &pool, chain_tag, 5_000, false)
                .unwrap_err(),
            CoordinationError::XCertMismatch.into()
        );
        assert_eq!(
            verify_match_live(&m, &bad_role, &zero_sigs, &pool, chain_tag).unwrap_err(),
            CoordinationError::XCertMismatch.into()
        );

        // CRIT-2: quote validity extending past fund_deadline rejected before signature verification for non-operator.
        let mut quote_over = base_cert.clone();
        quote_over.quote_timestamp = 5_000;
        quote_over.quote_max_age_secs = 5_001;
        assert_eq!(
            verify_lock_authorization(&m, &quote_over, &zero_sig, &pool, chain_tag, 5_000, false)
                .unwrap_err(),
            CoordinationError::XDeadlinePassed.into()
        );

        // CRIT-2: non-operator lock attempt with now + 2 * skew > fund_deadline (8201 + 1800 > 10000) rejected.
        let mut late_lock = base_cert.clone();
        late_lock.quote_timestamp = 8_201;
        late_lock.quote_max_age_secs = 60;
        assert_eq!(
            verify_lock_authorization(&m, &late_lock, &zero_sig, &pool, chain_tag, 8_201, false)
                .unwrap_err(),
            CoordinationError::XDeadlinePassed.into()
        );

        // W2-CRIT-1: operator bypasses quote_valid_until and 2*skew buffer up to fund_deadline (10_000),
        // reaching signature recovery (`InvalidGameState` on zero_sig v=0), and is rejected past fund_deadline (10_001).
        let mut op_grace = base_cert;
        op_grace.quote_timestamp = 5_000;
        op_grace.quote_max_age_secs = 60; // quote expired at 5_060 << 10_000
        assert_eq!(
            verify_lock_authorization(&m, &op_grace, &zero_sig, &pool, chain_tag, 10_000, true)
                .unwrap_err(),
            CoordinationError::InvalidGameState.into()
        );
        assert_eq!(
            verify_lock_authorization(&m, &op_grace, &zero_sig, &pool, chain_tag, 10_001, true)
                .unwrap_err(),
            CoordinationError::XDeadlinePassed.into()
        );
    }
}
