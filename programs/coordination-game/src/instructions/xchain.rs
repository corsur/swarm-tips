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
    XClaimOpened, XClaimSuperseded, XEquivocationProven, XLocalEquivocationProven,
    XLockOperatorUpdated, XMatchCreated, XMatchRefunded, XMatchSettled, XMirrorLockClamped,
    XPoolConfigUpdated, XPoolDailyCapUpdated, XPoolDeposited, XPoolWithdrawn, XShortfallClaimed,
    XShortfallRecorded, XTrancheLocked,
};
use crate::instructions::utils::{
    close_pda, is_forbidden_payout_pubkey, is_intrinsically_uncreditable,
    resolve_credit_destination, transfer_lamports, CreditDestination,
};
use crate::state::{
    GlobalConfig, PlayerProfile, Tournament, XChainMatch, XChainStatus, XLockOperator,
    XMatchShortfall, XPayoutPool, XPoolDailyWindow, XPoolFundedCount, XPoolShortfall,
};
use anchor_lang::prelude::*;

/// Upper bound on `remaining_accounts` inspected during executable-player
/// treasury fallback and companion shortfall PDA resolution (Anchor Rule 2).
const MAX_XMATCH_FALLBACK_ACCOUNTS: usize = 6;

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
        xchain_core::XChainCoreError::ShortfallOutstanding => {
            error!(CoordinationError::XShortfallOutstanding)
        }
        xchain_core::XChainCoreError::NothingToClaim => {
            error!(CoordinationError::XNothingToClaim)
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
    validate_xpool_config_params(
        operator,
        operator_signer,
        max_tranche_lamports,
        max_claim_window_secs,
        skew_margin_secs,
        &[],
    )?;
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

/// Authority-gated rotation of `XPayoutPool` operator, secp256k1 `operator_signer`,
/// and `max_tranche_lamports` (`CHAIN-6` / `ISA-CHAIN-5`). Preserves live `free_lamports`
/// and `locked_lamports` accounting untouched, keeps `max_claim_window_secs` and
/// `skew_margin_secs` immutable so live match deadlines (`CRIT-2`/`CHAIN-4`/`SF1`)
/// cannot shift retroactively, enforces `max_tranche_lamports <= daily_tranche_cap`
/// against `XPoolDailyWindow` in `remaining_accounts` (required whenever raising
/// `max_tranche_lamports`), requires full quiescence (`locked_lamports == 0 &&
/// total_pending_shortfall_lamports == 0 && funded_match_count == 0`, checking
/// `XPoolFundedCount` in `remaining_accounts`) for `operator_signer` rotation or
/// `max_tranche_lamports` reduction, enforces key separation from
/// `global_config.{authority, treasury, matchmaker}`, and requires the canonical
/// `XLockOperator` companion PDA in `remaining_accounts` when `pool.operator`
/// rotates so any active hot delegation is atomically revoked (`L-01` / `ISA-CHAIN-5`).
pub fn update_xpool_config(
    ctx: Context<UpdateXPoolConfig>,
    operator: Pubkey,
    operator_signer: [u8; 20],
    max_tranche_lamports: u64,
    max_claim_window_secs: u32,
    skew_margin_secs: u32,
) -> Result<()> {
    validate_update_xpool_config_keys(
        operator,
        operator_signer,
        &ctx.accounts.global_config,
        ctx.remaining_accounts,
    )?;
    let operator_changed = operator != ctx.accounts.pool.operator;
    let operator_signer_changed = operator_signer != ctx.accounts.pool.operator_signer;
    let max_tranche_raised = max_tranche_lamports > ctx.accounts.pool.max_tranche_lamports;
    let requires_quiescence =
        operator_signer_changed || max_tranche_lamports < ctx.accounts.pool.max_tranche_lamports;

    let daily_window =
        resolve_xpool_daily_window_for_update(ctx.remaining_accounts, max_tranche_raised)?;
    let funded_match_count =
        resolve_xpool_funded_count_for_update(ctx.remaining_accounts, requires_quiescence)?;

    let next_pool = xchain_core::plan_update_xpool_config(
        ctx.accounts.pool.to_core(),
        ctx.accounts.pool_shortfall.to_core(),
        daily_window,
        funded_match_count,
        operator_signer_changed,
        max_tranche_lamports,
        max_claim_window_secs,
        skew_margin_secs,
    )
    .map_err(map_xchain_core_err)?;
    let pool_key = ctx.accounts.pool.key();
    let revoked_stale_xlock = if operator_changed {
        revoke_stale_xlock_operator(&pool_key, ctx.remaining_accounts)?
    } else {
        false
    };
    let pool = &mut ctx.accounts.pool;
    pool.operator = operator;
    pool.operator_signer = operator_signer;
    pool.apply_core(next_pool);
    if revoked_stale_xlock {
        emit!(XLockOperatorUpdated {
            pool: pool_key,
            lock_operator: Pubkey::default(),
        });
    }
    emit!(XPoolConfigUpdated {
        operator,
        operator_signer,
        max_tranche_lamports: pool.max_tranche_lamports,
        max_claim_window_secs: pool.max_claim_window_secs,
        skew_margin_secs: pool.skew_margin_secs,
    });
    Ok(())
}

/// Inspects the canonical `XPoolDailyWindow` companion PDA (`[b"xpool_daily"]`)
/// in `remaining_accounts` during `update_xpool_config` (`ISA-CHAIN-5`).
///
/// - When present and program-owned: deserializes and returns `Ok(Some(window))`
///   so `plan_update_xpool_config` enforces `max_tranche_lamports <= daily_tranche_cap`.
/// - When present and System-owned with empty data (pool not yet initialized daily
///   window): returns `Ok(None)`.
/// - When omitted: returns `Err(XBadConfig)` if `required` (i.e. raising
///   `max_tranche_lamports`), else `Ok(None)`.
pub(crate) fn resolve_xpool_daily_window_for_update(
    remaining_accounts: &[AccountInfo],
    required: bool,
) -> Result<Option<xchain_core::DailyTrancheWindow>> {
    let (expected_pda, _) = Pubkey::find_program_address(&[b"xpool_daily"], &crate::ID);
    let Some(info) = remaining_accounts
        .iter()
        .take(MAX_XMATCH_FALLBACK_ACCOUNTS)
        .find(|acc| acc.key() == expected_pda)
    else {
        if required {
            return err!(CoordinationError::XBadConfig);
        }
        return Ok(None);
    };
    if info.owner == &anchor_lang::system_program::ID && info.data_is_empty() {
        return Ok(None);
    }
    require!(info.owner == &crate::ID, CoordinationError::XBadConfig);
    let data = info.try_borrow_data()?;
    let dw = XPoolDailyWindow::try_deserialize(&mut &data[..])
        .map_err(|_| error!(CoordinationError::XBadConfig))?;
    Ok(Some(dw.to_core()))
}

/// Inspects the canonical `XPoolFundedCount` companion PDA (`[b"xpool_funded_count"]`)
/// in `remaining_accounts` during `update_xpool_config` (`ISA-CHAIN-5`).
///
/// - When present and program-owned: deserializes and returns `Ok(funded_match_count)`.
/// - When present and System-owned with empty data (uninitialized): returns `Ok(0)`.
/// - When omitted: returns `Err(XBadConfig)` if `required` (i.e. `requires_quiescence`),
///   else `Ok(0)`.
pub(crate) fn resolve_xpool_funded_count_for_update(
    remaining_accounts: &[AccountInfo],
    required: bool,
) -> Result<u64> {
    let (expected_pda, _) = Pubkey::find_program_address(&[b"xpool_funded_count"], &crate::ID);
    let Some(info) = remaining_accounts
        .iter()
        .take(MAX_XMATCH_FALLBACK_ACCOUNTS)
        .find(|acc| acc.key() == expected_pda)
    else {
        if required {
            return err!(CoordinationError::XBadConfig);
        }
        return Ok(0);
    };
    if info.owner == &anchor_lang::system_program::ID && info.data_is_empty() {
        return Ok(0);
    }
    require!(info.owner == &crate::ID, CoordinationError::XBadConfig);
    let data = info.try_borrow_data()?;
    let fc = XPoolFundedCount::try_deserialize(&mut &data[..])
        .map_err(|_| error!(CoordinationError::XBadConfig))?;
    Ok(fc.funded_match_count)
}

/// Revokes an active canonical `XLockOperator` companion PDA
/// (`[b"xlock_operator", pool_key]`) passed in `remaining_accounts` when
/// `pool.operator` rotates via `update_xpool_config` (`L-01` / `ISA-CHAIN-5`),
/// without altering the 4-account `UpdateXPoolConfig` ABI or 41-byte
/// `XLockOperator` layout.
///
/// Requires the canonical `XLockOperator` PDA to be present in `remaining_accounts`
/// so callers cannot silently skip revocation when rotating `pool.operator`:
/// - Omitted from `remaining_accounts` -> `Err(XBadConfig)`.
/// - Present and uninitialized (System-owned, empty data) -> `Ok(false)`.
/// - Present and already revoked (`Pubkey::default()`) -> `Ok(false)`.
/// - Present and active -> requires writable, clears to `Pubkey::default()`, returns `Ok(true)`.
pub(crate) fn revoke_stale_xlock_operator(
    pool_key: &Pubkey,
    remaining_accounts: &[AccountInfo],
) -> Result<bool> {
    let (expected_pda, _) =
        Pubkey::find_program_address(&[b"xlock_operator", pool_key.as_ref()], &crate::ID);
    let Some(info) = remaining_accounts
        .iter()
        .take(MAX_XMATCH_FALLBACK_ACCOUNTS)
        .find(|acc| acc.key() == expected_pda)
    else {
        return err!(CoordinationError::XBadConfig);
    };
    if info.owner == &anchor_lang::system_program::ID && info.data_is_empty() {
        return Ok(false);
    }
    require!(info.owner == &crate::ID, CoordinationError::XBadConfig);
    let mut delegate = {
        let data = info.try_borrow_data()?;
        XLockOperator::try_deserialize(&mut &data[..])
            .map_err(|_| error!(CoordinationError::XBadConfig))?
    };
    if delegate.lock_operator == Pubkey::default() {
        return Ok(false);
    }
    require!(info.is_writable, CoordinationError::XBadConfig);
    delegate.lock_operator = Pubkey::default();
    let mut data = info.try_borrow_mut_data()?;
    delegate.try_serialize(&mut &mut data[..])?;
    Ok(true)
}

/// Increments the canonical `XPoolFundedCount` companion PDA
/// (`[b"xpool_funded_count"]`) when present and already initialized by authority
/// via `init_xpool_funded_count` (`ISA-CHAIN-5` / `MEDIUM-2`).
///
/// - When omitted OR uninitialized (System-owned with empty data): returns
///   `Ok(false)` cleanly (zero player rent grief and safe zero-downtime rollout
///   before authority calls `init_xpool_funded_count`).
/// - When program-owned (`info.owner == &crate::ID`): requires writable,
///   deserializes `XPoolFundedCount`, increments `funded_match_count` via
///   `checked_add(1)`, re-serializes, and returns `Ok(true)` so the caller sets
///   `FUNDED_COUNT_TRACKED_FLAG` on `xmatch`.
/// - Any other owner, non-writable initialized account, or corrupted data fails
///   closed with `XBadConfig`.
pub(crate) fn increment_xpool_funded_count(remaining_accounts: &[AccountInfo]) -> Result<bool> {
    let (expected_pda, _) = Pubkey::find_program_address(&[b"xpool_funded_count"], &crate::ID);
    let Some(fc_ai) = remaining_accounts
        .iter()
        .take(MAX_XMATCH_FALLBACK_ACCOUNTS)
        .find(|acc| acc.key() == expected_pda)
    else {
        return Ok(false);
    };
    if fc_ai.owner == &anchor_lang::system_program::ID && fc_ai.data_is_empty() {
        return Ok(false);
    }
    require!(
        fc_ai.owner == &crate::ID && fc_ai.is_writable,
        CoordinationError::XBadConfig
    );
    let mut state = {
        let data = fc_ai.try_borrow_data()?;
        XPoolFundedCount::try_deserialize(&mut &data[..])
            .map_err(|_| error!(CoordinationError::XBadConfig))?
    };
    state.funded_match_count = state
        .funded_match_count
        .checked_add(1)
        .ok_or(CoordinationError::ArithmeticOverflow)?;
    let mut data = fc_ai.try_borrow_mut_data()?;
    state.try_serialize(&mut &mut data[..])?;
    Ok(true)
}

/// Atomically decrements the canonical `XPoolFundedCount` companion PDA
/// (`[b"xpool_funded_count"]`) when a tracked `Funded` match leaves `Funded` via
/// `lock_xtranche` or `refund_xmatch_nocert` (`ISA-CHAIN-5`). Fails closed with
/// `XBadConfig` if the canonical writable PDA is omitted so tracked counts can
/// never stick above zero.
pub(crate) fn decrement_xpool_funded_count(remaining_accounts: &[AccountInfo]) -> Result<()> {
    let (expected_pda, _) = Pubkey::find_program_address(&[b"xpool_funded_count"], &crate::ID);
    let fc_ai = remaining_accounts
        .iter()
        .take(MAX_XMATCH_FALLBACK_ACCOUNTS)
        .find(|info| info.key() == expected_pda && info.owner == &crate::ID && info.is_writable)
        .ok_or_else(|| error!(CoordinationError::XBadConfig))?;
    let mut fc = {
        let data = fc_ai.try_borrow_data()?;
        XPoolFundedCount::try_deserialize(&mut &data[..])
            .map_err(|_| error!(CoordinationError::XBadConfig))?
    };
    fc.funded_match_count = fc
        .funded_match_count
        .checked_sub(1)
        .ok_or(CoordinationError::ArithmeticOverflow)?;
    let mut data = fc_ai.try_borrow_mut_data()?;
    fc.try_serialize(&mut &mut data[..])?;
    Ok(())
}

pub(crate) fn validate_update_xpool_config_keys(
    operator: Pubkey,
    operator_signer: [u8; 20],
    global_config: &GlobalConfig,
    remaining_accounts: &[AccountInfo],
) -> Result<()> {
    require!(
        operator != Pubkey::default()
            && !is_forbidden_payout_pubkey(&operator)
            && operator != global_config.authority
            && operator != global_config.treasury
            && operator != global_config.matchmaker,
        CoordinationError::XBadConfig
    );
    require!(operator_signer != [0u8; 20], CoordinationError::XBadConfig);
    for info in remaining_accounts.iter().take(MAX_XMATCH_FALLBACK_ACCOUNTS) {
        if info.key() == operator {
            require!(!info.executable, CoordinationError::XBadConfig);
        }
    }
    Ok(())
}

pub(crate) fn validate_xpool_config_params(
    operator: Pubkey,
    operator_signer: [u8; 20],
    max_tranche_lamports: u64,
    max_claim_window_secs: u32,
    skew_margin_secs: u32,
    remaining_accounts: &[AccountInfo],
) -> Result<()> {
    require!(
        operator != Pubkey::default() && !is_forbidden_payout_pubkey(&operator),
        CoordinationError::XBadConfig
    );
    require!(operator_signer != [0u8; 20], CoordinationError::XBadConfig);
    for info in remaining_accounts.iter().take(MAX_XMATCH_FALLBACK_ACCOUNTS) {
        if info.key() == operator {
            require!(!info.executable, CoordinationError::XBadConfig);
        }
    }
    let _ = xchain_core::plan_initialize_xpool(
        max_tranche_lamports,
        max_claim_window_secs,
        skew_margin_secs,
    )
    .map_err(map_xchain_core_err)?;
    Ok(())
}

/// Initializes the singleton `XPoolShortfall` companion PDA (`[b"xpool_shortfall"]`)
/// without resizing live 93-byte `XPayoutPool` accounts (`CHAIN-2`).
pub fn init_xpool_shortfall(ctx: Context<InitXPoolShortfall>) -> Result<()> {
    let sf = &mut ctx.accounts.pool_shortfall;
    sf.total_shortfall_lamports = 0;
    sf.total_pending_shortfall_lamports = 0;
    sf.bump = ctx.bumps.pool_shortfall;
    Ok(())
}

/// Initializes the singleton `XPoolFundedCount` companion PDA
/// (`[b"xpool_funded_count"]`) without resizing live 93-byte `XPayoutPool`
/// accounts (`ISA-CHAIN-5` / `MEDIUM-2`). Authority-gated and authority-funded
/// so `create_xmatch` players never pay singleton companion PDA rent.
pub fn init_xpool_funded_count(ctx: Context<InitXPoolFundedCount>) -> Result<()> {
    let fc = &mut ctx.accounts.pool_funded_count;
    fc.funded_match_count = 0;
    fc.bump = ctx.bumps.pool_funded_count;
    Ok(())
}

/// Optional explicit pre-initialization of a match's `XMatchShortfall` companion
/// PDA (`[b"xmatch_shortfall", match_id]`) before a clamped `lock_xtranche` (`CHAIN-2`).
pub fn init_xmatch_shortfall(ctx: Context<InitXMatchShortfall>) -> Result<()> {
    let msf = &mut ctx.accounts.match_shortfall;
    msf.match_id = ctx.accounts.xmatch.match_id;
    msf.player = ctx.accounts.xmatch.player;
    msf.pending_shortfall_lamports = 0;
    msf.owed_shortfall_lamports = 0;
    msf.bump = ctx.bumps.match_shortfall;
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
    // CHAIN-2: Owed and pending mirror-lock player shortfalls are strictly senior
    // and unconditionally block operator float withdrawal until cleared.
    xchain_core::check_pool_withdraw_shortfall_clear(ctx.accounts.pool_shortfall.to_core())
        .map_err(map_xchain_core_err)?;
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

/// Permissionless reimbursement of a winning player's recorded mirror-lock
/// shortfall from `XPayoutPool.free_lamports` (`CHAIN-2`, 100% EVM `claimShortfall`
/// parity). Supports partial claims when `pool.free_lamports < owed` so players
/// never deadlock, while refusing sub-rent partial payouts into 0-lamport EOAs
/// (never diverting a normal EOA's shortfall to treasury). Only permanently
/// uncreditable accounts (`executable` or forbidden runtime pubkeys) redirect
/// to `[global_config, treasury]` in `remaining_accounts`.
pub fn claim_xshortfall(ctx: Context<ClaimXShortfall>) -> Result<()> {
    let rent = Rent::get()?;
    let pool_ai = ctx.accounts.pool.to_account_info();
    let pool_rent_floor = rent.minimum_balance(pool_ai.data_len());
    let player_ai = ctx.accounts.player.to_account_info();
    let player_permanently_uncreditable =
        player_ai.executable || is_forbidden_payout_pubkey(&player_ai.key());
    let min_player_post_balance = if !player_permanently_uncreditable
        && player_ai.owner == &anchor_lang::system_program::ID
        && player_ai.data_is_empty()
    {
        rent.minimum_balance(0)
    } else {
        0
    };
    let plan = xchain_core::plan_claim_xshortfall(
        ctx.accounts.pool.to_core(),
        ctx.accounts.pool_shortfall.to_core(),
        ctx.accounts.match_shortfall.to_core(),
        pool_ai.lamports(),
        pool_rent_floor,
        player_ai.lamports(),
        min_player_post_balance,
    )
    .map_err(map_xchain_core_err)?;
    let dest = resolve_xshortfall_player_or_remaining_treasury(&player_ai, ctx.remaining_accounts)?;

    // Effects (CEI).
    ctx.accounts.pool.apply_core(plan.pool);
    ctx.accounts.pool_shortfall.apply_core(plan.pool_shortfall);
    ctx.accounts
        .match_shortfall
        .apply_core(plan.match_shortfall);

    // Interactions.
    match dest {
        XMatchPlayerDest::Player => transfer_lamports(&pool_ai, &player_ai, plan.paid_lamports)?,
        XMatchPlayerDest::RemainingTreasury(idx) => {
            transfer_lamports(&pool_ai, &ctx.remaining_accounts[idx], plan.paid_lamports)?;
        }
    }
    emit!(XShortfallClaimed {
        match_id: ctx.accounts.match_shortfall.match_id,
        player: ctx.accounts.match_shortfall.player,
        amount: plan.paid_lamports,
    });
    Ok(())
}

/// Reclaim `XMatchShortfall` PDA rent back to `pool.operator` once both
/// `pending_shortfall_lamports == 0` and `owed_shortfall_lamports == 0` (`CHAIN-2`).
pub fn close_xmatch_shortfall(ctx: Context<CloseXMatchShortfall>) -> Result<()> {
    let msf = &ctx.accounts.match_shortfall;
    require!(
        msf.pending_shortfall_lamports == 0 && msf.owed_shortfall_lamports == 0,
        CoordinationError::XShortfallOutstanding
    );
    close_pda(
        &ctx.accounts.match_shortfall.to_account_info(),
        &ctx.accounts.operator.to_account_info(),
    )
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

pub(crate) fn validate_set_xlock_operator(
    pool_operator: &Pubkey,
    lock_operator: &Pubkey,
) -> Result<()> {
    // Key separation (P0-06 / L-01): hot lock_operator must not equal cold pool.operator
    // and must not be a forbidden runtime/program pubkey.
    // `Pubkey::default()` is allowed to revoke hot-key delegation.
    require!(
        lock_operator != pool_operator,
        CoordinationError::XBadConfig
    );
    if *lock_operator != Pubkey::default() {
        require!(
            !is_forbidden_payout_pubkey(lock_operator),
            CoordinationError::XBadConfig
        );
    }
    Ok(())
}

/// Configure or revoke the dedicated hot `lock_operator` companion PDA for `XPayoutPool` (`P0-06`).
/// Only the cold `pool.operator` may call this. The hot `lock_operator` is authorized SOLELY
/// for `lock_xtranche` during the exclusive mirror-lock grace window — NEVER for `xpool_withdraw`.
pub fn set_xlock_operator(ctx: Context<SetXLockOperator>, lock_operator: Pubkey) -> Result<()> {
    validate_set_xlock_operator(&ctx.accounts.pool.operator, &lock_operator)?;
    let op = &mut ctx.accounts.xlock_operator;
    op.lock_operator = lock_operator;
    op.bump = ctx.bumps.xlock_operator;
    emit!(XLockOperatorUpdated {
        pool: ctx.accounts.pool.key(),
        lock_operator,
    });
    Ok(())
}

/// Returns `true` iff `cranker` is authorized for `lock_xtranche` operator mirror-lock grace:
/// either `cranker == pool_operator` (cold operator) OR a canonical, program-owned
/// `XLockOperator` companion PDA (`[b"xlock_operator", pool]`) is passed in `remaining_accounts`
/// with `lock_operator == cranker` (non-zero and distinct from `pool_operator`, `P0-06`).
pub(crate) fn is_authorized_lock_operator(
    cranker: &Pubkey,
    pool_key: &Pubkey,
    pool_operator: &Pubkey,
    remaining_accounts: &[AccountInfo],
) -> bool {
    if cranker == pool_operator {
        return true;
    }
    if remaining_accounts.is_empty() {
        return false;
    }
    let (expected_pda, _) =
        Pubkey::find_program_address(&[b"xlock_operator", pool_key.as_ref()], &crate::ID);
    for info in remaining_accounts.iter().take(MAX_XMATCH_FALLBACK_ACCOUNTS) {
        if info.key() != expected_pda || info.owner != &crate::ID {
            continue;
        }
        let Ok(data) = info.try_borrow_data() else {
            continue;
        };
        let Ok(delegate) = XLockOperator::try_deserialize(&mut &data[..]) else {
            continue;
        };
        if delegate.lock_operator != Pubkey::default()
            && delegate.lock_operator != *pool_operator
            && delegate.lock_operator == *cranker
        {
            return true;
        }
    }
    false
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

/// Validates any optional trailing `Tournament` account in `create_xmatch`'s
/// `remaining_accounts` (`HIGH-15` / `ISA-CHAIN-5` / `MEDIUM-1`), regardless of
/// whether `XPoolFundedCount` appears before or after `Tournament`.
///
/// Inspects up to `MAX_XMATCH_FALLBACK_ACCOUNTS` remaining accounts, skipping
/// Anchor's program-ID sentinel (`crate::ID`) and the canonical
/// `XPoolFundedCount` companion PDA (`[b"xpool_funded_count"]`). Every other
/// trailing account must be the canonical program-owned `Tournament` PDA for
/// `tournament_id` and must currently be active (`tournament.is_active(now)`).
pub(crate) fn validate_create_xmatch_remaining_tournament(
    remaining_accounts: &[AccountInfo],
    tournament_id: u64,
    now: i64,
) -> Result<()> {
    let (expected_funded_count, _) =
        Pubkey::find_program_address(&[b"xpool_funded_count"], &crate::ID);
    let (expected_tournament_pda, _) =
        Pubkey::find_program_address(&[b"tournament", &tournament_id.to_le_bytes()], &crate::ID);
    for t_info in remaining_accounts.iter().take(MAX_XMATCH_FALLBACK_ACCOUNTS) {
        if t_info.key() == crate::ID || t_info.key() == expected_funded_count {
            continue;
        }
        require!(t_info.owner == &crate::ID, CoordinationError::XBadConfig);
        require_keys_eq!(
            t_info.key(),
            expected_tournament_pda,
            CoordinationError::XBadConfig
        );
        let tournament = Tournament::try_deserialize(&mut &t_info.try_borrow_data()?[..])
            .map_err(|_| error!(CoordinationError::XBadConfig))?;
        require!(
            tournament.tournament_id == tournament_id,
            CoordinationError::XBadConfig
        );
        require!(
            tournament.is_active(now),
            CoordinationError::OutsideTournamentWindow
        );
    }
    Ok(())
}

pub fn create_xmatch<'info>(
    ctx: Context<'_, '_, '_, 'info, CreateXMatch<'info>>,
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

    validate_create_xmatch_remaining_tournament(ctx.remaining_accounts, args.tournament_id, now)?;

    let tracked_funded = increment_xpool_funded_count(ctx.remaining_accounts)?;

    let player_key = ctx.accounts.player.key();
    let m = &mut ctx.accounts.xmatch;
    m.match_id = match_id;
    m.tournament_id = args.tournament_id;
    m.player = player_key;
    m.session_key = args.session_key;
    m.counter_session_key = args.counter_session_key;
    m.apply_core(core_match);
    if tracked_funded {
        m.set_funded_count_tracked();
    }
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
pub fn lock_xtranche<'info>(
    ctx: Context<'_, '_, '_, 'info, LockXTranche<'info>>,
    cert: MatchLiveCertArg,
    operator_sig: [u8; 65],
) -> Result<()> {
    let now = Clock::get()?.unix_timestamp;
    require!(
        xchain_core::can_lock_xtranche(ctx.accounts.xmatch.to_core()),
        CoordinationError::XInvalidStatus
    );
    let is_operator = is_authorized_lock_operator(
        &ctx.accounts.cranker.key(),
        &ctx.accounts.pool.key(),
        &ctx.accounts.pool.operator,
        ctx.remaining_accounts,
    );
    let tranche_lamports = verify_lock_authorization(
        &ctx.accounts.xmatch,
        &cert,
        &operator_sig,
        &ctx.accounts.pool,
        solana_chain_tag(),
        now,
        is_operator,
    )?;
    let pool_core = ctx.accounts.pool.to_core();
    let pool_sf_core = ctx.accounts.pool_shortfall.to_core();
    // CHAIN-2 / EVM CHAIN-3 parity: owed player shortfalls (`total_shortfall_lamports`)
    // are strictly senior to new tranche locks.
    let avail_for_lock =
        xchain_core::available_pool_free_for_lock(pool_core, pool_sf_core, is_operator)
            .map_err(map_xchain_core_err)?;
    let virtual_pool = xchain_core::CoreXPool {
        free_lamports: avail_for_lock,
        ..pool_core
    };
    let mut plan = xchain_core::plan_lock_tranche(
        ctx.accounts.xmatch.to_core(),
        virtual_pool,
        Some(ctx.accounts.daily_window.to_core()),
        tranche_lamports,
        cert.claim_window_secs,
        cert.quote_timestamp,
        cert.quote_max_age_secs,
        now,
        is_operator,
    )
    .map_err(map_xchain_core_err)?;
    // Restore actual pool free balance (`original_free - locked_tranche`) preserving the
    // senior `total_shortfall_lamports` reserve for waiting shortfall claimants.
    plan.pool.free_lamports = pool_core
        .free_lamports
        .checked_sub(plan.xmatch.tranche_lamports)
        .ok_or(CoordinationError::ArithmeticOverflow)?;
    let live_digest = cert.digest();

    if plan.xmatch.tranche_lamports < tranche_lamports {
        let (next_pool_sf, next_match_sf, _) = xchain_core::plan_accrue_pending_shortfall(
            pool_sf_core,
            tranche_lamports,
            plan.xmatch.tranche_lamports,
        )
        .map_err(map_xchain_core_err)?;
        record_clamped_match_shortfall(
            ctx.remaining_accounts,
            &ctx.accounts.cranker.to_account_info(),
            ctx.accounts.xmatch.match_id,
            ctx.accounts.xmatch.player,
            next_match_sf,
        )?;
        ctx.accounts.pool_shortfall.apply_core(next_pool_sf);
    }

    let was_funded_tracked = ctx.accounts.xmatch.is_funded_count_tracked();
    if was_funded_tracked {
        decrement_xpool_funded_count(ctx.remaining_accounts)?;
    }

    ctx.accounts.pool.apply_core(plan.pool);
    if let Some(next_daily_window) = plan.daily_window {
        ctx.accounts.daily_window.apply_core(next_daily_window);
    }
    let m = &mut ctx.accounts.xmatch;
    m.apply_core(plan.xmatch);
    if was_funded_tracked {
        m.clear_funded_count_tracked();
    }
    m.match_live_digest = live_digest;
    if m.is_mirror_lock_clamped() {
        emit!(XMirrorLockClamped {
            match_id: m.match_id,
            signed_tranche_lamports: tranche_lamports,
            locked_tranche_lamports: m.tranche_lamports,
        });
    }
    emit!(XTrancheLocked {
        match_id: m.match_id,
        tranche_lamports: m.tranche_lamports,
    });
    Ok(())
}

/// Initializes (via rent-safe System CPI if uninitialized) or updates the canonical
/// `XMatchShortfall` companion PDA (`[b"xmatch_shortfall", match_id]`) on a clamped
/// operator mirror-lock (`CHAIN-2`).
fn record_clamped_match_shortfall<'info>(
    remaining_accounts: &[AccountInfo<'info>],
    payer: &AccountInfo<'info>,
    match_id: [u8; 32],
    player: Pubkey,
    next_match_sf: xchain_core::CoreXMatchShortfall,
) -> Result<()> {
    let (expected_msf, msf_bump) =
        Pubkey::find_program_address(&[b"xmatch_shortfall", match_id.as_ref()], &crate::ID);
    let msf_ai = remaining_accounts
        .iter()
        .take(MAX_XMATCH_FALLBACK_ACCOUNTS)
        .find(|info| info.key() == expected_msf)
        .ok_or_else(|| error!(CoordinationError::XBadConfig))?;
    require!(msf_ai.is_writable, CoordinationError::XBadConfig);

    if msf_ai.owner == &anchor_lang::system_program::ID && msf_ai.data_is_empty() {
        let sys_ai = remaining_accounts
            .iter()
            .take(MAX_XMATCH_FALLBACK_ACCOUNTS)
            .find(|info| info.key() == anchor_lang::system_program::ID)
            .ok_or_else(|| error!(CoordinationError::XBadConfig))?;
        let rent_lamports = Rent::get()?.minimum_balance(XMatchShortfall::SPACE);
        let needed = rent_lamports.saturating_sub(msf_ai.lamports());
        if needed > 0 {
            anchor_lang::system_program::transfer(
                CpiContext::new(
                    sys_ai.clone(),
                    anchor_lang::system_program::Transfer {
                        from: payer.clone(),
                        to: msf_ai.clone(),
                    },
                ),
                needed,
            )?;
        }
        let signer_seeds: &[&[&[u8]]] = &[&[b"xmatch_shortfall", match_id.as_ref(), &[msf_bump]]];
        anchor_lang::system_program::allocate(
            CpiContext::new_with_signer(
                sys_ai.clone(),
                anchor_lang::system_program::Allocate {
                    account_to_allocate: msf_ai.clone(),
                },
                signer_seeds,
            ),
            u64::try_from(XMatchShortfall::SPACE)
                .map_err(|_| error!(CoordinationError::ArithmeticOverflow))?,
        )?;
        anchor_lang::system_program::assign(
            CpiContext::new_with_signer(
                sys_ai.clone(),
                anchor_lang::system_program::Assign {
                    account_to_assign: msf_ai.clone(),
                },
                signer_seeds,
            ),
            &crate::ID,
        )?;
    } else if msf_ai.owner == &crate::ID {
        let existing = XMatchShortfall::try_deserialize(&mut &msf_ai.try_borrow_data()?[..])
            .map_err(|_| error!(CoordinationError::XBadConfig))?;
        require!(
            existing.match_id == match_id
                && existing.player == player
                && existing.pending_shortfall_lamports == 0
                && existing.owed_shortfall_lamports == 0,
            CoordinationError::XBadConfig
        );
    } else {
        return err!(CoordinationError::XBadConfig);
    }

    let state = XMatchShortfall {
        match_id,
        player,
        pending_shortfall_lamports: next_match_sf.pending_shortfall_lamports,
        owed_shortfall_lamports: next_match_sf.owed_shortfall_lamports,
        bump: msf_bump,
    };
    let mut data = msf_ai.try_borrow_mut_data()?;
    state.try_serialize(&mut &mut data[..])?;
    Ok(())
}

/// Resolves and updates `[XPoolShortfall, XMatchShortfall]` in `remaining_accounts`
/// when settling a clamped match (`xmatch.is_mirror_lock_clamped()`), promoting
/// pending shortfall into owed shortfall on `WinAll` and releasing it otherwise (`CHAIN-2`).
pub(crate) fn settle_clamped_match_shortfall(
    remaining_accounts: &[AccountInfo],
    match_id: [u8; 32],
    player: Pubkey,
    outcome: xchain_core::XOutcomeCore,
    local_is_p1: bool,
) -> Result<u64> {
    let (expected_psf, _) = Pubkey::find_program_address(&[b"xpool_shortfall"], &crate::ID);
    let (expected_msf, _) =
        Pubkey::find_program_address(&[b"xmatch_shortfall", match_id.as_ref()], &crate::ID);
    let psf_ai = remaining_accounts
        .iter()
        .take(MAX_XMATCH_FALLBACK_ACCOUNTS)
        .find(|info| info.key() == expected_psf && info.owner == &crate::ID && info.is_writable)
        .ok_or_else(|| error!(CoordinationError::XBadConfig))?;
    let msf_ai = remaining_accounts
        .iter()
        .take(MAX_XMATCH_FALLBACK_ACCOUNTS)
        .find(|info| info.key() == expected_msf && info.owner == &crate::ID && info.is_writable)
        .ok_or_else(|| error!(CoordinationError::XBadConfig))?;

    let mut psf = XPoolShortfall::try_deserialize(&mut &psf_ai.try_borrow_data()?[..])
        .map_err(|_| error!(CoordinationError::XBadConfig))?;
    let mut msf = XMatchShortfall::try_deserialize(&mut &msf_ai.try_borrow_data()?[..])
        .map_err(|_| error!(CoordinationError::XBadConfig))?;
    require!(
        msf.match_id == match_id && msf.player == player,
        CoordinationError::XCertMismatch
    );

    let (next_psf, next_msf, newly_owed) =
        xchain_core::plan_settle_shortfall(psf.to_core(), msf.to_core(), outcome, local_is_p1)
            .map_err(map_xchain_core_err)?;
    psf.apply_core(next_psf);
    msf.apply_core(next_msf);

    {
        let mut psf_data = psf_ai.try_borrow_mut_data()?;
        psf.try_serialize(&mut &mut psf_data[..])?;
    }
    {
        let mut msf_data = msf_ai.try_borrow_mut_data()?;
        msf.try_serialize(&mut &mut msf_data[..])?;
    }
    Ok(newly_owed)
}

/// Clears a clamped match's pending shortfall on `refund_xmatch_timeout` (`CHAIN-2`).
pub(crate) fn clear_clamped_match_shortfall(
    remaining_accounts: &[AccountInfo],
    match_id: [u8; 32],
    player: Pubkey,
) -> Result<()> {
    let (expected_psf, _) = Pubkey::find_program_address(&[b"xpool_shortfall"], &crate::ID);
    let (expected_msf, _) =
        Pubkey::find_program_address(&[b"xmatch_shortfall", match_id.as_ref()], &crate::ID);
    let psf_ai = remaining_accounts
        .iter()
        .take(MAX_XMATCH_FALLBACK_ACCOUNTS)
        .find(|info| info.key() == expected_psf && info.owner == &crate::ID && info.is_writable)
        .ok_or_else(|| error!(CoordinationError::XBadConfig))?;
    let msf_ai = remaining_accounts
        .iter()
        .take(MAX_XMATCH_FALLBACK_ACCOUNTS)
        .find(|info| info.key() == expected_msf && info.owner == &crate::ID && info.is_writable)
        .ok_or_else(|| error!(CoordinationError::XBadConfig))?;

    let mut psf = XPoolShortfall::try_deserialize(&mut &psf_ai.try_borrow_data()?[..])
        .map_err(|_| error!(CoordinationError::XBadConfig))?;
    let mut msf = XMatchShortfall::try_deserialize(&mut &msf_ai.try_borrow_data()?[..])
        .map_err(|_| error!(CoordinationError::XBadConfig))?;
    require!(
        msf.match_id == match_id && msf.player == player,
        CoordinationError::XCertMismatch
    );

    let (next_psf, next_msf) =
        xchain_core::plan_clear_pending_shortfall(psf.to_core(), msf.to_core());
    psf.apply_core(next_psf);
    msf.apply_core(next_msf);

    {
        let mut psf_data = psf_ai.try_borrow_mut_data()?;
        psf.try_serialize(&mut &mut psf_data[..])?;
    }
    {
        let mut msf_data = msf_ai.try_borrow_mut_data()?;
        msf.try_serialize(&mut &mut msf_data[..])?;
    }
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
    let min_window = pool
        .skew_margin_secs
        .checked_mul(2)
        .ok_or(CoordinationError::ArithmeticOverflow)?;
    require!(
        cert.claim_window_secs > min_window && cert.claim_window_secs <= pool.max_claim_window_secs,
        CoordinationError::XBadConfig
    );
    if is_operator {
        // W2-CRIT-1 split lock window (Bug #2 fix): operator/watchtower gets an
        // exclusive mirror-lock grace window `(fund_deadline - W, fund_deadline]`
        // (`W = cert.claim_window_secs > 2*skew`), bypassing `quote_valid_until`
        // and the `W` player buffer.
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
        let lock_window_limit = now
            .checked_add(i64::from(cert.claim_window_secs))
            .ok_or(CoordinationError::ArithmeticOverflow)?;
        require!(
            m.fund_deadline >= 0
                && now <= m.fund_deadline
                && lock_window_limit <= m.fund_deadline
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
    // - Non-`LoseAll` OutcomeCerts are gated to `now <= effective_rebuttal_close_deadline(m)`
    //   (with non-terminal `Claiming(WinAll) -> Claiming(!WinAll)` downgrade allowed past it).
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
    // CHAIN-1 / N2 / Conjecture-1 Bug #1 + Attack 1C' fix:
    // - Terminal non-`LoseAll` settlement (`WinAll`, `KeepStake`, `HalfBack`,
    //   `ForfeitToTreasury`) closes at `effective_rebuttal_close_deadline(m)`
    //   (`min(effective_dispute_close_deadline - W, D + 6*W)`).
    // - Past `effective_rebuttal_close_deadline(m)`, a verified 3-of-3 non-`WinAll`,
    //   non-`LoseAll` `OutcomeCert` may STILL non-terminally downgrade an active
    //   `Claiming(WinAll)` leg (including `counter_equivocated` `best_step == 255`)
    //   to `Claiming(!WinAll)` via `plan_downgrade_xclaim_with_cert` without moving
    //   funds or closing `prove_local_equivocation`.
    // - Local `LoseAll` (100% pool reimbursement) remains allowed terminally past `D + 6*W`.
    let past_rebuttal = if !xchain_core::is_xleg_lose_all(outcome_core, local_is_p1) {
        let settle_end =
            xchain_core::effective_rebuttal_close_deadline(ctx.accounts.xmatch.to_core())
                .map_err(map_xchain_core_err)?;
        now > settle_end
    } else {
        false
    };
    let pending_downgrade = if past_rebuttal {
        Some(
            xchain_core::plan_downgrade_xclaim_with_cert(
                ctx.accounts.xmatch.to_core(),
                outcome.outcome_kind,
                outcome.step_count,
            )
            .map_err(map_xchain_core_err)?,
        )
    } else {
        None
    };
    let live_digest = verify_settle_match_live_and_outcome(
        &ctx.accounts.xmatch,
        cert_no_a,
        &outcome,
        &live_sigs,
        &oc_sigs,
        &ctx.accounts.pool,
    )?;

    if let Some(downgraded) = pending_downgrade {
        ctx.accounts.player_profile.init_if_new(
            ctx.accounts.xmatch.player,
            ctx.accounts.xmatch.tournament_id,
            ctx.bumps.player_profile,
        );
        let m = &mut ctx.accounts.xmatch;
        m.apply_core(downgraded);
        m.match_live_digest = live_digest;
        emit!(XClaimSuperseded {
            match_id: m.match_id,
            step_count: m.best_step_count,
            claimed_outcome: m.best_outcome_kind,
        });
        return Ok(());
    }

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

    // CHAIN-2: For clamped mirror-locks, atomically release pending shortfall and
    // promote it to owed shortfall on `WinAll` before moving lamports (CEI).
    let newly_owed_shortfall = if ctx.accounts.xmatch.is_mirror_lock_clamped() {
        settle_clamped_match_shortfall(
            ctx.remaining_accounts,
            ctx.accounts.xmatch.match_id,
            ctx.accounts.xmatch.player,
            plan.outcome,
            local_is_p1,
        )?
    } else {
        0
    };

    // Effects.
    ctx.accounts.xmatch.apply_core(plan.xmatch);
    ctx.accounts.xmatch.match_live_digest = live_digest;
    ctx.accounts.pool.apply_core(plan.pool);
    ctx.accounts.player_profile.init_if_new(
        ctx.accounts.xmatch.player,
        ctx.accounts.xmatch.tournament_id,
        ctx.bumps.player_profile,
    );
    if newly_owed_shortfall > 0 {
        emit!(XShortfallRecorded {
            match_id: ctx.accounts.xmatch.match_id,
            player: ctx.accounts.xmatch.player,
            shortfall_lamports: newly_owed_shortfall,
        });
    }

    // Interactions.
    apply_settlement_transfers(
        plan,
        &ctx.accounts.xmatch,
        &pool_ai,
        &xmatch_ai,
        &mut ctx.accounts.tournament,
        &mut ctx.accounts.player_profile,
        &ctx.accounts.treasury.to_account_info(),
        &ctx.accounts.player.to_account_info(),
        rent.minimum_balance(0),
    )
}

/// Verifies match-live and outcome signatures for `settle_xmatch`.
///
/// When `m.is_mirror_lock_clamped()` is set (`F-P0-02`), `m.tranche_lamports`
/// was clamped to `pool.free_lamports` at mirror-lock time while the full
/// operator-signed cert digest was pinned verbatim in `m.match_live_digest`.
/// Verifying `live_sigs` and `oc_sigs` directly against `m.match_live_digest`
/// and the on-chain pinned session keys preserves full 3-of-3 authentication
/// without failing leg-A tranche reconstruction.
fn verify_settle_match_live_and_outcome(
    m: &XChainMatch,
    cert_no_a: MatchLiveCertNoA,
    outcome: &OutcomeCertArg,
    live_sigs: &[[u8; 65]; 3],
    oc_sigs: &[[u8; 65]; 3],
    pool: &XPayoutPool,
) -> Result<[u8; 32]> {
    let live_digest = if m.is_mirror_lock_clamped() {
        let digest = m.match_live_digest;
        require!(
            digest != [0u8; 32]
                && outcome.match_live_digest == digest
                && outcome.match_id == m.match_id,
            CoordinationError::XCertMismatch
        );
        require_signer(&digest, &live_sigs[0], &m.session_key)?;
        require_signer(&digest, &live_sigs[1], &m.counter_session_key)?;
        require_signer(&digest, &live_sigs[2], &pool.operator_signer)?;
        digest
    } else {
        // Reconstruct leg A from authoritative on-chain state (saves 148 bytes
        // and removes the leg-A tamper surface entirely).
        let cert = cert_no_a.with_leg_a(rebuild_leg_a(m, solana_chain_tag()));
        let digest = verify_match_live(m, &cert, live_sigs, pool, solana_chain_tag())?;
        require!(
            digest == m.match_live_digest
                && outcome.match_live_digest == digest
                && outcome.match_id == cert.match_id,
            CoordinationError::XCertMismatch
        );
        digest
    };
    let oc_digest = outcome.digest();
    require_signer(&oc_digest, &oc_sigs[0], &m.session_key)?;
    require_signer(&oc_digest, &oc_sigs[1], &m.counter_session_key)?;
    require_signer(&oc_digest, &oc_sigs[2], &pool.operator_signer)?;
    Ok(live_digest)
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
/// (`!m.counter_equivocated`) up to `effective_dispute_close_deadline(m)`
/// (`min(m.claim_window_end - W, match_deadline + 7 * claim_window_secs)`, N2).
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
    // `lock_xtranche` and enforce the per-match effective dispute-close deadline
    // (`min(m.claim_window_end - W, D + 7 * W)`, NEW-CRIT-01 / F-01 / F-03 / N2).
    require!(
        m.match_live_digest == live_digest,
        CoordinationError::XCertMismatch
    );
    let dispute_end =
        xchain_core::effective_dispute_close_deadline(m.to_core()).map_err(map_xchain_core_err)?;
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

    let newly_owed_shortfall = if ctx.accounts.xmatch.is_mirror_lock_clamped() {
        settle_clamped_match_shortfall(
            ctx.remaining_accounts,
            ctx.accounts.xmatch.match_id,
            ctx.accounts.xmatch.player,
            plan.outcome,
            ctx.accounts.xmatch.is_p1(),
        )?
    } else {
        0
    };

    // Effects.
    ctx.accounts.xmatch.apply_core(plan.xmatch);
    ctx.accounts.pool.apply_core(plan.pool);
    ctx.accounts.player_profile.init_if_new(
        ctx.accounts.xmatch.player,
        ctx.accounts.xmatch.tournament_id,
        ctx.bumps.player_profile,
    );
    if newly_owed_shortfall > 0 {
        emit!(XShortfallRecorded {
            match_id: ctx.accounts.xmatch.match_id,
            player: ctx.accounts.xmatch.player,
            shortfall_lamports: newly_owed_shortfall,
        });
    }

    // Interactions.
    apply_settlement_transfers(
        plan,
        &ctx.accounts.xmatch,
        &pool_ai,
        &xmatch_ai,
        &mut ctx.accounts.tournament,
        &mut ctx.accounts.player_profile,
        &ctx.accounts.treasury.to_account_info(),
        &ctx.accounts.player.to_account_info(),
        rent.minimum_balance(0),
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

/// Destination selector for `refund_xmatch_*` / `close_xmatch` where `treasury`
/// is only passed in `remaining_accounts` when `player` is executable/uncreditable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum XMatchPlayerDest {
    Player,
    RemainingTreasury(usize),
}

/// Resolves whether `amount` lamports go to `player` directly or to a verified
/// `[global_config, treasury]` pair in `remaining_accounts` when `player` is
/// executable or otherwise intrinsically uncreditable (`F-P0-03` / `PROTO-P0-01`).
pub(crate) fn resolve_xmatch_player_or_remaining_treasury(
    player: &AccountInfo,
    remaining_accounts: &[AccountInfo],
    amount: u64,
    zero_byte_rent_floor: u64,
) -> Result<XMatchPlayerDest> {
    if !is_intrinsically_uncreditable(player, amount, zero_byte_rent_floor) {
        require!(player.is_writable, CoordinationError::InvalidGameState);
        return Ok(XMatchPlayerDest::Player);
    }
    require!(
        remaining_accounts.len() >= 2 && remaining_accounts.len() <= MAX_XMATCH_FALLBACK_ACCOUNTS,
        CoordinationError::InvalidTreasury
    );
    let (expected_global, _) = Pubkey::find_program_address(&[b"global_config"], &crate::ID);
    let global_info = remaining_accounts
        .iter()
        .take(MAX_XMATCH_FALLBACK_ACCOUNTS)
        .find(|info| info.owner == &crate::ID && info.key() == expected_global)
        .ok_or_else(|| error!(CoordinationError::InvalidTreasury))?;
    let global = GlobalConfig::try_deserialize(&mut &global_info.try_borrow_data()?[..])
        .map_err(|_| error!(CoordinationError::InvalidTreasury))?;
    let (treasury_idx, _) = remaining_accounts
        .iter()
        .take(MAX_XMATCH_FALLBACK_ACCOUNTS)
        .enumerate()
        .find(|(_, info)| info.key() == global.treasury && info.is_writable && !info.executable)
        .ok_or_else(|| error!(CoordinationError::InvalidTreasury))?;
    Ok(XMatchPlayerDest::RemainingTreasury(treasury_idx))
}

/// Destination selector exclusively for `claim_xshortfall`: redirects to verified
/// `[global_config, treasury]` ONLY when `player` is permanently uncreditable
/// (`executable` or forbidden runtime pubkey), NEVER for a normal System EOA
/// whose post-credit balance would be sub-rent (sub-rent partial claims are
/// already rejected upstream in `plan_claim_xshortfall`).
pub(crate) fn resolve_xshortfall_player_or_remaining_treasury(
    player: &AccountInfo,
    remaining_accounts: &[AccountInfo],
) -> Result<XMatchPlayerDest> {
    if !player.executable && !is_forbidden_payout_pubkey(&player.key()) {
        require!(player.is_writable, CoordinationError::InvalidGameState);
        return Ok(XMatchPlayerDest::Player);
    }
    require!(
        remaining_accounts.len() >= 2 && remaining_accounts.len() <= MAX_XMATCH_FALLBACK_ACCOUNTS,
        CoordinationError::InvalidTreasury
    );
    let (expected_global, _) = Pubkey::find_program_address(&[b"global_config"], &crate::ID);
    let global_info = remaining_accounts
        .iter()
        .take(MAX_XMATCH_FALLBACK_ACCOUNTS)
        .find(|info| info.owner == &crate::ID && info.key() == expected_global)
        .ok_or_else(|| error!(CoordinationError::InvalidTreasury))?;
    let global = GlobalConfig::try_deserialize(&mut &global_info.try_borrow_data()?[..])
        .map_err(|_| error!(CoordinationError::InvalidTreasury))?;
    let (treasury_idx, _) = remaining_accounts
        .iter()
        .take(MAX_XMATCH_FALLBACK_ACCOUNTS)
        .enumerate()
        .find(|(_, info)| info.key() == global.treasury && info.is_writable && !info.executable)
        .ok_or_else(|| error!(CoordinationError::InvalidTreasury))?;
    Ok(XMatchPlayerDest::RemainingTreasury(treasury_idx))
}

pub fn refund_xmatch_nocert(ctx: Context<RefundXMatch>) -> Result<()> {
    let now = Clock::get()?.unix_timestamp;
    let rent = Rent::get()?;
    let xmatch_ai = ctx.accounts.xmatch.to_account_info();
    let xmatch_rent_floor = rent.minimum_balance(xmatch_ai.data_len());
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
    let player_ai = ctx.accounts.player.to_account_info();
    let dest = resolve_xmatch_player_or_remaining_treasury(
        &player_ai,
        ctx.remaining_accounts,
        plan.to_player,
        rent.minimum_balance(0),
    )?;
    let was_funded_tracked = ctx.accounts.xmatch.is_funded_count_tracked();
    if was_funded_tracked {
        decrement_xpool_funded_count(ctx.remaining_accounts)?;
    }
    if ctx.accounts.xmatch.is_mirror_lock_clamped() {
        clear_clamped_match_shortfall(
            ctx.remaining_accounts,
            ctx.accounts.xmatch.match_id,
            ctx.accounts.xmatch.player,
        )?;
    }
    ctx.accounts.xmatch.apply_core(plan.xmatch);
    if was_funded_tracked {
        ctx.accounts.xmatch.clear_funded_count_tracked();
    }
    match dest {
        XMatchPlayerDest::Player => transfer_lamports(&xmatch_ai, &player_ai, plan.to_player)?,
        XMatchPlayerDest::RemainingTreasury(idx) => {
            transfer_lamports(&xmatch_ai, &ctx.remaining_accounts[idx], plan.to_player)?;
        }
    }
    emit!(XMatchRefunded {
        match_id: ctx.accounts.xmatch.match_id,
        to_player: plan.to_player,
    });
    Ok(())
}

/// Unified 8-window settlement-open multiplier (`D + 8 * W`):
/// steps `0..=4` close at `D + (k + 1) * W` (`D + W .. D + 5 * W`),
/// late-mirror opens & rebuttals close at `D + 6 * W`,
/// `WinAll -> non-WinAll` downgrades & counter-equivocation close at `D + 7 * W`,
/// and un-equivocated `settle_xclaim` opens strictly after `D + 8 * W`.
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
    let player_ai = ctx.accounts.player.to_account_info();
    let dest = resolve_xmatch_player_or_remaining_treasury(
        &player_ai,
        ctx.remaining_accounts,
        plan.to_player,
        rent.minimum_balance(0),
    )?;
    if ctx.accounts.xmatch.is_mirror_lock_clamped() {
        clear_clamped_match_shortfall(
            ctx.remaining_accounts,
            ctx.accounts.xmatch.match_id,
            ctx.accounts.xmatch.player,
        )?;
    }
    ctx.accounts.xmatch.apply_core(plan.xmatch);
    ctx.accounts.pool.apply_core(plan.pool);
    match dest {
        XMatchPlayerDest::Player => transfer_lamports(&xmatch_ai, &player_ai, plan.to_player)?,
        XMatchPlayerDest::RemainingTreasury(idx) => {
            transfer_lamports(&xmatch_ai, &ctx.remaining_accounts[idx], plan.to_player)?;
        }
    }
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
    let tranche_ok = if m.is_mirror_lock_clamped() {
        leg.tranche >= u128::from(m.tranche_lamports)
    } else {
        leg.tranche == u128::from(m.tranche_lamports)
    };
    require!(
        cert.match_id == m.match_id
            && cert.tournament_id == m.tournament_id
            && cert.a_is_p1 <= 1
            && leg.chain_tag == chain_tag
            && leg.contract == program_id
            && leg.player == m.player.to_bytes()
            && leg.session_key == m.session_key
            && cert.leg_b.session_key == m.counter_session_key
            && leg.stake == u128::from(m.stake_lamports)
            && tranche_ok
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
///
/// Executable/uncreditable `player` payouts redirect to `treasury`, and 0-lamport
/// `LoseAll` payouts skip `player` completely so an executable loser can never
/// freeze `XPayoutPool` reimbursement (`F-P0-03` / `PROTO-P0-01`).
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
    zero_byte_rent_floor: u64,
) -> Result<()> {
    let total_to_player = plan
        .tranche_consumed
        .checked_add(plan.from_match_to_player)
        .ok_or(CoordinationError::ArithmeticOverflow)?;
    if total_to_player > 0 {
        let player_dest = match resolve_credit_destination(
            player,
            treasury,
            total_to_player,
            zero_byte_rent_floor,
        )? {
            CreditDestination::Primary => player,
            CreditDestination::TreasuryFallback => treasury,
        };
        if plan.tranche_consumed > 0 {
            transfer_lamports(pool_ai, player_dest, plan.tranche_consumed)?;
        }
        if plan.from_match_to_player > 0 {
            transfer_lamports(xmatch_ai, player_dest, plan.from_match_to_player)?;
        }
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
    /// Gated to `pool.operator` (EVM `depositPool` P1-06 parity) so an attacker
    /// cannot permissionlessly inject sub-rent dust into `free_lamports`.
    #[account(
        mut,
        seeds = [b"xpool"],
        bump = pool.bump,
        constraint = pool.operator == funder.key() @ CoordinationError::XBadConfig,
    )]
    pub pool: Account<'info, XPayoutPool>,
    #[account(mut)]
    pub funder: Signer<'info>,
    pub system_program: Program<'info, System>,
}

#[derive(Accounts)]
pub struct UpdateXPoolConfig<'info> {
    #[account(mut, seeds = [b"xpool"], bump = pool.bump)]
    pub pool: Account<'info, XPayoutPool>,
    #[account(
        seeds = [b"global_config"],
        bump = global_config.bump,
        constraint = global_config.authority == authority.key() @ CoordinationError::NotAuthority,
    )]
    pub global_config: Account<'info, GlobalConfig>,
    pub authority: Signer<'info>,
    /// Trailing companion PDA required to enforce quiescence (`total_pending_shortfall_lamports == 0`)
    /// before rotating `operator_signer` or lowering `max_tranche_lamports` (`CHAIN-6`).
    #[account(
        seeds = [b"xpool_shortfall"],
        bump = pool_shortfall.bump,
    )]
    pub pool_shortfall: Account<'info, XPoolShortfall>,
}

#[derive(Accounts)]
pub struct InitXPoolShortfall<'info> {
    #[account(seeds = [b"xpool"], bump = pool.bump)]
    pub pool: Account<'info, XPayoutPool>,
    #[account(
        init,
        payer = authority,
        space = XPoolShortfall::SPACE,
        seeds = [b"xpool_shortfall"],
        bump,
    )]
    pub pool_shortfall: Account<'info, XPoolShortfall>,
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
pub struct InitXPoolFundedCount<'info> {
    #[account(seeds = [b"xpool"], bump = pool.bump)]
    pub pool: Account<'info, XPayoutPool>,
    #[account(
        init,
        payer = authority,
        space = XPoolFundedCount::SPACE,
        seeds = [b"xpool_funded_count"],
        bump,
    )]
    pub pool_funded_count: Account<'info, XPoolFundedCount>,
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
pub struct InitXMatchShortfall<'info> {
    #[account(
        seeds = [b"xmatch", xmatch.match_id.as_ref()],
        bump = xmatch.bump,
        constraint = xmatch.status == XChainStatus::Funded
            || (xmatch.is_mirror_lock_clamped()
                && matches!(xmatch.status, XChainStatus::Locked | XChainStatus::Claiming))
            @ CoordinationError::XInvalidStatus,
    )]
    pub xmatch: Account<'info, XChainMatch>,
    #[account(
        init,
        payer = payer,
        space = XMatchShortfall::SPACE,
        seeds = [b"xmatch_shortfall", xmatch.match_id.as_ref()],
        bump,
    )]
    pub match_shortfall: Account<'info, XMatchShortfall>,
    #[account(mut)]
    pub payer: Signer<'info>,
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
    /// Trailing companion PDA (preserves indices 0..1 for zero-downtime upgrade safety).
    #[account(
        seeds = [b"xpool_shortfall"],
        bump = pool_shortfall.bump,
    )]
    pub pool_shortfall: Account<'info, XPoolShortfall>,
}

#[derive(Accounts)]
pub struct ClaimXShortfall<'info> {
    #[account(mut, seeds = [b"xpool"], bump = pool.bump)]
    pub pool: Account<'info, XPayoutPool>,
    #[account(
        mut,
        seeds = [b"xpool_shortfall"],
        bump = pool_shortfall.bump,
    )]
    pub pool_shortfall: Account<'info, XPoolShortfall>,
    #[account(
        mut,
        seeds = [b"xmatch_shortfall", match_shortfall.match_id.as_ref()],
        bump = match_shortfall.bump,
    )]
    pub match_shortfall: Account<'info, XMatchShortfall>,
    /// CHECK: Validated against `match_shortfall.player`. Emits `writable: true`
    /// in the IDL while omitting `ConstraintMut` in sBPF so an executable player
    /// can route shortfall reimbursement to `[global_config, treasury]` (`CHAIN-2`).
    #[cfg_attr(
        feature = "idl-build",
        account(mut, constraint = player.key() == match_shortfall.player @ CoordinationError::XCertMismatch)
    )]
    #[cfg_attr(
        not(feature = "idl-build"),
        account(constraint = player.key() == match_shortfall.player @ CoordinationError::XCertMismatch)
    )]
    pub player: UncheckedAccount<'info>,
}

#[derive(Accounts)]
pub struct CloseXMatchShortfall<'info> {
    #[account(
        mut,
        seeds = [b"xmatch_shortfall", match_shortfall.match_id.as_ref()],
        bump = match_shortfall.bump,
    )]
    pub match_shortfall: Account<'info, XMatchShortfall>,
    #[account(seeds = [b"xpool"], bump = pool.bump)]
    pub pool: Account<'info, XPayoutPool>,
    /// CHECK: Rent recipient validated against `pool.operator`.
    #[account(mut, constraint = operator.key() == pool.operator @ CoordinationError::XBadConfig)]
    pub operator: UncheckedAccount<'info>,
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
pub struct SetXLockOperator<'info> {
    #[account(
        seeds = [b"xpool"],
        bump = pool.bump,
        constraint = pool.operator == operator.key() @ CoordinationError::XBadConfig,
    )]
    pub pool: Account<'info, XPayoutPool>,
    #[account(
        init_if_needed,
        payer = operator,
        space = XLockOperator::SPACE,
        seeds = [b"xlock_operator", pool.key().as_ref()],
        bump,
    )]
    pub xlock_operator: Account<'info, XLockOperator>,
    #[account(mut)]
    pub operator: Signer<'info>,
    pub system_program: Program<'info, System>,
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
    /// cert, not this account. Writable so a clamped operator mirror-lock can
    /// initialize `XMatchShortfall` via System CPI if not pre-created.
    #[account(mut)]
    pub cranker: Signer<'info>,
    /// Trailing companion PDA (preserves indices 0..3 for zero-downtime upgrade safety).
    #[account(
        mut,
        seeds = [b"xpool_shortfall"],
        bump = pool_shortfall.bump,
    )]
    pub pool_shortfall: Account<'info, XPoolShortfall>,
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
    pub treasury: UncheckedAccount<'info>,
    /// CHECK: validated to equal the recorded match player below. Emits
    /// `writable: true` in the IDL while omitting `ConstraintMut` in the
    /// compiled sBPF runtime so an executable loser demoted by Agave cannot
    /// freeze `XPayoutPool` reimbursement or `pool.locked_lamports`
    /// (`F-P0-03` / `PROTO-P0-01`).
    #[cfg_attr(
        feature = "idl-build",
        account(mut, constraint = player.key() == xmatch.player @ CoordinationError::XCertMismatch)
    )]
    #[cfg_attr(
        not(feature = "idl-build"),
        account(constraint = player.key() == xmatch.player @ CoordinationError::XCertMismatch)
    )]
    pub player: UncheckedAccount<'info>,
    /// Pays profile rent if the cross-chain player has none yet for this
    /// tournament. Settle stays permissionless — anyone can crank.
    #[account(mut)]
    pub cranker: Signer<'info>,
    pub system_program: Program<'info, System>,
}

/// Terminal match whose stake/tranche have been distributed: reclaim rent.
/// Permissionless; rent returns to the recorded player (or treasury fallback
/// via `[global_config, treasury]` in `remaining_accounts` if player is
/// executable/uncreditable, `F-P0-03`).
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
    let zero_byte_rent_floor = Rent::get()?.minimum_balance(0);
    let xmatch_ai = ctx.accounts.xmatch.to_account_info();
    let player_ai = ctx.accounts.player.to_account_info();
    let dest = resolve_xmatch_player_or_remaining_treasury(
        &player_ai,
        ctx.remaining_accounts,
        xmatch_ai.lamports(),
        zero_byte_rent_floor,
    )?;
    match dest {
        XMatchPlayerDest::Player => close_pda(&xmatch_ai, &player_ai)?,
        XMatchPlayerDest::RemainingTreasury(idx) => {
            close_pda(&xmatch_ai, &ctx.remaining_accounts[idx])?;
        }
    }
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
    pub treasury: UncheckedAccount<'info>,
    /// CHECK: validated to equal the recorded match player below. Emits
    /// `writable: true` in the IDL while omitting `ConstraintMut` in the
    /// compiled sBPF runtime so an executable player demoted by Agave cannot
    /// freeze `XPayoutPool` (`F-P0-03`).
    #[cfg_attr(
        feature = "idl-build",
        account(mut, constraint = player.key() == xmatch.player @ CoordinationError::XCertMismatch)
    )]
    #[cfg_attr(
        not(feature = "idl-build"),
        account(constraint = player.key() == xmatch.player @ CoordinationError::XCertMismatch)
    )]
    pub player: UncheckedAccount<'info>,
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
    /// CHECK: validated to equal the recorded match player. Emits
    /// `writable: true` in the IDL while omitting `ConstraintMut` in the
    /// compiled sBPF runtime so an executable player cannot block
    /// refund/fallback (`F-P0-03`).
    #[cfg_attr(
        feature = "idl-build",
        account(mut, constraint = player.key() == xmatch.player @ CoordinationError::XCertMismatch)
    )]
    #[cfg_attr(
        not(feature = "idl-build"),
        account(constraint = player.key() == xmatch.player @ CoordinationError::XCertMismatch)
    )]
    pub player: UncheckedAccount<'info>,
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
    /// CHECK: validated to equal the recorded match player. Emits
    /// `writable: true` in the IDL while omitting `ConstraintMut` in the
    /// compiled sBPF runtime so an executable player cannot freeze
    /// `pool.locked_lamports` (`F-P0-03`).
    #[cfg_attr(
        feature = "idl-build",
        account(mut, constraint = player.key() == xmatch.player @ CoordinationError::XCertMismatch)
    )]
    #[cfg_attr(
        not(feature = "idl-build"),
        account(constraint = player.key() == xmatch.player @ CoordinationError::XCertMismatch)
    )]
    pub player: UncheckedAccount<'info>,
}

#[derive(Accounts)]
pub struct CloseXMatch<'info> {
    #[account(
        mut,
        seeds = [b"xmatch", xmatch.match_id.as_ref()],
        bump = xmatch.bump,
    )]
    pub xmatch: Account<'info, XChainMatch>,
    /// CHECK: rent recipient, validated to equal the recorded match player.
    /// Emits `writable: true` in the IDL while omitting `ConstraintMut` in the
    /// compiled sBPF runtime so an executable player cannot brick rent recovery (`F-P0-03`).
    #[cfg_attr(
        feature = "idl-build",
        account(mut, constraint = player.key() == xmatch.player @ CoordinationError::XCertMismatch)
    )]
    #[cfg_attr(
        not(feature = "idl-build"),
        account(constraint = player.key() == xmatch.player @ CoordinationError::XCertMismatch)
    )]
    pub player: UncheckedAccount<'info>,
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
            // Fixed global settlement-open boundary: D + 8*W = 2_000 + 8*3_600 = 30_800.
            claim_window_end: 30_800,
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
            xchain_core::late_mirror_rebuttal_deadline(d, w).unwrap(),
            d.saturating_add(6i64.saturating_mul(i64::from(w)))
        );
        assert_eq!(
            xchain_core::dispute_close_deadline(d, w).unwrap(),
            d.saturating_add(7i64.saturating_mul(i64::from(w)))
        );
        assert_eq!(
            xchain_core::claim_window_end(d, w, w).unwrap(),
            d.saturating_add(8i64.saturating_mul(i64::from(w)))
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

        // Untouched Locked Leg B has the identical fixed global claim_window_end = D + 8*W,
        // and its refund_xmatch_timeout backstop opens strictly AFTER D + 8*max_W + 2*S (SF1).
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

        // Conjecture-1 Bug #2 fix: invalid claim_window_secs (<= 2*skew or > max_claim_window)
        // rejected with XBadConfig BEFORE checking lock deadline / exclusive mirror window.
        let mut bad_cw = base_cert.clone();
        bad_cw.claim_window_secs = 1_800; // <= 2*900
        assert_eq!(
            verify_lock_authorization(&m, &bad_cw, &zero_sig, &pool, chain_tag, 5_000, false)
                .unwrap_err(),
            CoordinationError::XBadConfig.into()
        );
        bad_cw.claim_window_secs = 3_601; // > max_claim_window_secs
        assert_eq!(
            verify_lock_authorization(&m, &bad_cw, &zero_sig, &pool, chain_tag, 5_000, true)
                .unwrap_err(),
            CoordinationError::XBadConfig.into()
        );

        // CRIT-2 / Conjecture-1 Bug #2: non-operator lock attempt with now + W > fund_deadline
        // (6401 + 3600 > 10000, and old F - 2*S = 8200) rejected.
        let mut late_lock = base_cert.clone();
        late_lock.quote_timestamp = 6_401;
        late_lock.quote_max_age_secs = 60;
        assert_eq!(
            verify_lock_authorization(&m, &late_lock, &zero_sig, &pool, chain_tag, 6_401, false)
                .unwrap_err(),
            CoordinationError::XDeadlinePassed.into()
        );
        late_lock.quote_timestamp = 8_200;
        assert_eq!(
            verify_lock_authorization(&m, &late_lock, &zero_sig, &pool, chain_tag, 8_200, false)
                .unwrap_err(),
            CoordinationError::XDeadlinePassed.into()
        );
        // Exact boundary now + W == fund_deadline (6400 + 3600 == 10000) reaches signature recovery.
        late_lock.quote_timestamp = 6_400;
        assert_eq!(
            verify_lock_authorization(&m, &late_lock, &zero_sig, &pool, chain_tag, 6_400, false)
                .unwrap_err(),
            CoordinationError::InvalidGameState.into()
        );

        // W2-CRIT-1 / Bug #2: operator bypasses quote_valid_until and W buffer inside (6400, 10000],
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

    fn dummy_pool() -> XPayoutPool {
        XPayoutPool {
            operator: Pubkey::default(),
            operator_signer: [0x55; 20],
            free_lamports: 500_000_000,
            locked_lamports: 0,
            max_tranche_lamports: 100_000_000,
            max_claim_window_secs: 3_600,
            skew_margin_secs: 900,
            bump: 255,
        }
    }

    #[test]
    fn f_p0_02_verify_match_live_allows_clamped_mirror_lock_and_rejects_unclamped_mismatch() {
        let chain_tag = solana_chain_tag();
        let pool = dummy_pool();
        let mut m = dummy_xmatch();
        m.status = XChainStatus::Locked;
        m.stake_lamports = 20_000_000;
        m.tranche_lamports = 15_000_000; // clamped below cert's 40_000_000
        m.match_deadline = 20_000;
        m.locked_at = 5_000;

        let cert = MatchLiveCertArg {
            match_id: m.match_id,
            tournament_id: m.tournament_id,
            matchup_commitment: [0u8; 32],
            leg_a: CertLegArg {
                chain_tag,
                contract: crate::ID.to_bytes(),
                player: m.player.to_bytes(),
                session_key: m.session_key,
                stake: u128::from(m.stake_lamports),
                tranche: 40_000_000,
            },
            leg_b: CertLegArg {
                chain_tag: [0xbb; 32],
                contract: [0xcc; 32],
                player: [0xdd; 32],
                session_key: m.counter_session_key,
                stake: u128::from(m.stake_lamports),
                tranche: 40_000_000,
            },
            quote_timestamp: 5_000,
            quote_max_age_secs: 600,
            match_deadline: 20_000,
            claim_window_secs: 3_600,
            a_is_p1: 1,
        };
        let zero_sigs = [[0u8; 65]; 3];

        // Without MIRROR_LOCK_CLAMPED_FLAG, leg.tranche != m.tranche_lamports rejects XCertMismatch.
        assert_eq!(
            verify_match_live(&m, &cert, &zero_sigs, &pool, chain_tag).unwrap_err(),
            CoordinationError::XCertMismatch.into()
        );

        // With MIRROR_LOCK_CLAMPED_FLAG set, leg.tranche >= m.tranche_lamports passes field checks
        // and reaches signature verification (`InvalidGameState` on zero_sig v=0).
        m.player_is_p1 |= xchain_core::MIRROR_LOCK_CLAMPED_FLAG;
        assert_eq!(
            verify_match_live(&m, &cert, &zero_sigs, &pool, chain_tag).unwrap_err(),
            CoordinationError::InvalidGameState.into()
        );

        // Even when clamped, leg.tranche < m.tranche_lamports MUST still reject XCertMismatch.
        let mut smaller_cert = cert;
        smaller_cert.leg_a.tranche = 14_999_999;
        assert_eq!(
            verify_match_live(&m, &smaller_cert, &zero_sigs, &pool, chain_tag).unwrap_err(),
            CoordinationError::XCertMismatch.into()
        );
    }

    #[test]
    fn f_p0_03_all_xchain_contexts_accept_executable_readonly_player_and_treasury_fallback() {
        use super::{
            resolve_xmatch_player_or_remaining_treasury, CloseXMatch, CloseXMatchBumps,
            RefundXMatch, RefundXMatchBumps, RefundXMatchTimeout, RefundXMatchTimeoutBumps,
            XMatchPlayerDest,
        };
        use crate::state::{GlobalConfig, PlayerProfile, Tournament};
        use anchor_lang::prelude::{Account, AccountInfo, AccountSerialize, Accounts};
        use anchor_lang::solana_program::bpf_loader_upgradeable;
        use anchor_lang::ToAccountMetas;
        use std::collections::BTreeSet;

        let match_id = [0x44u8; 32];
        let tournament_id = 5u64;
        let authority_key = Pubkey::new_unique();
        let treasury_key = Pubkey::new_unique();
        let player_key = Pubkey::new_unique();
        let cranker_key = Pubkey::new_unique();

        let (xmatch_pda, xmatch_bump) =
            Pubkey::find_program_address(&[b"xmatch", match_id.as_ref()], &crate::ID);
        let (pool_pda, pool_bump) = Pubkey::find_program_address(&[b"xpool"], &crate::ID);
        let (tournament_pda, tournament_bump) = Pubkey::find_program_address(
            &[b"tournament", tournament_id.to_le_bytes().as_ref()],
            &crate::ID,
        );
        let (profile_pda, profile_bump) = Pubkey::find_program_address(
            &[
                b"player",
                tournament_id.to_le_bytes().as_ref(),
                player_key.as_ref(),
            ],
            &crate::ID,
        );
        let (global_pda, global_bump) =
            Pubkey::find_program_address(&[b"global_config"], &crate::ID);

        let mut xm = dummy_xmatch();
        xm.match_id = match_id;
        xm.tournament_id = tournament_id;
        xm.player = player_key;
        xm.bump = xmatch_bump;
        let mut xm_data = vec![0u8; XChainMatch::SPACE];
        xm.try_serialize(&mut &mut xm_data[..]).unwrap();

        let mut pool = dummy_pool();
        pool.bump = pool_bump;
        let mut pool_data = vec![0u8; XPayoutPool::SPACE];
        pool.try_serialize(&mut &mut pool_data[..]).unwrap();

        let tournament = Tournament {
            tournament_id,
            authority: authority_key,
            start_time: 0,
            end_time: 100_000,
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

        let profile = PlayerProfile {
            wallet: player_key,
            tournament_id,
            wins: 0,
            total_games: 0,
            score: 0,
            claimed: false,
            bump: profile_bump,
        };
        let mut profile_data = vec![0u8; PlayerProfile::SPACE];
        profile.try_serialize(&mut &mut profile_data[..]).unwrap();

        let global = GlobalConfig {
            authority: authority_key,
            matchmaker: authority_key,
            treasury: treasury_key,
            treasury_split_bps: 5_000,
            bump: global_bump,
            stake_lamports: 20_000_000,
        };
        let mut global_data = vec![0u8; GlobalConfig::SPACE];
        global.try_serialize(&mut &mut global_data[..]).unwrap();

        let prog_owner = crate::ID;
        let sys_owner = anchor_lang::system_program::ID;
        let loader_owner = bpf_loader_upgradeable::ID;

        // 1 & 2. SettleXMatch and SettleXClaim: verify Anchor-generated ToAccountMetas
        //        marks `player` read-only (`is_writable == false`, zero `#[account(mut)]`
        //        constraint) AND verify `apply_settlement_transfers` handles executable
        //        `player` cleanly on both LoseAll (reimbursing XPayoutPool) and WinAll
        //        (redirecting to treasury) while rejecting read-only honest wallets.
        {
            let settle_metas = crate::accounts::SettleXMatch {
                xmatch: xmatch_pda,
                pool: pool_pda,
                tournament: tournament_pda,
                player_profile: profile_pda,
                global_config: global_pda,
                treasury: treasury_key,
                player: player_key,
                cranker: cranker_key,
                system_program: sys_owner,
            }
            .to_account_metas(None);
            assert!(
                !settle_metas[6].is_writable,
                "SettleXMatch::player must NOT have #[account(mut)]"
            );

            let claim_metas = crate::accounts::SettleXClaim {
                xmatch: xmatch_pda,
                pool: pool_pda,
                tournament: tournament_pda,
                player_profile: profile_pda,
                global_config: global_pda,
                treasury: treasury_key,
                player: player_key,
                cranker: cranker_key,
                system_program: sys_owner,
            }
            .to_account_metas(None);
            assert!(
                !claim_metas[6].is_writable,
                "SettleXClaim::player must NOT have #[account(mut)]"
            );

            let mut xm_l = 22_000_000u64;
            let mut xm_d = xm_data.clone();
            let mut pl_l = 50_000_000u64;
            let mut pl_d = pool_data.clone();
            let mut tn_l = 2_000_000u64;
            let mut tn_d = tournament_data;
            let mut pr_l = 2_000_000u64;
            let mut pr_d = profile_data;
            let mut tr_l = 5_000_000u64;
            let mut tr_d = vec![];
            let mut py_l = 1_141_440u64;
            let mut py_d = vec![1u8; 36];

            let xm_ai = AccountInfo::new(
                &xmatch_pda,
                false,
                true,
                &mut xm_l,
                &mut xm_d,
                &prog_owner,
                false,
                0,
            );
            let pl_ai = AccountInfo::new(
                &pool_pda,
                false,
                true,
                &mut pl_l,
                &mut pl_d,
                &prog_owner,
                false,
                0,
            );
            let tn_ai = AccountInfo::new(
                &tournament_pda,
                false,
                true,
                &mut tn_l,
                &mut tn_d,
                &prog_owner,
                false,
                0,
            );
            let pr_ai = AccountInfo::new(
                &profile_pda,
                false,
                true,
                &mut pr_l,
                &mut pr_d,
                &prog_owner,
                false,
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
            let exec_py_ai = AccountInfo::new(
                &player_key,
                false,
                false,
                &mut py_l,
                &mut py_d,
                &loader_owner,
                true,
                0,
            );

            let xm_acc: Account<XChainMatch> = Account::try_from(&xm_ai).unwrap();
            let mut tn_acc: Account<Tournament> = Account::try_from(&tn_ai).unwrap();
            let mut pr_acc: Account<PlayerProfile> = Account::try_from(&pr_ai).unwrap();

            let mut locked_core = xm.to_core();
            locked_core.status = xchain_core::XMatchStatusCore::Locked;
            locked_core.stake_lamports = 20_000_000;
            locked_core.tranche_lamports = 20_000_000;
            locked_core.match_deadline = 20_000;
            locked_core.claim_window_secs = 3_600;
            locked_core.claim_window_end = 20_000 + 8 * 3_600;
            let mut pool_core = pool.to_core();
            pool_core.free_lamports = 28_000_000;
            pool_core.locked_lamports = 20_000_000;

            let lose_plan = xchain_core::plan_settle_xmatch(
                locked_core,
                pool_core,
                xchain_core::outcome_to_u8(xchain_core::XOutcomeCore::HeteroP2Wins),
                TERMINAL_STEP_COUNT,
                10_000,
                5_000,
                false,
                pl_ai.lamports(),
                2_000_000,
                xm_ai.lamports(),
                2_000_000,
            )
            .unwrap();
            super::apply_settlement_transfers(
                lose_plan,
                &xm_acc,
                &pl_ai,
                &xm_ai,
                &mut tn_acc,
                &mut pr_acc,
                &tr_ai,
                &exec_py_ai,
                890_880,
            )
            .unwrap();
            assert_eq!(pl_ai.lamports(), 70_000_000, "pool reimbursed 20M stake");
            assert_eq!(xm_ai.lamports(), 2_000_000, "xmatch retains exact rent");
            assert_eq!(
                exec_py_ai.lamports(),
                1_141_440,
                "executable loser untouched"
            );

            // WinAll with executable read-only player: redirects stake + tranche to treasury!
            let mut xm2_l = 22_000_000u64;
            let mut xm2_d = xm_data.clone();
            let mut pl2_l = 50_000_000u64;
            let mut pl2_d = pool_data.clone();
            let xm2_ai = AccountInfo::new(
                &xmatch_pda,
                false,
                true,
                &mut xm2_l,
                &mut xm2_d,
                &prog_owner,
                false,
                0,
            );
            let pl2_ai = AccountInfo::new(
                &pool_pda,
                false,
                true,
                &mut pl2_l,
                &mut pl2_d,
                &prog_owner,
                false,
                0,
            );
            let xm2_acc: Account<XChainMatch> = Account::try_from(&xm2_ai).unwrap();
            let win_plan = xchain_core::plan_settle_xmatch(
                locked_core,
                pool_core,
                xchain_core::outcome_to_u8(xchain_core::XOutcomeCore::HeteroP1Wins),
                TERMINAL_STEP_COUNT,
                10_000,
                5_000,
                false,
                pl2_ai.lamports(),
                2_000_000,
                xm2_ai.lamports(),
                2_000_000,
            )
            .unwrap();
            super::apply_settlement_transfers(
                win_plan,
                &xm2_acc,
                &pl2_ai,
                &xm2_ai,
                &mut tn_acc,
                &mut pr_acc,
                &tr_ai,
                &exec_py_ai,
                890_880,
            )
            .unwrap();
            assert_eq!(
                tr_ai.lamports(),
                45_000_000,
                "treasury received 20M stake + 20M tranche"
            );
            assert_eq!(pl2_ai.lamports(), 30_000_000, "pool paid 20M tranche");
            assert_eq!(xm2_ai.lamports(), 2_000_000, "xmatch retains exact rent");

            // Anti-grief: normal non-executable winner passed read-only MUST REVERT!
            let mut xm3_l = 22_000_000u64;
            let mut xm3_d = xm_data.clone();
            let mut pl3_l = 50_000_000u64;
            let mut pl3_d = pool_data.clone();
            let mut ro_l = 2_000_000u64;
            let mut ro_d = vec![];
            let xm3_ai = AccountInfo::new(
                &xmatch_pda,
                false,
                true,
                &mut xm3_l,
                &mut xm3_d,
                &prog_owner,
                false,
                0,
            );
            let pl3_ai = AccountInfo::new(
                &pool_pda,
                false,
                true,
                &mut pl3_l,
                &mut pl3_d,
                &prog_owner,
                false,
                0,
            );
            let ro_py_ai = AccountInfo::new(
                &player_key,
                false,
                false,
                &mut ro_l,
                &mut ro_d,
                &sys_owner,
                false,
                0,
            );
            let xm3_acc: Account<XChainMatch> = Account::try_from(&xm3_ai).unwrap();
            assert!(super::apply_settlement_transfers(
                win_plan,
                &xm3_acc,
                &pl3_ai,
                &xm3_ai,
                &mut tn_acc,
                &mut pr_acc,
                &tr_ai,
                &ro_py_ai,
                890_880,
            )
            .is_err());
        }

        // 3. RefundXMatch accepts executable read-only player
        {
            let mut xm_l = 22_000_000u64;
            let mut xm_d = xm_data.clone();
            let mut py_l = 1_141_440u64;
            let mut py_d = vec![1u8; 36];
            let mut pl_l = 50_000_000u64;
            let mut pl_d = pool_data.clone();
            let infos = vec![
                AccountInfo::new(
                    &xmatch_pda,
                    false,
                    true,
                    &mut xm_l,
                    &mut xm_d,
                    &prog_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &player_key,
                    false,
                    false,
                    &mut py_l,
                    &mut py_d,
                    &loader_owner,
                    true,
                    0,
                ),
                AccountInfo::new(
                    &pool_pda,
                    false,
                    false,
                    &mut pl_l,
                    &mut pl_d,
                    &prog_owner,
                    false,
                    0,
                ),
            ];
            let mut slice: &[AccountInfo] = &infos;
            let mut bumps = RefundXMatchBumps::default();
            let mut reallocs = BTreeSet::new();
            assert!(RefundXMatch::try_accounts(
                &crate::ID,
                &mut slice,
                &[],
                &mut bumps,
                &mut reallocs
            )
            .is_ok());
        }

        // 4. RefundXMatchTimeout accepts executable read-only player
        {
            let mut xm_l = 22_000_000u64;
            let mut xm_d = xm_data.clone();
            let mut pl_l = 50_000_000u64;
            let mut pl_d = pool_data;
            let mut py_l = 1_141_440u64;
            let mut py_d = vec![1u8; 36];
            let infos = vec![
                AccountInfo::new(
                    &xmatch_pda,
                    false,
                    true,
                    &mut xm_l,
                    &mut xm_d,
                    &prog_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &pool_pda,
                    false,
                    true,
                    &mut pl_l,
                    &mut pl_d,
                    &prog_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &player_key,
                    false,
                    false,
                    &mut py_l,
                    &mut py_d,
                    &loader_owner,
                    true,
                    0,
                ),
            ];
            let mut slice: &[AccountInfo] = &infos;
            let mut bumps = RefundXMatchTimeoutBumps::default();
            let mut reallocs = BTreeSet::new();
            assert!(RefundXMatchTimeout::try_accounts(
                &crate::ID,
                &mut slice,
                &[],
                &mut bumps,
                &mut reallocs
            )
            .is_ok());
        }

        // 5. CloseXMatch accepts executable read-only player
        {
            let mut xm_l = 2_000_000u64;
            let mut xm_d = xm_data;
            let mut py_l = 1_141_440u64;
            let mut py_d = vec![1u8; 36];
            let infos = vec![
                AccountInfo::new(
                    &xmatch_pda,
                    false,
                    true,
                    &mut xm_l,
                    &mut xm_d,
                    &prog_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &player_key,
                    false,
                    false,
                    &mut py_l,
                    &mut py_d,
                    &loader_owner,
                    true,
                    0,
                ),
            ];
            let mut slice: &[AccountInfo] = &infos;
            let mut bumps = CloseXMatchBumps::default();
            let mut reallocs = BTreeSet::new();
            assert!(CloseXMatch::try_accounts(
                &crate::ID,
                &mut slice,
                &[],
                &mut bumps,
                &mut reallocs
            )
            .is_ok());
        }

        // 6. Remaining-accounts `[global_config, treasury]` resolver routes executable player
        //    to canonical treasury and rejects read-only non-executable player (anti-grief).
        const ZERO_BYTE_RENT: u64 = 890_880;
        let mut gl_l = 2_000_000u64;
        let mut gl_d = global_data;
        let mut tr_l = 5_000_000u64;
        let mut tr_d = vec![];
        let remaining = vec![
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
        ];
        let mut ep_l = 1_141_440u64;
        let mut ep_d = vec![1u8; 36];
        let exec_player = AccountInfo::new(
            &player_key,
            false,
            false,
            &mut ep_l,
            &mut ep_d,
            &loader_owner,
            true,
            0,
        );
        assert!(resolve_xmatch_player_or_remaining_treasury(
            &exec_player,
            &[],
            20_000_000,
            ZERO_BYTE_RENT
        )
        .is_err());
        assert_eq!(
            resolve_xmatch_player_or_remaining_treasury(
                &exec_player,
                &remaining,
                20_000_000,
                ZERO_BYTE_RENT
            )
            .unwrap(),
            XMatchPlayerDest::RemainingTreasury(1)
        );

        let mut ro_l = 2_000_000u64;
        let mut ro_d = vec![];
        let ro_player = AccountInfo::new(
            &player_key,
            false,
            false,
            &mut ro_l,
            &mut ro_d,
            &sys_owner,
            false,
            0,
        );
        assert!(resolve_xmatch_player_or_remaining_treasury(
            &ro_player,
            &remaining,
            20_000_000,
            ZERO_BYTE_RENT
        )
        .is_err());
    }

    #[test]
    fn p0_06_xlock_operator_authorizes_lock_grace_only_and_never_xpool_withdraw() {
        use super::{
            is_authorized_lock_operator, validate_set_xlock_operator, XLockOperator, XPoolWithdraw,
            XPoolWithdrawBumps,
        };
        use anchor_lang::{prelude::AccountInfo, AccountSerialize, Accounts};
        use std::collections::BTreeSet;

        let (pool_pda, pool_bump) = Pubkey::find_program_address(&[b"xpool"], &crate::ID);
        let cold_operator = Pubkey::new_unique();
        let hot_lock_op = Pubkey::new_unique();
        let stranger = Pubkey::new_unique();
        let (xlock_pda, xlock_bump) =
            Pubkey::find_program_address(&[b"xlock_operator", pool_pda.as_ref()], &crate::ID);

        // Key separation on set_xlock_operator: hot key cannot equal cold operator,
        // while distinct hot key and Pubkey::default() (revoke) are accepted.
        assert!(validate_set_xlock_operator(&cold_operator, &cold_operator).is_err());
        assert!(validate_set_xlock_operator(&cold_operator, &hot_lock_op).is_ok());
        assert!(validate_set_xlock_operator(&cold_operator, &Pubkey::default()).is_ok());

        // Cold pool.operator is authorized even with empty remaining_accounts.
        assert!(is_authorized_lock_operator(
            &cold_operator,
            &pool_pda,
            &cold_operator,
            &[]
        ));
        // Hot lock_operator is NOT authorized without the canonical XLockOperator PDA.
        assert!(!is_authorized_lock_operator(
            &hot_lock_op,
            &pool_pda,
            &cold_operator,
            &[]
        ));

        // Canonical program-owned XLockOperator PDA authorizes hot_lock_op (and not stranger).
        let xlock_state = XLockOperator {
            lock_operator: hot_lock_op,
            bump: xlock_bump,
        };
        let mut xlock_data = Vec::new();
        xlock_state.try_serialize(&mut xlock_data).unwrap();
        let mut xlock_lamports = 2_000_000u64;
        let prog_owner = crate::ID;
        let rem = vec![AccountInfo::new(
            &xlock_pda,
            false,
            false,
            &mut xlock_lamports,
            &mut xlock_data,
            &prog_owner,
            false,
            0,
        )];
        assert!(is_authorized_lock_operator(
            &hot_lock_op,
            &pool_pda,
            &cold_operator,
            &rem
        ));
        assert!(!is_authorized_lock_operator(
            &stranger,
            &pool_pda,
            &cold_operator,
            &rem
        ));

        // Spoofed owner or wrong PDA key is rejected.
        let fake_owner = Pubkey::new_unique();
        let mut fake_data = xlock_data.clone();
        let mut fake_lamports = 2_000_000u64;
        let fake_rem = vec![AccountInfo::new(
            &xlock_pda,
            false,
            false,
            &mut fake_lamports,
            &mut fake_data,
            &fake_owner,
            false,
            0,
        )];
        assert!(!is_authorized_lock_operator(
            &hot_lock_op,
            &pool_pda,
            &cold_operator,
            &fake_rem
        ));

        // Revoked XLockOperator (Pubkey::default()) rejects everyone except cold_operator.
        let revoked_state = XLockOperator {
            lock_operator: Pubkey::default(),
            bump: xlock_bump,
        };
        let mut rev_data = Vec::new();
        revoked_state.try_serialize(&mut rev_data).unwrap();
        let mut rev_lamports = 2_000_000u64;
        let rev_rem = vec![AccountInfo::new(
            &xlock_pda,
            false,
            false,
            &mut rev_lamports,
            &mut rev_data,
            &prog_owner,
            false,
            0,
        )];
        assert!(!is_authorized_lock_operator(
            &Pubkey::default(),
            &pool_pda,
            &cold_operator,
            &rev_rem
        ));
        assert!(!is_authorized_lock_operator(
            &hot_lock_op,
            &pool_pda,
            &cold_operator,
            &rev_rem
        ));

        // Critical isolation check: hot_lock_op MUST NEVER pass XPoolWithdraw::try_accounts!
        let (psf_pda, psf_bump) = Pubkey::find_program_address(&[b"xpool_shortfall"], &crate::ID);
        let psf_state = crate::state::XPoolShortfall {
            total_shortfall_lamports: 0,
            total_pending_shortfall_lamports: 0,
            bump: psf_bump,
        };
        let mut psf_data = Vec::new();
        psf_state.try_serialize(&mut psf_data).unwrap();
        let mut psf_lamports = 2_000_000u64;

        let pool_state = XPayoutPool {
            operator: cold_operator,
            operator_signer: [7u8; 20],
            free_lamports: 100_000_000,
            locked_lamports: 0,
            max_tranche_lamports: 50_000_000,
            max_claim_window_secs: 3_600,
            skew_margin_secs: 900,
            bump: pool_bump,
        };
        let mut pool_data = Vec::new();
        pool_state.try_serialize(&mut pool_data).unwrap();
        let mut pool_lamports = 105_000_000u64;
        let mut hot_lamports = 1_000_000u64;
        let mut hot_data = vec![];
        let sys_owner = anchor_lang::system_program::ID;
        let withdraw_accounts = vec![
            AccountInfo::new(
                &pool_pda,
                false,
                true,
                &mut pool_lamports,
                &mut pool_data,
                &prog_owner,
                false,
                0,
            ),
            AccountInfo::new(
                &psf_pda,
                false,
                false,
                &mut psf_lamports,
                &mut psf_data,
                &prog_owner,
                false,
                0,
            ),
            AccountInfo::new(
                &hot_lock_op,
                true,
                true,
                &mut hot_lamports,
                &mut hot_data,
                &sys_owner,
                false,
                0,
            ),
        ];
        let mut slice: &[AccountInfo] = &withdraw_accounts;
        let mut bumps = XPoolWithdrawBumps::default();
        let mut reallocs = BTreeSet::new();
        assert!(
            XPoolWithdraw::try_accounts(&crate::ID, &mut slice, &[], &mut bumps, &mut reallocs)
                .is_err(),
            "hot lock_operator MUST NEVER be authorized for xpool_withdraw"
        );
    }

    #[test]
    fn chain2_and_chain6_shortfall_pda_helpers_and_update_xpool_config_validation() {
        use super::{
            clear_clamped_match_shortfall, settle_clamped_match_shortfall,
            validate_xpool_config_params,
        };
        use crate::state::{XMatchShortfall, XPoolShortfall};
        use anchor_lang::{prelude::AccountInfo, AccountDeserialize, AccountSerialize};

        assert_eq!(XPayoutPool::SPACE, 93);
        assert_eq!(XChainMatch::SPACE, 211);
        assert_eq!(XPoolShortfall::SPACE, 25);
        assert_eq!(XMatchShortfall::SPACE, 89);

        // CHAIN-6: validate_xpool_config_params rejects zero/forbidden operator, zero signer, bad window.
        let valid_op = Pubkey::new_unique();
        assert!(validate_xpool_config_params(
            Pubkey::default(),
            [1u8; 20],
            50_000_000,
            3_600,
            900,
            &[]
        )
        .is_err());
        assert!(
            validate_xpool_config_params(crate::ID, [1u8; 20], 50_000_000, 3_600, 900, &[])
                .is_err()
        );
        assert!(
            validate_xpool_config_params(valid_op, [0u8; 20], 50_000_000, 3_600, 900, &[]).is_err()
        );
        assert!(
            validate_xpool_config_params(valid_op, [1u8; 20], 50_000_000, 1_800, 900, &[]).is_err()
        );
        assert!(
            validate_xpool_config_params(valid_op, [1u8; 20], 50_000_000, 3_600, 900, &[]).is_ok()
        );

        // CHAIN-2: settle_clamped_match_shortfall promotes pending -> owed on WinAll,
        // and rejects missing shortfall PDAs!
        let match_id = [0x99u8; 32];
        let player = Pubkey::new_unique();
        let (psf_pda, psf_bump) = Pubkey::find_program_address(&[b"xpool_shortfall"], &crate::ID);
        let (msf_pda, msf_bump) =
            Pubkey::find_program_address(&[b"xmatch_shortfall", match_id.as_ref()], &crate::ID);

        assert!(settle_clamped_match_shortfall(
            &[],
            match_id,
            player,
            xchain_core::XOutcomeCore::HeteroP1Wins,
            true
        )
        .is_err());

        let psf_init = XPoolShortfall {
            total_shortfall_lamports: 0,
            total_pending_shortfall_lamports: 25_000_000,
            bump: psf_bump,
        };
        let msf_init = XMatchShortfall {
            match_id,
            player,
            pending_shortfall_lamports: 25_000_000,
            owed_shortfall_lamports: 0,
            bump: msf_bump,
        };
        let mut psf_buf = vec![0u8; XPoolShortfall::SPACE];
        psf_init.try_serialize(&mut &mut psf_buf[..]).unwrap();
        let mut msf_buf = vec![0u8; XMatchShortfall::SPACE];
        msf_init.try_serialize(&mut &mut msf_buf[..]).unwrap();
        let mut psf_l = 2_000_000u64;
        let mut msf_l = 2_000_000u64;
        let prog_owner = crate::ID;
        let newly_owed = {
            let rem = vec![
                AccountInfo::new(
                    &psf_pda,
                    false,
                    true,
                    &mut psf_l,
                    &mut psf_buf,
                    &prog_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &msf_pda,
                    false,
                    true,
                    &mut msf_l,
                    &mut msf_buf,
                    &prog_owner,
                    false,
                    0,
                ),
            ];
            settle_clamped_match_shortfall(
                &rem,
                match_id,
                player,
                xchain_core::XOutcomeCore::HeteroP1Wins,
                true,
            )
            .unwrap()
        };
        assert_eq!(newly_owed, 25_000_000);
        let psf_after = XPoolShortfall::try_deserialize(&mut &psf_buf[..]).unwrap();
        let msf_after = XMatchShortfall::try_deserialize(&mut &msf_buf[..]).unwrap();
        assert_eq!(psf_after.total_pending_shortfall_lamports, 0);
        assert_eq!(psf_after.total_shortfall_lamports, 25_000_000);
        assert_eq!(msf_after.pending_shortfall_lamports, 0);
        assert_eq!(msf_after.owed_shortfall_lamports, 25_000_000);

        // Timeout clear releases pending without adding to owed.
        let mut psf_buf2 = vec![0u8; XPoolShortfall::SPACE];
        psf_init.try_serialize(&mut &mut psf_buf2[..]).unwrap();
        let mut msf_buf2 = vec![0u8; XMatchShortfall::SPACE];
        msf_init.try_serialize(&mut &mut msf_buf2[..]).unwrap();
        {
            let rem = vec![
                AccountInfo::new(
                    &psf_pda,
                    false,
                    true,
                    &mut psf_l,
                    &mut psf_buf2,
                    &prog_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &msf_pda,
                    false,
                    true,
                    &mut msf_l,
                    &mut msf_buf2,
                    &prog_owner,
                    false,
                    0,
                ),
            ];
            clear_clamped_match_shortfall(&rem, match_id, player).unwrap();
        }
        let psf_to = XPoolShortfall::try_deserialize(&mut &psf_buf2[..]).unwrap();
        let msf_to = XMatchShortfall::try_deserialize(&mut &msf_buf2[..]).unwrap();
        assert_eq!(psf_to.total_pending_shortfall_lamports, 0);
        assert_eq!(psf_to.total_shortfall_lamports, 0);
        assert_eq!(msf_to.pending_shortfall_lamports, 0);
        assert_eq!(msf_to.owed_shortfall_lamports, 0);
    }

    #[test]
    fn pr96_claim_xshortfall_blocks_sub_rent_eoa_diversion_and_update_config_enforces_separation() {
        use super::{
            resolve_xshortfall_player_or_remaining_treasury, validate_update_xpool_config_keys,
            XMatchPlayerDest,
        };
        use crate::state::GlobalConfig;
        use anchor_lang::prelude::AccountInfo;
        use anchor_lang::solana_program::bpf_loader_upgradeable;
        use anchor_lang::AccountSerialize;

        const ZERO_BYTE_RENT: u64 = 890_880;
        let prog_owner = crate::ID;
        let sys_owner = anchor_lang::system_program::ID;
        let loader_owner = bpf_loader_upgradeable::ID;

        // 1. Sub-rent partial shortfall claim (890_879 lamports into 0-lamport EOA) MUST
        //    fail closed with XInsufficientPool and NEVER route to treasury.
        let eoa_key = Pubkey::new_unique();
        let mut eoa_l = 0u64;
        let mut eoa_d = vec![];
        let eoa_ai = AccountInfo::new(
            &eoa_key, false, true, &mut eoa_l, &mut eoa_d, &sys_owner, false, 0,
        );
        let treasury_key = Pubkey::new_unique();
        let (gc_pda, gc_bump) = Pubkey::find_program_address(&[b"global_config"], &crate::ID);
        let gc = GlobalConfig {
            authority: Pubkey::new_unique(),
            matchmaker: Pubkey::new_unique(),
            treasury: treasury_key,
            treasury_split_bps: 5_000,
            bump: gc_bump,
            stake_lamports: 20_000_000,
        };
        let mut gc_data = vec![0u8; GlobalConfig::SPACE];
        gc.try_serialize(&mut &mut gc_data[..]).unwrap();
        let mut gc_l = 2_000_000u64;
        let mut tr_l = 2_000_000u64;
        let mut tr_d = vec![];
        let rem = vec![
            AccountInfo::new(
                &gc_pda,
                false,
                false,
                &mut gc_l,
                &mut gc_data,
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
        ];
        // Normal 0-lamport EOA is NEVER diverted to treasury by resolve_xshortfall_player_or_remaining_treasury.
        assert_eq!(
            resolve_xshortfall_player_or_remaining_treasury(&eoa_ai, &rem).unwrap(),
            XMatchPlayerDest::Player
        );
        // Executable winner cleanly resolves to treasury fallback.
        let exec_key = Pubkey::new_unique();
        let mut exec_l = 1_141_440u64;
        let mut exec_d = vec![1u8; 36];
        let exec_ai = AccountInfo::new(
            &exec_key,
            false,
            false,
            &mut exec_l,
            &mut exec_d,
            &loader_owner,
            true,
            0,
        );
        assert_eq!(
            resolve_xshortfall_player_or_remaining_treasury(&exec_ai, &rem).unwrap(),
            XMatchPlayerDest::RemainingTreasury(1)
        );
        // plan_claim_xshortfall rejects 890_879 lamports for a 0-lamport EOA (`min_player_post_balance = 890_880`).
        let mut pool_core = xchain_core::plan_initialize_xpool(100_000_000, 3_600, 900).unwrap();
        pool_core.free_lamports = 890_879;
        let sf = xchain_core::CoreXPoolShortfall {
            total_shortfall_lamports: 20_000_000,
            total_pending_shortfall_lamports: 0,
        };
        let msf = xchain_core::CoreXMatchShortfall {
            pending_shortfall_lamports: 0,
            owed_shortfall_lamports: 20_000_000,
        };
        assert!(xchain_core::plan_claim_xshortfall(
            pool_core,
            sf,
            msf,
            890_879 + 2_000_000,
            2_000_000,
            0,
            ZERO_BYTE_RENT,
        )
        .is_err());

        // 2. validate_update_xpool_config_keys enforces separation from authority/treasury/matchmaker.
        let signer = [0x42u8; 20];
        assert!(validate_update_xpool_config_keys(gc.authority, signer, &gc, &[]).is_err());
        assert!(validate_update_xpool_config_keys(gc.treasury, signer, &gc, &[]).is_err());
        assert!(validate_update_xpool_config_keys(gc.matchmaker, signer, &gc, &[]).is_err());
        assert!(validate_update_xpool_config_keys(Pubkey::default(), signer, &gc, &[]).is_err());
        assert!(
            validate_update_xpool_config_keys(Pubkey::new_unique(), [0u8; 20], &gc, &[]).is_err()
        );
        assert!(validate_update_xpool_config_keys(exec_key, signer, &gc, &[exec_ai]).is_err());
        assert!(validate_update_xpool_config_keys(Pubkey::new_unique(), signer, &gc, &[]).is_ok());
    }

    #[test]
    fn l01_update_xpool_config_revokes_stale_xlock_operator_and_blocks_forbidden_hot_key() {
        use super::{
            revoke_stale_xlock_operator, validate_set_xlock_operator, validate_xpool_config_params,
            XLockOperator,
        };
        use anchor_lang::{prelude::AccountInfo, AccountDeserialize, AccountSerialize};

        let (pool_pda, _) = Pubkey::find_program_address(&[b"xpool"], &crate::ID);
        let (xlock_pda, xlock_bump) =
            Pubkey::find_program_address(&[b"xlock_operator", pool_pda.as_ref()], &crate::ID);
        let cold_operator = Pubkey::new_unique();
        let stale_hot_key = Pubkey::new_unique();

        // Zero max_tranche_lamports rejected at pool init validation (L-01).
        assert!(
            validate_xpool_config_params(cold_operator, [1u8; 20], 0, 3_600, 900, &[]).is_err()
        );

        // Forbidden runtime/program pubkey rejected on set_xlock_operator (while Pubkey::default() still revokes).
        assert!(validate_set_xlock_operator(&cold_operator, &crate::ID).is_err());
        assert!(validate_set_xlock_operator(&cold_operator, &Pubkey::default()).is_ok());

        // ISA-CHAIN-5: omitting XLockOperator from remaining_accounts MUST fail closed
        // with XBadConfig so callers cannot skip revoking a stale hot lock_operator.
        assert_eq!(
            revoke_stale_xlock_operator(&pool_pda, &[]).unwrap_err(),
            CoordinationError::XBadConfig.into()
        );

        // Uninitialized System-owned PDA is a clean no-op.
        let sys_owner = anchor_lang::system_program::ID;
        let mut zero_l = 0u64;
        let mut empty_d = vec![];
        let uninit_ai = AccountInfo::new(
            &xlock_pda,
            false,
            false,
            &mut zero_l,
            &mut empty_d,
            &sys_owner,
            false,
            0,
        );
        assert!(!revoke_stale_xlock_operator(&pool_pda, &[uninit_ai]).unwrap());

        // Active XLockOperator passed read-only MUST fail closed with XBadConfig.
        let active_state = XLockOperator {
            lock_operator: stale_hot_key,
            bump: xlock_bump,
        };
        let mut ro_buf = vec![0u8; XLockOperator::SPACE];
        active_state.try_serialize(&mut &mut ro_buf[..]).unwrap();
        let mut ro_l = 2_000_000u64;
        let prog_owner = crate::ID;
        let ro_ai = AccountInfo::new(
            &xlock_pda,
            false,
            false,
            &mut ro_l,
            &mut ro_buf,
            &prog_owner,
            false,
            0,
        );
        assert_eq!(
            revoke_stale_xlock_operator(&pool_pda, &[ro_ai]).unwrap_err(),
            CoordinationError::XBadConfig.into()
        );

        // Active writable XLockOperator PDA is atomically cleared to Pubkey::default() (layout still 41 B).
        assert_eq!(XLockOperator::SPACE, 41);
        let mut rw_buf = vec![0u8; XLockOperator::SPACE];
        active_state.try_serialize(&mut &mut rw_buf[..]).unwrap();
        let mut rw_l = 2_000_000u64;
        let revoked = {
            let rw_ai = AccountInfo::new(
                &xlock_pda,
                false,
                true,
                &mut rw_l,
                &mut rw_buf,
                &prog_owner,
                false,
                0,
            );
            revoke_stale_xlock_operator(&pool_pda, &[rw_ai]).unwrap()
        };
        assert!(revoked);
        let updated = XLockOperator::try_deserialize(&mut &rw_buf[..]).unwrap();
        assert_eq!(updated.lock_operator, Pubkey::default());
        assert_eq!(updated.bump, xlock_bump);

        // Second call on already-revoked XLockOperator returns Ok(false) even when read-only.
        let revoked_ro_ai = AccountInfo::new(
            &xlock_pda,
            false,
            false,
            &mut rw_l,
            &mut rw_buf,
            &prog_owner,
            false,
            0,
        );
        assert!(!revoke_stale_xlock_operator(&pool_pda, &[revoked_ro_ai]).unwrap());
    }

    #[test]
    fn isa_chain_5_update_xpool_config_daily_cap_xlock_and_funded_count_guards() {
        use super::{
            decrement_xpool_funded_count, increment_xpool_funded_count,
            resolve_xpool_daily_window_for_update, resolve_xpool_funded_count_for_update,
            revoke_stale_xlock_operator, XLockOperator, XPoolDailyWindow, XPoolFundedCount,
            XPoolShortfall,
        };
        use anchor_lang::{prelude::AccountInfo, AccountDeserialize, AccountSerialize};

        // Pin live Mainnet PDA layouts (zero byte-size drift) + new companion PDA.
        assert_eq!(XPayoutPool::SPACE, 93);
        assert_eq!(XChainMatch::SPACE, 211);
        assert_eq!(XPoolDailyWindow::SPACE, 33);
        assert_eq!(XLockOperator::SPACE, 41);
        assert_eq!(XPoolShortfall::SPACE, 25);
        assert_eq!(XPoolFundedCount::SPACE, 17);

        let prog_owner = crate::ID;
        let sys_owner = anchor_lang::system_program::ID;
        let (pool_pda, _) = Pubkey::find_program_address(&[b"xpool"], &crate::ID);
        let (daily_pda, daily_bump) = Pubkey::find_program_address(&[b"xpool_daily"], &crate::ID);
        let (fc_pda, fc_bump) = Pubkey::find_program_address(&[b"xpool_funded_count"], &crate::ID);
        let (xlock_pda, xlock_bump) =
            Pubkey::find_program_address(&[b"xlock_operator", pool_pda.as_ref()], &crate::ID);

        // (a) Daily window cap check: required when raising max_tranche_lamports,
        //     optional when keeping/lowering (but still deserialized if provided).
        assert_eq!(
            resolve_xpool_daily_window_for_update(&[], true).unwrap_err(),
            CoordinationError::XBadConfig.into()
        );
        assert!(resolve_xpool_daily_window_for_update(&[], false)
            .unwrap()
            .is_none());

        // Uninitialized System-owned daily window PDA returns Ok(None) even when required.
        let mut uninit_dw_l = 0u64;
        let mut uninit_dw_d = vec![];
        let uninit_dw_ai = AccountInfo::new(
            &daily_pda,
            false,
            false,
            &mut uninit_dw_l,
            &mut uninit_dw_d,
            &sys_owner,
            false,
            0,
        );
        assert!(resolve_xpool_daily_window_for_update(&[uninit_dw_ai], true)
            .unwrap()
            .is_none());

        // Initialized daily window returns Some(dw) and rejects raising max_tranche past daily_tranche_cap.
        let dw_state = XPoolDailyWindow {
            daily_tranche_cap: 150_000_000,
            window_start: 1_000,
            locked_in_window: 0,
            bump: daily_bump,
        };
        let mut dw_buf = vec![0u8; XPoolDailyWindow::SPACE];
        dw_state.try_serialize(&mut &mut dw_buf[..]).unwrap();
        let mut dw_l = 2_000_000u64;
        let dw_ai = AccountInfo::new(
            &daily_pda,
            false,
            false,
            &mut dw_l,
            &mut dw_buf,
            &prog_owner,
            false,
            0,
        );
        let dw_core = resolve_xpool_daily_window_for_update(&[dw_ai], true)
            .unwrap()
            .unwrap();
        assert_eq!(dw_core.daily_tranche_cap, 150_000_000);
        let pool_core = xchain_core::plan_initialize_xpool(100_000_000, 3_600, 900).unwrap();
        let sf_clear = xchain_core::CoreXPoolShortfall {
            total_shortfall_lamports: 0,
            total_pending_shortfall_lamports: 0,
        };
        assert_eq!(
            xchain_core::plan_update_xpool_config(
                pool_core,
                sf_clear,
                Some(dw_core),
                0,
                false,
                150_000_001,
                3_600,
                900,
            ),
            Err(xchain_core::XChainCoreError::BadConfig)
        );
        assert!(xchain_core::plan_update_xpool_config(
            pool_core,
            sf_clear,
            Some(dw_core),
            0,
            false,
            150_000_000,
            3_600,
            900,
        )
        .is_ok());

        // (b) Stale XLockOperator revocation MUST reject omitted PDA when operator rotates,
        //     allow uninitialized empty PDA cleanly, and revoke active writable PDA.
        assert_eq!(
            revoke_stale_xlock_operator(&pool_pda, &[]).unwrap_err(),
            CoordinationError::XBadConfig.into()
        );
        let xlock_state = XLockOperator {
            lock_operator: Pubkey::new_unique(),
            bump: xlock_bump,
        };
        let mut xl_buf = vec![0u8; XLockOperator::SPACE];
        xlock_state.try_serialize(&mut &mut xl_buf[..]).unwrap();
        let mut xl_l = 2_000_000u64;
        let revoked = {
            let xl_ai = AccountInfo::new(
                &xlock_pda,
                false,
                true,
                &mut xl_l,
                &mut xl_buf,
                &prog_owner,
                false,
                0,
            );
            revoke_stale_xlock_operator(&pool_pda, &[xl_ai]).unwrap()
        };
        assert!(revoked);
        assert_eq!(
            XLockOperator::try_deserialize(&mut &xl_buf[..])
                .unwrap()
                .lock_operator,
            Pubkey::default()
        );

        // (c) Funded match quiescence: omitting XPoolFundedCount when requires_quiescence
        //     MUST reject XBadConfig; active funded_match_count > 0 blocks signer rotation &
        //     max_tranche reduction; increment/decrement roundtrips cleanly to 0.
        assert_eq!(
            resolve_xpool_funded_count_for_update(&[], true).unwrap_err(),
            CoordinationError::XBadConfig.into()
        );
        assert_eq!(
            resolve_xpool_funded_count_for_update(&[], false).unwrap(),
            0
        );

        let fc_init = XPoolFundedCount {
            funded_match_count: 0,
            bump: fc_bump,
        };
        let mut fc_buf = vec![0u8; XPoolFundedCount::SPACE];
        fc_init.try_serialize(&mut &mut fc_buf[..]).unwrap();
        let mut fc_l = 2_000_000u64;

        // Omitting XPoolFundedCount on create_xmatch returns Ok(false) (legacy compatible).
        assert!(!increment_xpool_funded_count(&[]).unwrap());

        // MEDIUM-2: Uninitialized System-owned XPoolFundedCount returns Ok(false) without
        // charging rent to the first create_xmatch player (authority initializes via
        // init_xpool_funded_count).
        {
            let mut uninit_fc_l = 0u64;
            let mut uninit_fc_d = vec![];
            let uninit_fc_ai = AccountInfo::new(
                &fc_pda,
                false,
                true,
                &mut uninit_fc_l,
                &mut uninit_fc_d,
                &sys_owner,
                false,
                0,
            );
            assert!(!increment_xpool_funded_count(&[uninit_fc_ai]).unwrap());
        }

        // Once initialized on-chain, non-writable or corrupted XPoolFundedCount MUST fail closed!
        {
            let fc_ro_ai = AccountInfo::new(
                &fc_pda,
                false,
                false,
                &mut fc_l,
                &mut fc_buf,
                &prog_owner,
                false,
                0,
            );
            assert_eq!(
                increment_xpool_funded_count(&[fc_ro_ai]).unwrap_err(),
                CoordinationError::XBadConfig.into()
            );
        }
        {
            let mut bad_buf = vec![0xFFu8; XPoolFundedCount::SPACE];
            let mut bad_l = 2_000_000u64;
            let bad_fc_ai = AccountInfo::new(
                &fc_pda,
                false,
                true,
                &mut bad_l,
                &mut bad_buf,
                &prog_owner,
                false,
                0,
            );
            assert_eq!(
                increment_xpool_funded_count(&[bad_fc_ai]).unwrap_err(),
                CoordinationError::XBadConfig.into()
            );
        }

        // Initialized writable XPoolFundedCount increments cleanly to 1.
        {
            let fc_ai = AccountInfo::new(
                &fc_pda,
                false,
                true,
                &mut fc_l,
                &mut fc_buf,
                &prog_owner,
                false,
                0,
            );
            assert!(increment_xpool_funded_count(&[fc_ai]).unwrap());
        }
        // After 1 tracked Funded match, funded_match_count == 1 blocks quiescence-requiring config update!
        {
            let fc_ro_ai = AccountInfo::new(
                &fc_pda,
                false,
                false,
                &mut fc_l,
                &mut fc_buf,
                &prog_owner,
                false,
                0,
            );
            let count = resolve_xpool_funded_count_for_update(&[fc_ro_ai], true).unwrap();
            assert_eq!(count, 1);
            assert_eq!(
                xchain_core::plan_update_xpool_config(
                    pool_core,
                    sf_clear,
                    None,
                    count,
                    true,
                    100_000_000,
                    3_600,
                    900,
                ),
                Err(xchain_core::XChainCoreError::BadConfig)
            );
            assert_eq!(
                xchain_core::plan_update_xpool_config(
                    pool_core, sf_clear, None, count, false, 50_000_000, 3_600, 900,
                ),
                Err(xchain_core::XChainCoreError::BadConfig)
            );
        }

        // Omitting XPoolFundedCount on decrement fails closed (anti-DoS for tracked matches).
        assert_eq!(
            decrement_xpool_funded_count(&[]).unwrap_err(),
            CoordinationError::XBadConfig.into()
        );
        // Decrementing on lock_xtranche / refund_xmatch_nocert restores funded_match_count == 0.
        {
            let fc_ai = AccountInfo::new(
                &fc_pda,
                false,
                true,
                &mut fc_l,
                &mut fc_buf,
                &prog_owner,
                false,
                0,
            );
            decrement_xpool_funded_count(&[fc_ai]).unwrap();
        }
        {
            let fc_ro_ai = AccountInfo::new(
                &fc_pda,
                false,
                false,
                &mut fc_l,
                &mut fc_buf,
                &prog_owner,
                false,
                0,
            );
            let count = resolve_xpool_funded_count_for_update(&[fc_ro_ai], true).unwrap();
            assert_eq!(count, 0);
            assert!(xchain_core::plan_update_xpool_config(
                pool_core, sf_clear, None, count, true, 50_000_000, 3_600, 900,
            )
            .is_ok());
        }
    }

    #[test]
    fn medium1_create_xmatch_remaining_tournament_enforces_high15_regardless_of_order() {
        use super::{validate_create_xmatch_remaining_tournament, Tournament, XPoolFundedCount};
        use anchor_lang::{prelude::AccountInfo, AccountSerialize};

        let prog_owner = crate::ID;
        let tournament_id = 42u64;
        let (t_pda, t_bump) = Pubkey::find_program_address(
            &[b"tournament", &tournament_id.to_le_bytes()],
            &crate::ID,
        );
        let (fc_pda, fc_bump) = Pubkey::find_program_address(&[b"xpool_funded_count"], &crate::ID);

        let fc_state = XPoolFundedCount {
            funded_match_count: 0,
            bump: fc_bump,
        };
        let mut fc_buf = vec![0u8; XPoolFundedCount::SPACE];
        fc_state.try_serialize(&mut &mut fc_buf[..]).unwrap();
        let mut fc_l = 2_000_000u64;

        let make_tournament_buf = |start_time: i64, end_time: i64| -> Vec<u8> {
            let t = Tournament {
                tournament_id,
                authority: Pubkey::new_unique(),
                start_time,
                end_time,
                prize_lamports: 0,
                game_count: 0,
                finalized: false,
                prize_snapshot: 0,
                merkle_root: [0u8; 32],
                bump: t_bump,
            };
            let mut buf = vec![0u8; Tournament::SPACE];
            t.try_serialize(&mut &mut buf[..]).unwrap();
            buf
        };

        let mut active_buf = make_tournament_buf(1_000, 2_000);
        let mut active_l = 2_000_000u64;
        let mut expired_buf = make_tournament_buf(1_000, 1_500);
        let mut expired_l = 2_000_000u64;

        // 1. Reversed order [XPoolFundedCount, ActiveTournament] passes within active window.
        {
            let rem = vec![
                AccountInfo::new(
                    &fc_pda,
                    false,
                    true,
                    &mut fc_l,
                    &mut fc_buf,
                    &prog_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &t_pda,
                    false,
                    false,
                    &mut active_l,
                    &mut active_buf,
                    &prog_owner,
                    false,
                    0,
                ),
            ];
            assert!(
                validate_create_xmatch_remaining_tournament(&rem, tournament_id, 1_500).is_ok()
            );
        }

        // 2. Reversed order [XPoolFundedCount, ExpiredTournament] MUST reject OutsideTournamentWindow (HIGH-15)!
        {
            let rem = vec![
                AccountInfo::new(
                    &fc_pda,
                    false,
                    true,
                    &mut fc_l,
                    &mut fc_buf,
                    &prog_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &t_pda,
                    false,
                    false,
                    &mut expired_l,
                    &mut expired_buf,
                    &prog_owner,
                    false,
                    0,
                ),
            ];
            assert_eq!(
                validate_create_xmatch_remaining_tournament(&rem, tournament_id, 1_501)
                    .unwrap_err(),
                CoordinationError::OutsideTournamentWindow.into()
            );
        }

        // 3. Canonical order [ExpiredTournament, XPoolFundedCount] ALSO rejects OutsideTournamentWindow.
        {
            let rem = vec![
                AccountInfo::new(
                    &t_pda,
                    false,
                    false,
                    &mut expired_l,
                    &mut expired_buf,
                    &prog_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &fc_pda,
                    false,
                    true,
                    &mut fc_l,
                    &mut fc_buf,
                    &prog_owner,
                    false,
                    0,
                ),
            ];
            assert_eq!(
                validate_create_xmatch_remaining_tournament(&rem, tournament_id, 1_501)
                    .unwrap_err(),
                CoordinationError::OutsideTournamentWindow.into()
            );
        }

        // 4. Reversed order [XPoolFundedCount, WrongTournamentPDA] MUST reject XBadConfig.
        {
            let (wrong_pda, _) = Pubkey::find_program_address(
                &[b"tournament", &(tournament_id + 1).to_le_bytes()],
                &crate::ID,
            );
            let rem = vec![
                AccountInfo::new(
                    &fc_pda,
                    false,
                    true,
                    &mut fc_l,
                    &mut fc_buf,
                    &prog_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &wrong_pda,
                    false,
                    false,
                    &mut active_l,
                    &mut active_buf,
                    &prog_owner,
                    false,
                    0,
                ),
            ];
            assert_eq!(
                validate_create_xmatch_remaining_tournament(&rem, tournament_id, 1_500)
                    .unwrap_err(),
                CoordinationError::XBadConfig.into()
            );
        }

        // 5. [XPoolFundedCount] alone (legacy caller without tournament) or empty succeeds.
        assert!(validate_create_xmatch_remaining_tournament(&[], tournament_id, 1_500).is_ok());
        {
            let rem = vec![AccountInfo::new(
                &fc_pda,
                false,
                true,
                &mut fc_l,
                &mut fc_buf,
                &prog_owner,
                false,
                0,
            )];
            assert!(
                validate_create_xmatch_remaining_tournament(&rem, tournament_id, 1_500).is_ok()
            );
        }
    }
}
