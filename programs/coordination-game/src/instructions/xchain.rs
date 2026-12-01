//! Cross-chain match instructions — the Solana leg of Solana↔EVM matches.
//! The Solana program is ALWAYS leg A in the certificate (the EVM contract
//! is leg B). This module mirrors evm/src/CrossChainGame.sol, translated to
//! Anchor; the cryptographic core (cert digest + signer recovery) and the
//! payoff core (resolve_xleg) live in `crate::cert` / `crate::payoff` and
//! are unit-tested against the same golden vectors as the EVM side.

use crate::cert::{
    recover_eth_address, require_signer, CertLegArg, CheckpointArg, MatchLiveCertArg,
    MatchLiveCertNoA, OutcomeCertArg, TERMINAL_STEP_COUNT,
};
use crate::errors::CoordinationError;
use crate::events::{
    XClaimOpened, XClaimSuperseded, XEquivocationProven, XLocalEquivocationProven, XMatchCreated,
    XMatchRefunded, XMatchSettled, XPoolDeposited, XPoolWithdrawn, XTrancheLocked,
};
use crate::instructions::utils::transfer_lamports;
use crate::payoff::{resolve_xleg, XLegResolution};
use crate::state::{
    GlobalConfig, PlayerProfile, Tournament, XChainMatch, XChainStatus, XPayoutPool,
};
use anchor_lang::prelude::*;

const XKIND_TIMEOUT_P1_WINS: u8 = 6;
const XKIND_TIMEOUT_P2_WINS: u8 = 7;
const XKIND_TIMEOUT_BOTH_FORFEIT: u8 = 8;

fn is_timeout_kind(kind: u8) -> bool {
    matches!(
        kind,
        XKIND_TIMEOUT_P1_WINS | XKIND_TIMEOUT_P2_WINS | XKIND_TIMEOUT_BOTH_FORFEIT
    )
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
    require!(skew_margin_secs > 0, CoordinationError::XBadConfig);
    let pool = &mut ctx.accounts.pool;
    pool.operator = operator;
    pool.operator_signer = operator_signer;
    pool.free_lamports = 0;
    pool.locked_lamports = 0;
    pool.max_tranche_lamports = max_tranche_lamports;
    pool.max_claim_window_secs = max_claim_window_secs;
    pool.skew_margin_secs = skew_margin_secs;
    pool.bump = ctx.bumps.pool;
    require!(pool.locked_lamports == 0, CoordinationError::XBadConfig);
    Ok(())
}

pub fn xpool_deposit(ctx: Context<XPoolDeposit>, amount: u64) -> Result<()> {
    require!(amount > 0, CoordinationError::XBadConfig);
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
    let pool = &mut ctx.accounts.pool;
    pool.free_lamports = pool
        .free_lamports
        .checked_add(amount)
        .ok_or(CoordinationError::ArithmeticOverflow)?;
    emit!(XPoolDeposited {
        funder: ctx.accounts.funder.key(),
        amount,
    });
    Ok(())
}

pub fn xpool_withdraw(ctx: Context<XPoolWithdraw>, amount: u64) -> Result<()> {
    let pool = &mut ctx.accounts.pool;
    require!(
        amount <= pool.free_lamports,
        CoordinationError::XPoolInsufficient
    );
    let pool_ai = pool.to_account_info();
    let pool_rent_floor = Rent::get()?.minimum_balance(pool_ai.data_len());
    require!(
        pool_ai.lamports().saturating_sub(amount) >= pool_rent_floor,
        CoordinationError::XPoolInsufficient
    );
    pool.free_lamports = pool
        .free_lamports
        .checked_sub(amount)
        .ok_or(CoordinationError::ArithmeticOverflow)?;
    transfer_lamports(&pool_ai, &ctx.accounts.operator.to_account_info(), amount)?;
    emit!(XPoolWithdrawn { amount });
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
    require!(
        args.fund_deadline > now && args.match_deadline > args.fund_deadline,
        CoordinationError::XDeadlinePassed
    );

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
    m.player_is_p1 = u8::from(args.player_is_p1);
    m.session_key = args.session_key;
    m.counter_session_key = args.counter_session_key;
    m.stake_lamports = args.stake_lamports;
    m.tranche_lamports = 0;
    m.fund_deadline = args.fund_deadline;
    m.match_deadline = args.match_deadline;
    m.best_step_count = 0;
    m.best_outcome_kind = 0;
    m.local_equivocated = false;
    m.counter_equivocated = false;
    m.status = XChainStatus::Funded;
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
        ctx.accounts.xmatch.status == XChainStatus::Funded,
        CoordinationError::XInvalidStatus
    );
    let tranche_lamports = verify_lock_authorization(
        &ctx.accounts.xmatch,
        &cert,
        &operator_sig,
        &ctx.accounts.pool,
        solana_chain_tag(),
        now,
    )?;
    require!(
        tranche_lamports <= ctx.accounts.pool.max_tranche_lamports,
        CoordinationError::XTrancheTooLarge
    );
    require!(
        tranche_lamports <= ctx.accounts.pool.free_lamports,
        CoordinationError::XPoolInsufficient
    );
    let window_end = claim_window_end(
        ctx.accounts.xmatch.match_deadline,
        cert.claim_window_secs,
        &ctx.accounts.pool,
    )?;
    let live_digest = cert.digest();

    let pool = &mut ctx.accounts.pool;
    pool.free_lamports = pool
        .free_lamports
        .checked_sub(tranche_lamports)
        .ok_or(CoordinationError::ArithmeticOverflow)?;
    pool.locked_lamports = pool
        .locked_lamports
        .checked_add(tranche_lamports)
        .ok_or(CoordinationError::ArithmeticOverflow)?;
    let m = &mut ctx.accounts.xmatch;
    m.tranche_lamports = tranche_lamports;
    m.locked_at = now;
    m.claim_window_secs = cert.claim_window_secs;
    m.claim_window_end = window_end;
    m.match_live_digest = live_digest;
    m.status = XChainStatus::Locked;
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
fn verify_lock_authorization(
    m: &XChainMatch,
    cert: &MatchLiveCertArg,
    operator_sig: &[u8; 65],
    pool: &XPayoutPool,
    chain_tag: [u8; 32],
    now: i64,
) -> Result<u64> {
    let leg = &cert.leg_a; // leg A is ALWAYS the Solana leg
    require!(
        leg.chain_tag == chain_tag
            && leg.contract == crate::ID.to_bytes()
            && leg.player == m.player.to_bytes()
            && leg.session_key == m.session_key
            && cert.leg_b.session_key == m.counter_session_key
            && u64::try_from(leg.stake).unwrap_or(u64::MAX) == m.stake_lamports
            && cert.match_deadline == u64::try_from(m.match_deadline).unwrap_or(0)
            && (cert.a_is_p1 == 1) == m.is_p1(),
        CoordinationError::XCertMismatch
    );
    let quote_ok = u128::from(cert.quote_timestamp)
        .checked_add(u128::from(cert.quote_max_age_secs))
        .ok_or(CoordinationError::ArithmeticOverflow)?
        >= u128::try_from(now).unwrap_or(0);
    require!(quote_ok, CoordinationError::XStaleQuote);

    require_signer(&cert.digest(), operator_sig, &pool.operator_signer)?;
    u64::try_from(leg.tranche).map_err(|_| CoordinationError::XTrancheTooLarge.into())
}

// ---------------------------------------------------------------------------
// Settlement — terminal certificates (instant path)
// ---------------------------------------------------------------------------

pub(crate) fn can_settle_xmatch_in_status(m: &XChainMatch) -> bool {
    m.status == XChainStatus::Locked
        || (m.status == XChainStatus::Claiming && !m.local_equivocated && !m.counter_equivocated)
}

pub fn settle_xmatch(
    ctx: Context<SettleXMatch>,
    cert_no_a: MatchLiveCertNoA,
    outcome: OutcomeCertArg,
    live_sigs: [[u8; 65]; 3],
    oc_sigs: [[u8; 65]; 3],
) -> Result<()> {
    // Checks (read-only). Matches EVM `CrossChainGame.settle`: terminal cert
    // settlement is permitted from `Locked` or from `Claiming` ONLY when no
    // equivocation has been proven on either side.
    require!(
        can_settle_xmatch_in_status(&ctx.accounts.xmatch),
        CoordinationError::XInvalidStatus
    );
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
    // Reject out-of-range kinds at the boundary: the cert digest normalizes
    // unknown kinds, so an explicit range check keeps the signed value and
    // the executed value the same.
    require!(
        outcome.outcome_kind <= XKIND_TIMEOUT_BOTH_FORFEIT,
        CoordinationError::XBadOutcome
    );
    require!(
        outcome.step_count == TERMINAL_STEP_COUNT || is_timeout_kind(outcome.outcome_kind),
        CoordinationError::XBadOutcome
    );
    let oc_digest = outcome.digest();
    require_signer(&oc_digest, &oc_sigs[0], &cert.leg_a.session_key)?;
    require_signer(&oc_digest, &oc_sigs[1], &cert.leg_b.session_key)?;
    require_signer(&oc_digest, &oc_sigs[2], &ctx.accounts.pool.operator_signer)?;

    // Effects.
    ctx.accounts.xmatch.status = XChainStatus::Settled;
    ctx.accounts.xmatch.match_live_digest = live_digest;
    ctx.accounts.player_profile.init_if_new(
        ctx.accounts.xmatch.player,
        ctx.accounts.xmatch.tournament_id,
        ctx.bumps.player_profile,
    );

    // Interactions.
    execute_xleg(
        outcome.outcome_kind,
        &ctx.accounts.xmatch,
        &mut ctx.accounts.pool,
        &mut ctx.accounts.tournament,
        &mut ctx.accounts.player_profile,
        &ctx.accounts.global_config,
        &ctx.accounts.treasury,
        &ctx.accounts.player,
    )
}

// ---------------------------------------------------------------------------
// Settlement — contested / timeout claims (optimistic path)
// ---------------------------------------------------------------------------

/// The claim window closes at match_deadline + claim_window_secs — anchored
/// to the deadline (shared by both legs via the cert), NOT file time, so a
/// claim on one leg can never race a refund on the other. Bounded by the
/// pool's max so the refund backstop always strictly follows it.
fn claim_window_end(
    match_deadline: i64,
    claim_window_secs: u32,
    pool: &XPayoutPool,
) -> Result<i64> {
    require!(
        claim_window_secs <= pool.max_claim_window_secs,
        CoordinationError::XBadConfig
    );
    match_deadline
        .checked_add(i64::from(claim_window_secs))
        .ok_or(error!(CoordinationError::ArithmeticOverflow))
}

/// Validates a checkpoint step count on `open_xclaim` (0..=TERMINAL_STEP_COUNT).
pub(crate) fn validate_open_claim_step(step_count: u8) -> Result<()> {
    require!(
        step_count <= TERMINAL_STEP_COUNT,
        CoordinationError::XBadOutcome
    );
    Ok(())
}

/// Validates a checkpoint step count on `supersede_xclaim`: equivocation
/// verdicts are final, and step count must strictly increase within
/// `0..=TERMINAL_STEP_COUNT` (so at most 4 supersedes can ever occur).
pub(crate) fn validate_supersede_step(m: &XChainMatch, step_count: u8) -> Result<()> {
    require!(
        !m.local_equivocated && m.best_step_count != u8::MAX,
        CoordinationError::XBadOutcome
    );
    require!(
        step_count > m.best_step_count && step_count <= TERMINAL_STEP_COUNT,
        CoordinationError::XBadOutcome
    );
    Ok(())
}

/// Returns `true` iff `submit_equivocation_proof` may execute for `m`.
/// Rejecting repeated counter-equivocation proofs (`!m.counter_equivocated`)
/// ensures equivocation can extend the claim window at most once per match.
pub(crate) fn can_submit_counter_equivocation(m: &XChainMatch) -> bool {
    (m.status == XChainStatus::Locked || m.status == XChainStatus::Claiming)
        && !m.counter_equivocated
}

/// Guarantees a full `m.claim_window_secs` response window from `now` whenever
/// a claim is opened, superseded, or updated by counterparty equivocation
/// (P0-01). Infinite extension griefing is structurally impossible because
/// `step_count` strictly increases in `0..=TERMINAL_STEP_COUNT` (at most 5
/// distinct steps) and `submit_equivocation_proof` executes at most once.
pub(crate) fn maybe_extend_claim_window(m: &mut XChainMatch, now: i64) -> Result<()> {
    let extended_end = now
        .checked_add(i64::from(m.claim_window_secs))
        .ok_or(CoordinationError::ArithmeticOverflow)?;
    if extended_end > m.claim_window_end {
        m.set_claim_extended();
        m.claim_window_end = extended_end;
    }
    Ok(())
}

/// Caps a `WinAll` outcome to `HomogBothCorrect` (`KeepStake`) when a match
/// entered `Claiming` via the post-`claim_window_end` cross-leg mirror window.
/// This guarantees a late-mirrored leg can never draw from operator float while
/// still letting an honest player recover 100% of their stake if challenged
/// with a stale losing checkpoint.
pub(crate) fn cap_late_mirror_outcome(
    is_late_mirror: bool,
    outcome_kind: u8,
    local_is_p1: bool,
) -> u8 {
    if is_late_mirror && crate::payoff::is_xleg_win_all(outcome_kind, local_is_p1) {
        crate::payoff::XKIND_HOMOG_BOTH_CORRECT
    } else {
        outcome_kind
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
    require!(
        ctx.accounts.xmatch.status == XChainStatus::Locked
            && !ctx.accounts.xmatch.local_equivocated,
        CoordinationError::XInvalidStatus
    );
    let window_end = ctx.accounts.xmatch.claim_window_end;
    let is_late_mirror = now > window_end;
    if is_late_mirror {
        let opens_at = compute_refund_timeout_opens_at(
            ctx.accounts.xmatch.match_deadline,
            ctx.accounts.pool.max_claim_window_secs,
            ctx.accounts.pool.skew_margin_secs,
            window_end,
        )?;
        require!(
            i128::from(now) <= opens_at,
            CoordinationError::XDeadlinePassed
        );
    }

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

    let claimed_outcome = cp.derive_claim_outcome();
    let m = &mut ctx.accounts.xmatch;
    if is_late_mirror {
        // Past the initial claim window, ONLY a local `LoseAll` forfeiture
        // (exact mirror of a `WinAll` claim opened/superseded on the opposite
        // chain under clock skew or relay delay) may enter `Claiming`.
        require!(
            crate::payoff::is_xleg_lose_all(claimed_outcome, m.is_p1()),
            CoordinationError::XDeadlinePassed
        );
        m.set_late_mirror_claim();
    }
    maybe_extend_claim_window(m, now)?;
    m.status = XChainStatus::Claiming;
    m.match_live_digest = live_digest;
    m.best_step_count = cp.step_count;
    m.best_outcome_kind = claimed_outcome;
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
    require!(
        m.status == XChainStatus::Claiming,
        CoordinationError::XInvalidStatus
    );
    require!(
        now <= m.claim_window_end,
        CoordinationError::XDeadlinePassed
    );
    require!(
        cert.digest() == m.match_live_digest && cp.match_live_digest == m.match_live_digest,
        CoordinationError::XCertMismatch
    );
    // An equivocation verdict (best_step_count == MAX or local_equivocated) is final,
    // and step_count must strictly advance within 0..=TERMINAL_STEP_COUNT.
    validate_supersede_step(m, cp.step_count)?;
    verify_checkpoint(&cert, &cp, &cp_sigs)?;
    cp.verify_matchup_binding(&cert.matchup_commitment)?;

    let m = &mut ctx.accounts.xmatch;
    maybe_extend_claim_window(m, now)?;
    m.best_step_count = cp.step_count;
    m.best_outcome_kind = cap_late_mirror_outcome(
        m.is_late_mirror_claim(),
        cp.derive_claim_outcome(),
        m.is_p1(),
    );
    emit!(XClaimSuperseded {
        match_id: m.match_id,
        step_count: m.best_step_count,
        claimed_outcome: m.best_outcome_kind,
    });
    Ok(())
}

/// Two distinct checkpoints at the same step signed by the counterparty session
/// key = counterparty equivocation. Executable at most once per match
/// (`!m.counter_equivocated`) and guarantees a full `claim_window_secs`
/// response window from `now`.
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
    // `lock_xtranche` and use the snapshotted `claim_window_end` (NEW-CRIT-01).
    require!(
        m.match_live_digest == live_digest,
        CoordinationError::XCertMismatch
    );
    let window_end = m.claim_window_end;
    require!(now <= window_end, CoordinationError::XDeadlinePassed);
    require!(
        cp_a.match_live_digest == live_digest && cp_b.match_live_digest == live_digest,
        CoordinationError::XCertMismatch
    );
    require!(
        cp_a.step_count == cp_b.step_count,
        CoordinationError::XBadOutcome
    );
    let digest_a = cp_a.digest();
    let digest_b = cp_b.digest();
    require!(digest_a != digest_b, CoordinationError::XBadOutcome);

    let signer_a = recover_eth_address(&digest_a, &sig_a)?;
    let signer_b = recover_eth_address(&digest_b, &sig_b)?;
    require!(
        signer_a == signer_b && signer_a == m.counter_session_key,
        CoordinationError::XBadSignature
    );

    let local_is_p1 = m.is_p1();
    let m = &mut ctx.accounts.xmatch;
    maybe_extend_claim_window(m, now)?;
    m.counter_equivocated = true;
    m.status = XChainStatus::Claiming;
    let raw_outcome = equivocation_outcome(local_is_p1, m.local_equivocated, m.counter_equivocated);
    m.best_outcome_kind =
        cap_late_mirror_outcome(m.is_late_mirror_claim(), raw_outcome, local_is_p1);
    m.best_step_count = u8::MAX; // equivocation verdict is final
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
/// `settle_xmatch`, and `refund_xmatch_timeout`, and allows immediate
/// settlement via `settle_xclaim`.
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
        m.status == XChainStatus::Locked || m.status == XChainStatus::Claiming,
        CoordinationError::XInvalidStatus
    );
    let live_digest = m.match_live_digest;
    require!(live_digest != [0u8; 32], CoordinationError::XCertMismatch);
    require!(
        cp_a.match_live_digest == live_digest && cp_b.match_live_digest == live_digest,
        CoordinationError::XCertMismatch
    );
    require!(
        cp_a.step_count == cp_b.step_count,
        CoordinationError::XBadOutcome
    );
    let digest_a = cp_a.digest();
    let digest_b = cp_b.digest();
    require!(digest_a != digest_b, CoordinationError::XBadOutcome);

    let signer_a = recover_eth_address(&digest_a, &sig_a)?;
    let signer_b = recover_eth_address(&digest_b, &sig_b)?;
    require!(
        signer_a == signer_b && signer_a == m.session_key,
        CoordinationError::XBadSignature
    );

    let local_is_p1 = m.is_p1();
    let m = &mut ctx.accounts.xmatch;
    m.local_equivocated = true;
    m.status = XChainStatus::Claiming;
    m.best_outcome_kind = equivocation_outcome(local_is_p1, true, m.counter_equivocated);
    m.best_step_count = u8::MAX;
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
    require!(
        ctx.accounts.xmatch.status == XChainStatus::Claiming,
        CoordinationError::XInvalidStatus
    );
    if !ctx.accounts.xmatch.local_equivocated {
        require!(
            now > ctx.accounts.xmatch.claim_window_end,
            CoordinationError::XDeadlineNotReached
        );
    }
    let kind = ctx.accounts.xmatch.best_outcome_kind;
    ctx.accounts.xmatch.status = XChainStatus::ClaimSettled;
    ctx.accounts.player_profile.init_if_new(
        ctx.accounts.xmatch.player,
        ctx.accounts.xmatch.tournament_id,
        ctx.bumps.player_profile,
    );
    execute_xleg(
        kind,
        &ctx.accounts.xmatch,
        &mut ctx.accounts.pool,
        &mut ctx.accounts.tournament,
        &mut ctx.accounts.player_profile,
        &ctx.accounts.global_config,
        &ctx.accounts.treasury,
        &ctx.accounts.player,
    )
}

/// local-only → local forfeits (counterparty wins this leg); counter-only →
/// local wins; both → both forfeit.
fn equivocation_outcome(local_is_p1: bool, local_eq: bool, counter_eq: bool) -> u8 {
    if local_eq && counter_eq {
        return XKIND_TIMEOUT_BOTH_FORFEIT;
    }
    if local_eq {
        return if local_is_p1 {
            XKIND_TIMEOUT_P2_WINS
        } else {
            XKIND_TIMEOUT_P1_WINS
        };
    }
    if local_is_p1 {
        XKIND_TIMEOUT_P1_WINS
    } else {
        XKIND_TIMEOUT_P2_WINS
    }
}

// ---------------------------------------------------------------------------
// Refund paths — every non-happy path conserves value
// ---------------------------------------------------------------------------

pub fn refund_xmatch_nocert(ctx: Context<RefundXMatch>) -> Result<()> {
    let now = Clock::get()?.unix_timestamp;
    let m = &ctx.accounts.xmatch;
    require!(
        m.status == XChainStatus::Funded,
        CoordinationError::XInvalidStatus
    );
    require!(
        now > m.fund_deadline,
        CoordinationError::XDeadlineNotReached
    );
    let amount = m.stake_lamports;
    let xmatch_ai = ctx.accounts.xmatch.to_account_info();
    let xmatch_rent_floor = Rent::get()?.minimum_balance(xmatch_ai.data_len());
    require!(
        xmatch_ai.lamports().saturating_sub(amount) >= xmatch_rent_floor,
        CoordinationError::InsufficientLamports
    );
    ctx.accounts.xmatch.status = XChainStatus::RefundedNoCert;
    transfer_lamports(&xmatch_ai, &ctx.accounts.player, amount)?;
    emit!(XMatchRefunded {
        match_id: ctx.accounts.xmatch.match_id,
        to_player: amount,
    });
    Ok(())
}

/// Worst-case number of `claim_window_secs` intervals a contested leg can span:
/// 1 initial window (`match_deadline + W`) + 1 `open_xclaim` (step 0)
/// + 4 `supersede_xclaim` steps (`1..=TERMINAL_STEP_COUNT`)
/// + 1 `submit_equivocation_proof` = 7.
pub(crate) const MAX_CLAIM_WINDOW_MULTIPLIER: u32 = 7;

/// Computes the earliest unix timestamp (exclusive) when `refund_xmatch_timeout`
/// may execute on a `Locked` match. Anchoring the pool backstop to
/// `match_deadline + MAX_CLAIM_WINDOW_MULTIPLIER * max_claim_window_secs + 2 * skew`
/// guarantees that an untouched `Locked` leg can NEVER flat-refund while the
/// opposite leg is still within a valid extended claim chain (SF1).
pub(crate) fn compute_refund_timeout_opens_at(
    match_deadline: i64,
    max_claim_window_secs: u32,
    skew_margin_secs: u32,
    claim_window_end: i64,
) -> Result<i128> {
    let skew_margin = 2i128
        .checked_mul(i128::from(skew_margin_secs))
        .ok_or(CoordinationError::ArithmeticOverflow)?;
    let worst_case_claim_span = i128::from(MAX_CLAIM_WINDOW_MULTIPLIER)
        .checked_mul(i128::from(max_claim_window_secs))
        .ok_or(CoordinationError::ArithmeticOverflow)?;
    let pool_opens_at = i128::from(match_deadline)
        .checked_add(worst_case_claim_span)
        .and_then(|v| v.checked_add(skew_margin))
        .ok_or(CoordinationError::ArithmeticOverflow)?;
    let snapshotted_opens_at = i128::from(claim_window_end)
        .checked_add(skew_margin)
        .ok_or(CoordinationError::ArithmeticOverflow)?;
    Ok(pool_opens_at.max(snapshotted_opens_at))
}

pub fn refund_xmatch_timeout(ctx: Context<RefundXMatchTimeout>) -> Result<()> {
    let now = Clock::get()?.unix_timestamp;
    let pool = &ctx.accounts.pool;
    let m = &ctx.accounts.xmatch;
    // Only Locked matches (abandoned before any claim was opened) can be
    // flat-refunded. Matches in Claiming status MUST be settled via settle_xclaim
    // so the proven outcome is executed without draining operator float.
    require!(
        m.status == XChainStatus::Locked,
        CoordinationError::XInvalidStatus
    );
    // Opens strictly after worst-case extended claim window on either leg + 2*skew.
    let opens_at = compute_refund_timeout_opens_at(
        m.match_deadline,
        pool.max_claim_window_secs,
        pool.skew_margin_secs,
        m.claim_window_end,
    )?;
    require!(
        i128::from(now) > opens_at,
        CoordinationError::XDeadlineNotReached
    );

    let tranche = m.tranche_lamports;
    let amount = m.stake_lamports;
    let pool_ai = ctx.accounts.pool.to_account_info();
    let pool_rent_floor = Rent::get()?.minimum_balance(pool_ai.data_len());
    require!(
        pool_ai.lamports() >= pool_rent_floor,
        CoordinationError::XPoolInsufficient
    );
    let xmatch_ai = ctx.accounts.xmatch.to_account_info();
    let xmatch_rent_floor = Rent::get()?.minimum_balance(xmatch_ai.data_len());
    require!(
        xmatch_ai.lamports().saturating_sub(amount) >= xmatch_rent_floor,
        CoordinationError::InsufficientLamports
    );
    ctx.accounts.xmatch.status = XChainStatus::RefundedTimeout;
    // Release the locked tranche back to the pool's free balance.
    let pool = &mut ctx.accounts.pool;
    pool.locked_lamports = pool
        .locked_lamports
        .checked_sub(tranche)
        .ok_or(CoordinationError::ArithmeticOverflow)?;
    pool.free_lamports = pool
        .free_lamports
        .checked_add(tranche)
        .ok_or(CoordinationError::ArithmeticOverflow)?;
    transfer_lamports(&xmatch_ai, &ctx.accounts.player, amount)?;
    emit!(XMatchRefunded {
        match_id: ctx.accounts.xmatch.match_id,
        to_player: amount,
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
        leg.chain_tag == chain_tag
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
    // Quote freshness: quoted no earlier than max_age before the lock.
    let quote_ok = u128::from(cert.quote_timestamp)
        .checked_add(u128::from(cert.quote_max_age_secs))
        .ok_or(CoordinationError::ArithmeticOverflow)?
        >= u128::try_from(m.locked_at).unwrap_or(0);
    require!(quote_ok, CoordinationError::XStaleQuote);

    let digest = cert.digest();
    require_signer(&digest, &sigs[0], &cert.leg_a.session_key)?;
    require_signer(&digest, &sigs[1], &cert.leg_b.session_key)?;
    require_signer(&digest, &sigs[2], &pool.operator_signer)?;
    Ok(digest)
}

/// Route one leg's funds per `resolve_xleg` and move lamports (CEI: state
/// already advanced by the caller). Stake lives in the match PDA, tranche in
/// the pool PDA; winners draw from both, forfeits split treasury/pool/prize.
#[allow(clippy::too_many_arguments)]
fn execute_xleg<'info>(
    outcome_kind: u8,
    xmatch: &Account<'info, XChainMatch>,
    pool: &mut Account<'info, XPayoutPool>,
    tournament: &mut Account<'info, Tournament>,
    player_profile: &mut Account<'info, PlayerProfile>,
    global_config: &GlobalConfig,
    treasury: &AccountInfo<'info>,
    player: &AccountInfo<'info>,
) -> Result<()> {
    let stake = xmatch.stake_lamports;
    let tranche = xmatch.tranche_lamports;
    let local_is_p1 = xmatch.is_p1();
    let r: XLegResolution = resolve_xleg(
        outcome_kind,
        local_is_p1,
        stake,
        tranche,
        global_config.treasury_split_bps,
    )?;

    // Pool accounting: the locked tranche always leaves `locked`; the
    // released portion plus any reimbursement returns to `free`.
    pool.locked_lamports = pool
        .locked_lamports
        .checked_sub(tranche)
        .ok_or(CoordinationError::ArithmeticOverflow)?;
    let back_to_free = r
        .tranche_released
        .checked_add(r.to_pool_reimburse)
        .ok_or(CoordinationError::ArithmeticOverflow)?;
    pool.free_lamports = pool
        .free_lamports
        .checked_add(back_to_free)
        .ok_or(CoordinationError::ArithmeticOverflow)?;

    let (eff_to_treasury, eff_to_prize) =
        route_xleg_prize_for_tournament(r.to_treasury, r.to_prize, tournament.finalized)?;

    // Lamport moves. The tranche consumed by a win comes from the pool PDA;
    // everything else comes from the match PDA's stake.
    let tranche_consumed = tranche
        .checked_sub(r.tranche_released)
        .ok_or(CoordinationError::ArithmeticOverflow)?;
    let from_match = eff_to_treasury
        .checked_add(r.to_pool_reimburse)
        .and_then(|v| v.checked_add(eff_to_prize))
        .and_then(|v| v.checked_add(r.to_player.checked_sub(tranche_consumed)?))
        .ok_or(CoordinationError::ArithmeticOverflow)?;
    // Postcondition: the match PDA pays out EXACTLY its stake (never its
    // rent reserve), and the pool pays exactly the consumed tranche.
    require!(from_match == stake, CoordinationError::ArithmeticOverflow);
    let pool_ai = pool.to_account_info();
    let pool_rent_floor = Rent::get()?.minimum_balance(pool_ai.data_len());
    require!(
        pool_ai.lamports().saturating_sub(tranche_consumed) >= pool_rent_floor,
        CoordinationError::XPoolInsufficient
    );
    let xmatch_ai = xmatch.to_account_info();
    let xmatch_rent_floor = Rent::get()?.minimum_balance(xmatch_ai.data_len());
    require!(
        xmatch_ai.lamports().saturating_sub(from_match) >= xmatch_rent_floor,
        CoordinationError::InsufficientLamports
    );
    if tranche_consumed > 0 {
        transfer_lamports(&pool_ai, player, tranche_consumed)?;
    }
    let from_match_to_player = r
        .to_player
        .checked_sub(tranche_consumed)
        .ok_or(CoordinationError::ArithmeticOverflow)?;
    if from_match_to_player > 0 {
        transfer_lamports(&xmatch_ai, player, from_match_to_player)?;
    }
    if eff_to_treasury > 0 {
        transfer_lamports(&xmatch_ai, treasury, eff_to_treasury)?;
    }
    if r.to_pool_reimburse > 0 {
        transfer_lamports(&xmatch_ai, &pool_ai, r.to_pool_reimburse)?;
    }
    if eff_to_prize > 0 {
        transfer_lamports(&xmatch_ai, &tournament.to_account_info(), eff_to_prize)?;
        tournament.prize_lamports = tournament
            .prize_lamports
            .checked_add(eff_to_prize)
            .ok_or(CoordinationError::ArithmeticOverflow)?;
    }

    // Update the local player's profile only if the tournament has not already
    // finalized (P2-03, matching same-chain utils.rs & resolve_timeout.rs so
    // post-finalization settles cannot inflate eligibility or strand lamports).
    let (p1_won, p2_won) = chain_core::game::outcome_to_wins(outcome_kind)
        .map_err(|_| error!(CoordinationError::XBadOutcome))?;
    if !tournament.finalized {
        let won = if local_is_p1 { p1_won } else { p2_won };
        player_profile.update_after_game(won, xmatch.tournament_id)?;
    }

    emit!(XMatchSettled {
        match_id: xmatch.match_id,
        outcome_kind,
        to_player: r.to_player,
        to_treasury: eff_to_treasury,
    });
    Ok(())
}

/// If the match's tournament was already finalized before cross-chain settlement,
/// redirect `to_prize` into `treasury` so no lamports are stranded above the
/// finalized `prize_snapshot` (P2-03).
pub(crate) fn route_xleg_prize_for_tournament(
    to_treasury: u64,
    to_prize: u64,
    tournament_finalized: bool,
) -> Result<(u64, u64)> {
    if tournament_finalized {
        let combined_treasury = to_treasury
            .checked_add(to_prize)
            .ok_or(CoordinationError::ArithmeticOverflow)?;
        Ok((combined_treasury, 0))
    } else {
        Ok((to_treasury, to_prize))
    }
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
pub fn close_xmatch(ctx: Context<CloseXMatch>) -> Result<()> {
    let status = ctx.accounts.xmatch.status;
    require!(
        matches!(
            status,
            XChainStatus::Settled
                | XChainStatus::ClaimSettled
                | XChainStatus::RefundedNoCert
                | XChainStatus::RefundedTimeout
        ),
        CoordinationError::XInvalidStatus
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
        compute_refund_timeout_opens_at, equivocation_outcome, maybe_extend_claim_window,
        route_xleg_prize_for_tournament, solana_chain_tag, validate_open_claim_step,
        validate_supersede_step, MAX_CLAIM_WINDOW_MULTIPLIER, XKIND_TIMEOUT_BOTH_FORFEIT,
        XKIND_TIMEOUT_P1_WINS, XKIND_TIMEOUT_P2_WINS,
    };
    use crate::cert::{keccak256, TERMINAL_STEP_COUNT};
    use crate::state::{XChainMatch, XChainStatus};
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
            claim_window_end: 5_600,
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
    fn claim_window_guarantees_full_response_window_on_late_open_and_after_burned_extension() {
        let mut m = dummy_xmatch();
        assert!(!m.claim_extended());

        // (a) Filing open_xclaim right at t == claim_window_end (5600) MUST extend
        // claim_window_end by a full claim_window_secs (to 5600 + 3600 = 9200),
        // eliminating the 0-second challenge window (P0-01).
        maybe_extend_claim_window(&mut m, 5_600).unwrap();
        assert_eq!(m.claim_window_end, 9_200);
        assert!(m.claim_extended());
        assert!(m.is_p1());

        // (b) Burning a +1s extension on cp1 (at t=5601 -> 9201), then calling
        // supersede_xclaim(cp3) or submit_equivocation_proof right at t == 9201
        // MUST STILL grant a full claim_window_secs response window (9201 + 3600 = 12801).
        maybe_extend_claim_window(&mut m, 5_601).unwrap();
        assert_eq!(m.claim_window_end, 9_201);
        maybe_extend_claim_window(&mut m, 9_201).unwrap();
        assert_eq!(m.claim_window_end, 12_801);

        // Earlier timestamp before match_deadline does not shrink claim_window_end.
        let mut early = dummy_xmatch();
        maybe_extend_claim_window(&mut early, 1_500).unwrap();
        assert_eq!(early.claim_window_end, 5_600);
        assert!(!early.claim_extended());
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

        m.local_equivocated = false;
        m.counter_equivocated = true;
        assert!(!can_settle_xmatch_in_status(&m));
    }

    #[test]
    fn worst_case_extended_claim_chain_never_races_locked_leg_refund_timeout() {
        // Leg A starts at match_deadline = 2_000, claim_window_secs = max_claim_window_secs = 3_600,
        // initial claim_window_end = 2_000 + 3_600 = 5_600.
        let mut leg_a = dummy_xmatch();
        leg_a.status = XChainStatus::Locked;
        leg_a.best_step_count = 0;
        let max_claim_window_secs = leg_a.claim_window_secs;
        let skew_margin_secs: u32 = 900;

        // Worst-case legal extension sequence on Leg A:
        // 1) open_xclaim(step 0) at t == claim_window_end (2_000 + 1*W -> 2_000 + 2*W)
        validate_open_claim_step(0).unwrap();
        let t_open = leg_a.claim_window_end;
        maybe_extend_claim_window(&mut leg_a, t_open).unwrap();
        leg_a.status = XChainStatus::Claiming;
        leg_a.best_step_count = 0;

        // 2..5) supersede_xclaim(step 1..=4), each right at the boundary -> 2_000 + 6*W
        for step in 1..=TERMINAL_STEP_COUNT {
            validate_supersede_step(&leg_a, step).unwrap();
            let t_sup = leg_a.claim_window_end;
            maybe_extend_claim_window(&mut leg_a, t_sup).unwrap();
            leg_a.best_step_count = step;
        }

        // 6) submit_equivocation_proof right at the boundary -> 2_000 + 7*W
        assert!(can_submit_counter_equivocation(&leg_a));
        let t_eq = leg_a.claim_window_end;
        maybe_extend_claim_window(&mut leg_a, t_eq).unwrap();
        leg_a.counter_equivocated = true;
        leg_a.best_step_count = u8::MAX;

        // No further supersedes or counter-equivocation proofs are possible.
        assert!(validate_supersede_step(&leg_a, TERMINAL_STEP_COUNT).is_err());
        assert!(!can_submit_counter_equivocation(&leg_a));

        let expected_worst_case_end = i128::from(leg_a.match_deadline)
            + i128::from(MAX_CLAIM_WINDOW_MULTIPLIER) * i128::from(max_claim_window_secs);
        assert_eq!(i128::from(leg_a.claim_window_end), expected_worst_case_end);

        // Untouched Locked Leg B has initial claim_window_end = match_deadline + W,
        // yet its refund_xmatch_timeout backstop opens strictly AFTER Leg A's worst-case
        // claim_window_end + 2 * skew (SF1).
        let leg_b_initial_end = leg_a.match_deadline + i64::from(max_claim_window_secs);
        let leg_b_timeout_opens_at = compute_refund_timeout_opens_at(
            leg_a.match_deadline,
            max_claim_window_secs,
            skew_margin_secs,
            leg_b_initial_end,
        )
        .unwrap();
        assert_eq!(
            leg_b_timeout_opens_at,
            expected_worst_case_end + 2 * i128::from(skew_margin_secs)
        );
        assert!(
            leg_b_timeout_opens_at
                >= i128::from(leg_a.claim_window_end) + 2 * i128::from(skew_margin_secs)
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
}
