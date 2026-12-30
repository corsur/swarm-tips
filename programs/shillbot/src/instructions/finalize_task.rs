use anchor_lang::prelude::*;

use crate::errors::ShillbotError;
use crate::events::TaskFinalized;
use crate::state::{AgentState, GlobalState, Task, TaskState};
use crate::transfers::{close_pda_with_fallback, is_intrinsically_uncreditable, transfer_lamports};

/// Upper bound on `remaining_accounts` inspected during settlement (Anchor Rule 2).
pub(crate) const MAX_SETTLE_REMAINING_ACCOUNTS: usize = 8;

/// Permissionless crank: anyone can call after the challenge deadline passes.
/// Releases payment to agent, fee to treasury, remainder + rent to client (or
/// treasury fallback when an untrusted recipient is executable / uncreditable).
///
/// Uses the payment and fee amounts stored on the task at verification time,
/// rather than recomputing from current GlobalState parameters. This prevents
/// parameter-change bricking (S-03): if protocol_fee_bps or quality_threshold
/// change between verify and finalize, the stored values are still valid.
pub fn finalize_task(ctx: Context<FinalizeTask>) -> Result<()> {
    let clock = Clock::get()?;
    let zero_byte_rent_floor = Rent::get()?.minimum_balance(0);
    let task = &ctx.accounts.task;
    // Checks + settlement split plan via `shillbot-core`.
    let plan = shillbot_core::plan_finalize(
        task.to_core_state(),
        ctx.accounts.global_state.to_core_params(),
        clock.unix_timestamp,
        true,
    )
    .map_err(|err| error!(ShillbotError::from(err)))?;
    let payment_amount = plan.to_agent;
    let fee_amount = plan.to_treasury;
    let remainder = plan.to_client;
    let agent_ai = ctx.accounts.agent.to_account_info();
    let payout_target = validate_payout_recipient_with_rent_floor(
        &agent_ai,
        task,
        ctx.remaining_accounts,
        payment_amount,
        zero_byte_rent_floor,
    )?;
    // Effects
    let task_id = task.task_id;
    let task_agent = task.agent;
    let composite_score = task.composite_score;
    let task = &mut ctx.accounts.task;
    task.state = TaskState::from_core(plan.next_task.status)?;
    // Update reputation counters only when payment_amount > 0 — preserves
    // pre-#12 behavior. See `state/agent.rs` "Counter semantics".
    if plan.should_update_agent_stats {
        update_agent_stats(
            ctx.remaining_accounts,
            ctx.program_id,
            &task_agent,
            payment_amount,
            composite_score,
        )?;
    }
    // Interactions: distribute payment and fee, then close task PDA (remainder + rent).
    let treasury_ai = ctx.accounts.treasury.to_account_info();
    let agent_dest = match payout_target {
        ResolvedPayoutTarget::Agent => agent_ai,
        ResolvedPayoutTarget::TreasuryFallback => treasury_ai.clone(),
    };
    distribute_and_close_finalized_task(
        &ctx.accounts.task.to_account_info(),
        &agent_dest,
        &treasury_ai,
        &ctx.accounts.client.to_account_info(),
        payment_amount,
        fee_amount,
        remainder,
        zero_byte_rent_floor,
    )?;
    emit!(TaskFinalized {
        task_id,
        agent: task_agent,
        payment_amount,
        fee_amount,
    });
    Ok(())
}

/// Resolved destination for the agent's payout leg across `finalize_task`,
/// `resolve_challenge`, and `resolve_challenge_default` (`F1-1` / `F-P0-03`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResolvedPayoutTarget {
    /// Credit `ctx.accounts.agent` directly (valid `payout_to`, or `task.agent`
    /// — including when `task.agent` has non-empty data or non-system owner, since
    /// Solana direct lamport credit succeeds for any writable non-executable account).
    Agent,
    /// Redirect the agent's lamports to `ctx.accounts.treasury` when `task.agent`
    /// itself cannot be credited by the Solana runtime (executable account demoted
    /// by Agave `demote_program_write_locks`, forbidden system/program/sysvar
    /// pubkey, or 0-lamport System account receiving below rent exemption),
    /// ensuring a malicious agent can never freeze client escrow refunds, task
    /// rent, treasury fees, or challenger bonds.
    TreasuryFallback,
}

/// Validates that `agent` is the legitimate payout recipient (`task.agent` when
/// `task.payout_to` is unset, `task.payout_to` when active, or `task.agent` as
/// a safe fallback when `task.payout_to` is proven closed/uninitialized via
/// `remaining_accounts`, preventing `InsufficientFundsForRent` or stranded
/// payouts on a closed credit Advance PDA — NEW-HIGH-02).
pub(crate) fn is_valid_payout_destination_info(acc: &AccountInfo, expected_agent: &Pubkey) -> bool {
    if acc.executable || crate::instructions::set_payout_to::is_forbidden_payout_pubkey(&acc.key())
    {
        return false;
    }
    if acc.owner == &anchor_lang::system_program::ID && acc.data_is_empty() {
        return true;
    }
    // Also permit a live `extension-credit` `Advance` vault PDA bound to `expected_agent`.
    if acc.owner == &crate::constants::EXTENSION_CREDIT_PROGRAM_ID
        && acc.data_len() == crate::constants::EXTENSION_CREDIT_ADVANCE_SPACE
    {
        if let Ok(data) = acc.try_borrow_data() {
            let disc = &solana_sha256_hasher::hash(b"account:Advance").to_bytes()[..8];
            if &data[..8] == disc && &data[40..72] == expected_agent.as_ref() {
                return true;
            }
        }
    }
    false
}

pub(crate) fn validate_payout_destination_account(
    acc: &AccountInfo,
    expected_agent: &Pubkey,
) -> Result<()> {
    require!(
        is_valid_payout_destination_info(acc, expected_agent),
        ShillbotError::InvalidPayoutTarget
    );
    Ok(())
}

/// Returns `true` iff a 0-lamport System-owned `payout_to` account may fall
/// back to paying `task.agent` (P2-01):
/// - Always allowed for `PAYOUT_ROUTE_EXTENSION_CREDIT` (`1`) and legacy/unset
///   (`0`) routes (closed Advance PDA recovery).
/// - Blocked for explicit System wallet EOAs (`2`) whenever `payment_amount`
///   covers `zero_byte_rent_floor` (or is 0), preventing an agent from bypassing
///   an immutable EOA payout route by leaving/draining the destination to 0.
/// - Still allowed for `2` when `0 < payment_amount < zero_byte_rent_floor`,
///   which would otherwise fail on Solana with `InsufficientFundsForRent`.
pub(crate) fn can_fallback_on_closed_payout_vault(
    payout_route_kind: u8,
    payment_amount: u64,
    zero_byte_rent_floor: u64,
) -> bool {
    shillbot_core::can_fallback_on_closed_payout_vault(
        payout_route_kind,
        payment_amount,
        zero_byte_rent_floor,
    )
}

/// Determines whether direct lamport credit (`transfer_lamports`) to `task.agent`
/// will succeed in the Solana runtime, or must fall back to `treasury` so a
/// malicious agent can never freeze client escrow, rent, or challenger bonds
/// (`F1-1` / `F-P0-03`).
///
/// If `agent` IS creditable (non-executable, non-forbidden, rent-safe), requires
/// `agent.is_writable` so a malicious permissionless cranker cannot pass an
/// honest EOA read-only to divert its earned payment to `treasury`.
fn classify_task_agent_creditability(
    agent: &AccountInfo,
    payout_amount: u64,
    zero_byte_rent_floor: u64,
) -> Result<ResolvedPayoutTarget> {
    if is_intrinsically_uncreditable(agent, payout_amount, zero_byte_rent_floor) {
        return Ok(ResolvedPayoutTarget::TreasuryFallback);
    }
    require!(agent.is_writable, ShillbotError::InvalidPayoutTarget);
    Ok(ResolvedPayoutTarget::Agent)
}

pub(crate) fn validate_payout_recipient_with_rent_floor(
    agent: &AccountInfo,
    task: &Task,
    remaining_accounts: &[AccountInfo],
    payout_amount: u64,
    zero_byte_rent_floor: u64,
) -> Result<ResolvedPayoutTarget> {
    require!(
        remaining_accounts.len() <= MAX_SETTLE_REMAINING_ACCOUNTS,
        ShillbotError::InvalidAccountPairs
    );
    // F1-1: When the agent receives 0 lamports, skip recipient validation
    // completely so a malicious agent can never freeze client refunds, task
    // rent, treasury fees, or challenger bonds.
    if payout_amount == 0 {
        return Ok(ResolvedPayoutTarget::Agent);
    }
    if task.payout_to == Pubkey::default() || task.payout_to == task.agent {
        require!(agent.key() == task.agent, ShillbotError::NotTaskAgent);
        return classify_task_agent_creditability(agent, payout_amount, zero_byte_rent_floor);
    }
    if agent.key() == task.payout_to {
        validate_payout_destination_account(agent, &task.agent)?;
        require!(
            agent.is_writable
                && !is_intrinsically_uncreditable(agent, payout_amount, zero_byte_rent_floor),
            ShillbotError::InvalidPayoutTarget
        );
        return Ok(ResolvedPayoutTarget::Agent);
    }
    if agent.key() == task.agent {
        let allow_closed_vault_fallback = can_fallback_on_closed_payout_vault(
            task.payout_route_kind,
            payout_amount,
            zero_byte_rent_floor,
        );
        let payout_vault_closed_or_invalid = remaining_accounts.iter().any(|acc| {
            acc.key() == task.payout_to
                && ((allow_closed_vault_fallback
                    && acc.lamports() == 0
                    && acc.owner == &anchor_lang::system_program::ID
                    && acc.data_is_empty())
                    || !is_valid_payout_destination_info(acc, &task.agent))
        });
        require!(payout_vault_closed_or_invalid, ShillbotError::NotTaskAgent);
        return classify_task_agent_creditability(agent, payout_amount, zero_byte_rent_floor);
    }
    Err(error!(ShillbotError::NotTaskAgent))
}

/// If an AgentState account is passed in `remaining_accounts`, increment
/// `total_completed`, `total_earned`, and `total_score_sum`. This is optional
/// — callers that don't care about agent stats can omit it.
///
/// Each silent-skip path emits a `msg!` with the reason so the off-chain
/// indexer can detect "the orchestrator forgot to pass AgentState" cases —
/// pre-fix, those failures were invisible in logs.
pub(crate) fn update_agent_stats(
    remaining_accounts: &[AccountInfo],
    program_id: &Pubkey,
    expected_agent: &Pubkey,
    payment_amount: u64,
    composite_score: u64,
) -> Result<()> {
    require!(
        remaining_accounts.len() <= MAX_SETTLE_REMAINING_ACCOUNTS,
        ShillbotError::InvalidAccountPairs
    );
    if remaining_accounts.is_empty() {
        msg!("update_agent_stats: skipped — no remaining_accounts passed (caller did not include AgentState)");
        return Ok(());
    }
    for agent_state_info in remaining_accounts {
        if agent_state_info.owner != program_id || !agent_state_info.is_writable {
            continue;
        }
        let mut data = agent_state_info.try_borrow_mut_data()?;
        let mut agent_state = match AgentState::try_deserialize(&mut &data[..]) {
            Ok(s) => s,
            Err(_) => continue,
        };
        if agent_state.agent != *expected_agent {
            continue;
        }

        let next_agent = shillbot_core::apply_agent_completion_stats(
            agent_state.to_core_state(),
            payment_amount,
            composite_score,
        )
        .map_err(|err| error!(ShillbotError::from(err)))?;
        agent_state.total_completed = next_agent.total_completed;
        agent_state.total_earned = next_agent.total_earned;
        agent_state.total_score_sum = next_agent.total_score_sum;

        agent_state.try_serialize(&mut &mut data[..])?;
        return Ok(());
    }
    msg!(
        "update_agent_stats: skipped — no matching AgentState for {} in remaining_accounts",
        expected_agent
    );
    Ok(())
}

/// Transfer payment to agent (or treasury fallback) and fee to treasury, then
/// close the task PDA (transferring remainder + rent to client, or treasury
/// fallback when client is executable/uncreditable).
#[allow(clippy::too_many_arguments)]
fn distribute_and_close_finalized_task(
    task_info: &AccountInfo,
    agent_dest: &AccountInfo,
    treasury_info: &AccountInfo,
    client_info: &AccountInfo,
    payment: u64,
    fee: u64,
    remainder: u64,
    zero_byte_rent_floor: u64,
) -> Result<()> {
    // Precondition: total distributed <= task account lamports
    let total_distributed = payment
        .checked_add(fee)
        .ok_or(ShillbotError::ArithmeticOverflow)?
        .checked_add(remainder)
        .ok_or(ShillbotError::ArithmeticOverflow)?;
    require!(
        total_distributed <= task_info.lamports(),
        ShillbotError::PaymentExceedsEscrow
    );

    if payment > 0 {
        transfer_lamports(task_info, agent_dest, payment)?;
    }
    if fee > 0 {
        transfer_lamports(task_info, treasury_info, fee)?;
    }
    // Remainder + task rent are swept atomically on PDA close (fallback to treasury
    // if `client` is executable or otherwise uncreditable — F-P0-03 / S01-P0-01).
    close_pda_with_fallback(task_info, client_info, treasury_info, zero_byte_rent_floor)
}

#[derive(Accounts)]
pub struct FinalizeTask<'info> {
    #[account(
        mut,
        seeds = [
            b"task",
            task.task_id.to_le_bytes().as_ref(),
            task.client.as_ref(),
        ],
        bump = task.bump,
    )]
    pub task: Account<'info, Task>,
    #[account(
        seeds = [b"shillbot_global"],
        bump = global_state.bump,
    )]
    pub global_state: Account<'info, GlobalState>,
    /// CHECK: Payment recipient (C2 — extension-credit routing). Emits
    /// `writable: true` in the IDL so standard Anchor clients request a write
    /// lock for normal EOAs, while omitting `ConstraintMut` in the compiled
    /// sBPF runtime so Agave `demote_program_write_locks` on executable accounts
    /// cannot abort `try_accounts()` (`F-P0-03` / `S01-P0-01`); writability is
    /// enforced inside the handler whenever creditable and paid > 0.
    #[cfg_attr(
        feature = "idl-build",
        account(
            mut,
            constraint = agent.key() == task.agent || (task.payout_to != Pubkey::default() && agent.key() == task.payout_to) @ ShillbotError::NotTaskAgent,
        )
    )]
    #[cfg_attr(
        not(feature = "idl-build"),
        account(
            constraint = agent.key() == task.agent || (task.payout_to != Pubkey::default() && agent.key() == task.payout_to) @ ShillbotError::NotTaskAgent,
        )
    )]
    pub agent: UncheckedAccount<'info>,
    /// CHECK: Validated as `task.client`. Emits `writable: true` in the IDL
    /// while omitting `ConstraintMut` in the compiled sBPF runtime so an
    /// executable client demoted by Agave cannot freeze agent payment or task
    /// rent (`F-P0-03`); writability is enforced inside the handler whenever
    /// creditable, else routed to `treasury`.
    #[cfg_attr(
        feature = "idl-build",
        account(
            mut,
            constraint = client.key() == task.client @ ShillbotError::NotTaskClient,
        )
    )]
    #[cfg_attr(
        not(feature = "idl-build"),
        account(
            constraint = client.key() == task.client @ ShillbotError::NotTaskClient,
        )
    )]
    pub client: UncheckedAccount<'info>,
    /// CHECK: Treasury account for protocol fees and executable-recipient fallback.
    /// Validated against `GlobalState.treasury`.
    #[account(
        mut,
        constraint = treasury.key() == global_state.treasury @ ShillbotError::NotAuthority,
    )]
    pub treasury: UncheckedAccount<'info>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{
        PAYOUT_ROUTE_EXTENSION_CREDIT, PAYOUT_ROUTE_SYSTEM_WALLET, PAYOUT_ROUTE_UNSET_OR_LEGACY,
    };

    fn sample_task_with_route(
        agent: Pubkey,
        payout_to: Pubkey,
        payout_route_kind: u8,
        payment_amount: u64,
    ) -> Task {
        Task {
            task_id: 1,
            client: Pubkey::new_unique(),
            agent,
            state: TaskState::Verified,
            platform: 0,
            escrow_lamports: 10_000_000,
            content_hash: [1u8; 32],
            content_id_hash: [2u8; 32],
            task_nonce: [3u8; 16],
            composite_score: 1_000_000,
            payment_amount,
            fee_amount: 0,
            deadline: 100_000,
            submit_margin: 600,
            claim_buffer: 1_200,
            created_at: 100,
            submitted_at: 200,
            verified_at: 300,
            challenge_deadline: 400,
            attestation_delay_override: 0,
            challenge_window_override: 0,
            verification_timeout_override: 0,
            verification_hash: [4u8; 32],
            requires_approval: 0,
            verification_kind: 0,
            payout_route_kind,
            _reserved: [0u8; 17],
            bump: 255,
            payout_to,
        }
    }

    #[test]
    fn closed_vault_fallback_blocks_explicit_system_wallet_when_payment_covers_rent() {
        let zero_byte_rent: u64 = 890_880;
        let agent_key = Pubkey::new_unique();
        let payout_to_key = Pubkey::new_unique();
        let sys_owner = anchor_lang::system_program::ID;

        let mut agent_lamports = 2_000_000u64;
        let mut agent_data = vec![];
        let agent_info = AccountInfo::new(
            &agent_key,
            false,
            true,
            &mut agent_lamports,
            &mut agent_data,
            &sys_owner,
            false,
            0,
        );

        let mut zero_dest_lamports = 0u64;
        let mut zero_dest_data = vec![];
        let zero_dest_info = AccountInfo::new(
            &payout_to_key,
            false,
            false,
            &mut zero_dest_lamports,
            &mut zero_dest_data,
            &sys_owner,
            false,
            0,
        );

        // Explicit System EOA route with payment >= zero-byte rent: fallback to task.agent MUST be rejected (P2-01).
        let explicit_task = sample_task_with_route(
            agent_key,
            payout_to_key,
            PAYOUT_ROUTE_SYSTEM_WALLET,
            5_000_000,
        );
        assert!(validate_payout_recipient_with_rent_floor(
            &agent_info,
            &explicit_task,
            std::slice::from_ref(&zero_dest_info),
            explicit_task.payment_amount,
            zero_byte_rent,
        )
        .is_err());

        // Paying the explicit 0-lamport System EOA directly succeeds when passed writable.
        let mut zero_dest_writable_lamports = 0u64;
        let mut zero_dest_writable_data = vec![];
        let zero_dest_writable_info = AccountInfo::new(
            &payout_to_key,
            false,
            true,
            &mut zero_dest_writable_lamports,
            &mut zero_dest_writable_data,
            &sys_owner,
            false,
            0,
        );
        assert_eq!(
            validate_payout_recipient_with_rent_floor(
                &zero_dest_writable_info,
                &explicit_task,
                &[],
                explicit_task.payment_amount,
                zero_byte_rent,
            )
            .unwrap(),
            ResolvedPayoutTarget::Agent
        );
        // Passing a valid non-executable payout_to read-only MUST fail (no silent redirect).
        assert!(validate_payout_recipient_with_rent_floor(
            &zero_dest_info,
            &explicit_task,
            &[],
            explicit_task.payment_amount,
            zero_byte_rent,
        )
        .is_err());

        // Explicit System EOA route with sub-rent payment (0 < payment < rent_floor): fallback allowed to avoid bricking.
        let dust_task = sample_task_with_route(
            agent_key,
            payout_to_key,
            PAYOUT_ROUTE_SYSTEM_WALLET,
            zero_byte_rent.saturating_sub(1),
        );
        assert_eq!(
            validate_payout_recipient_with_rent_floor(
                &agent_info,
                &dust_task,
                std::slice::from_ref(&zero_dest_info),
                dust_task.payment_amount,
                zero_byte_rent,
            )
            .unwrap(),
            ResolvedPayoutTarget::Agent
        );

        // F1-5: When task.payment_amount is below rent_floor (e.g. 0), but combined
        // escrow_to_agent + bond_to_agent >= rent_floor, closed-vault fallback on
        // an explicit System EOA route MUST be rejected!
        let combined_payout = dust_task.payment_amount.saturating_add(5_000_000);
        assert!(validate_payout_recipient_with_rent_floor(
            &agent_info,
            &dust_task,
            std::slice::from_ref(&zero_dest_info),
            combined_payout,
            zero_byte_rent,
        )
        .is_err());

        // Extension-credit Advance PDA route closed to 0 lamports: fallback to task.agent allowed.
        let credit_task = sample_task_with_route(
            agent_key,
            payout_to_key,
            PAYOUT_ROUTE_EXTENSION_CREDIT,
            5_000_000,
        );
        assert_eq!(
            validate_payout_recipient_with_rent_floor(
                &agent_info,
                &credit_task,
                std::slice::from_ref(&zero_dest_info),
                credit_task.payment_amount,
                zero_byte_rent,
            )
            .unwrap(),
            ResolvedPayoutTarget::Agent
        );

        // Legacy pre-upgrade task (payout_route_kind == 0) closed to 0 lamports: fallback preserved.
        let legacy_task = sample_task_with_route(
            agent_key,
            payout_to_key,
            PAYOUT_ROUTE_UNSET_OR_LEGACY,
            5_000_000,
        );
        assert_eq!(
            validate_payout_recipient_with_rent_floor(
                &agent_info,
                &legacy_task,
                std::slice::from_ref(&zero_dest_info),
                legacy_task.payment_amount,
                zero_byte_rent,
            )
            .unwrap(),
            ResolvedPayoutTarget::Agent
        );
    }

    #[test]
    fn f1_1_zero_payout_skips_validation_and_allocated_or_assigned_agent_never_freezes_escrow() {
        let zero_byte_rent: u64 = 890_880;
        let agent_key = Pubkey::new_unique();
        let sys_owner = anchor_lang::system_program::ID;
        let other_program = Pubkey::new_unique();

        // 1) Malicious agent called SystemProgram::allocate(agent, 1) -> data_len == 1.
        let mut alloc_lamports = 2_000_000u64;
        let mut alloc_data = vec![0u8; 1];
        let alloc_agent_info = AccountInfo::new(
            &agent_key,
            false,
            true,
            &mut alloc_lamports,
            &mut alloc_data,
            &sys_owner,
            false,
            0,
        );
        let task = sample_task_with_route(
            agent_key,
            Pubkey::default(),
            PAYOUT_ROUTE_UNSET_OR_LEGACY,
            5_000_000,
        );
        // Direct lamport credit works natively for non-executable allocated accounts.
        assert_eq!(
            validate_payout_recipient_with_rent_floor(
                &alloc_agent_info,
                &task,
                &[],
                5_000_000,
                zero_byte_rent,
            )
            .unwrap(),
            ResolvedPayoutTarget::Agent
        );

        // 2) Malicious agent assigned account to another program (owner != System).
        let mut assigned_lamports = 2_000_000u64;
        let mut assigned_data = vec![1u8; 32];
        let assigned_agent_info = AccountInfo::new(
            &agent_key,
            false,
            true,
            &mut assigned_lamports,
            &mut assigned_data,
            &other_program,
            false,
            0,
        );
        assert_eq!(
            validate_payout_recipient_with_rent_floor(
                &assigned_agent_info,
                &task,
                &[],
                5_000_000,
                zero_byte_rent,
            )
            .unwrap(),
            ResolvedPayoutTarget::Agent
        );

        // 3) Executable agent account redirects agent payout to treasury instead of reverting.
        let mut exec_lamports = 2_000_000u64;
        let mut exec_data = vec![0u8; 36];
        let exec_agent_info = AccountInfo::new(
            &agent_key,
            false,
            true,
            &mut exec_lamports,
            &mut exec_data,
            &other_program,
            true,
            0,
        );
        assert_eq!(
            validate_payout_recipient_with_rent_floor(
                &exec_agent_info,
                &task,
                &[],
                5_000_000,
                zero_byte_rent,
            )
            .unwrap(),
            ResolvedPayoutTarget::TreasuryFallback
        );

        // 4) When payout_amount == 0, validation is skipped completely (even for executable/wrong accounts).
        assert_eq!(
            validate_payout_recipient_with_rent_floor(
                &exec_agent_info,
                &task,
                &[],
                0,
                zero_byte_rent,
            )
            .unwrap(),
            ResolvedPayoutTarget::Agent
        );

        // 5) Drained 0-lamport System account receiving sub-rent payout falls back to treasury.
        let mut empty_lamports = 0u64;
        let mut empty_data = vec![];
        let empty_agent_info = AccountInfo::new(
            &agent_key,
            false,
            true,
            &mut empty_lamports,
            &mut empty_data,
            &sys_owner,
            false,
            0,
        );
        assert_eq!(
            validate_payout_recipient_with_rent_floor(
                &empty_agent_info,
                &task,
                &[],
                zero_byte_rent.saturating_sub(1),
                zero_byte_rent,
            )
            .unwrap(),
            ResolvedPayoutTarget::TreasuryFallback
        );
    }

    #[test]
    fn self_routed_payout_to_agent_never_freezes_existing_on_chain_tasks() {
        let zero_byte_rent: u64 = 890_880;
        let agent_key = Pubkey::new_unique();
        let sys_owner = anchor_lang::system_program::ID;
        let other_program = Pubkey::new_unique();

        // Pre-fix on-chain task where the agent previously set `task.payout_to = task.agent`.
        let self_routed_task =
            sample_task_with_route(agent_key, agent_key, PAYOUT_ROUTE_SYSTEM_WALLET, 5_000_000);

        // 1) Executable agent (even with Agave-demoted `is_writable = false`):
        // MUST resolve to TreasuryFallback instead of reverting.
        let mut exec_lamports = 2_000_000u64;
        let mut exec_data = vec![0u8; 36];
        let exec_agent_info = AccountInfo::new(
            &agent_key,
            false,
            false,
            &mut exec_lamports,
            &mut exec_data,
            &other_program,
            true,
            0,
        );
        assert_eq!(
            validate_payout_recipient_with_rent_floor(
                &exec_agent_info,
                &self_routed_task,
                &[],
                5_000_000,
                zero_byte_rent,
            )
            .unwrap(),
            ResolvedPayoutTarget::TreasuryFallback
        );

        // 2) Drained 0-lamport System agent receiving sub-rent payout:
        // MUST resolve to TreasuryFallback instead of reverting.
        let mut empty_lamports = 0u64;
        let mut empty_data = vec![];
        let empty_agent_info = AccountInfo::new(
            &agent_key,
            false,
            true,
            &mut empty_lamports,
            &mut empty_data,
            &sys_owner,
            false,
            0,
        );
        assert_eq!(
            validate_payout_recipient_with_rent_floor(
                &empty_agent_info,
                &self_routed_task,
                &[],
                zero_byte_rent.saturating_sub(1),
                zero_byte_rent,
            )
            .unwrap(),
            ResolvedPayoutTarget::TreasuryFallback
        );

        // 3) Agent allocated 1 byte (`SystemProgram::allocate(agent, 1)`):
        // Treated identically to `Pubkey::default()` (never reverts on `data_is_empty()`).
        let mut alloc_lamports = 2_000_000u64;
        let mut alloc_data = vec![0u8; 1];
        let alloc_agent_info = AccountInfo::new(
            &agent_key,
            false,
            true,
            &mut alloc_lamports,
            &mut alloc_data,
            &sys_owner,
            false,
            0,
        );
        assert_eq!(
            validate_payout_recipient_with_rent_floor(
                &alloc_agent_info,
                &self_routed_task,
                &[],
                5_000_000,
                zero_byte_rent,
            )
            .unwrap(),
            ResolvedPayoutTarget::Agent
        );

        // 4) Agent reassigned to another program (non-executable, writable):
        // Treated identically to `Pubkey::default()` (never reverts on owner check).
        let mut assigned_lamports = 2_000_000u64;
        let mut assigned_data = vec![1u8; 32];
        let assigned_agent_info = AccountInfo::new(
            &agent_key,
            false,
            true,
            &mut assigned_lamports,
            &mut assigned_data,
            &other_program,
            false,
            0,
        );
        assert_eq!(
            validate_payout_recipient_with_rent_floor(
                &assigned_agent_info,
                &self_routed_task,
                &[],
                5_000_000,
                zero_byte_rent,
            )
            .unwrap(),
            ResolvedPayoutTarget::Agent
        );

        // 5) Honest creditable agent passed read-only MUST still fail (no silent diversion).
        let mut ro_lamports = 2_000_000u64;
        let mut ro_data = vec![];
        let ro_agent_info = AccountInfo::new(
            &agent_key,
            false,
            false,
            &mut ro_lamports,
            &mut ro_data,
            &sys_owner,
            false,
            0,
        );
        assert!(validate_payout_recipient_with_rent_floor(
            &ro_agent_info,
            &self_routed_task,
            &[],
            5_000_000,
            zero_byte_rent,
        )
        .is_err());
    }
}
