use anchor_lang::prelude::*;
use anchor_lang::system_program;

use crate::errors::ShillbotError;
use crate::events::TaskCreated;
use crate::state::{ClientState, GlobalState, Task, TaskState};

/// Client creates a new task and funds the escrow.
#[allow(clippy::too_many_arguments)]
pub fn create_task(
    ctx: Context<CreateTask>,
    // Client-provided random nonce — the Task PDA seed and the stored `task_id`.
    // Replaces the former global `GlobalState.task_counter` seed, which serialized
    // every create on one account write and forced the orchestrator to predict the
    // PDA off-chain (any concurrent create invalidated the prediction →
    // ConstraintSeeds). A per-client-unique random nonce makes concurrent creates
    // independent. `init` on the Task PDA rejects `(nonce, client)` reuse.
    nonce: u64,
    escrow_lamports: u64,
    content_hash: [u8; 32],
    deadline: i64,
    submit_margin: i64,
    claim_buffer: i64,
    platform: u8,
    attestation_delay_override: u32,
    challenge_window_override: u32,
    verification_timeout_override: u32,
    // requires_approval (D1, 2026-05-07): false = oracle path
    // proceeds directly from Submitted; true = mandatory approval
    // gate (matches v4 #11 behavior). Per-task opt-in; campaign-
    // level UX is in the orchestrator.
    requires_approval: bool,
    // verification_kind (2026-07-07): 0 = OracleMetrics (Switchboard
    // verify_task), 1 = DeterministicAttested (attester-signed
    // verify_task_attested). Kind 1 ↔ the LeanProof platform,
    // bidirectionally enforced below. Wire twin:
    // chain-core::verify_schema::VerificationKind (append-only).
    verification_kind: u8,
) -> Result<()> {
    let now = Clock::get()?.unix_timestamp;
    let client_key = ctx.accounts.client.key();
    let global = &ctx.accounts.global_state;
    // Checks + rate-limit + initial task plan via `shillbot-core`.
    let plan = shillbot_core::plan_create_task(
        global.to_core_params(),
        ctx.accounts.client_state.to_core_rate_state(),
        platform,
        content_hash != [0u8; 32],
        deadline,
        submit_margin,
        claim_buffer,
        escrow_lamports,
        attestation_delay_override,
        challenge_window_override,
        verification_timeout_override,
        requires_approval,
        verification_kind,
        now,
    )
    .map_err(|err| error!(ShillbotError::from(err)))?;
    // Effects: commit rate limit + derive content nonce + init Task PDA (keyed on the
    // client nonce). No global counter — creates don't contend on GlobalState.
    let client_state = &mut ctx.accounts.client_state;
    if client_state.client == Pubkey::default() {
        client_state.client = client_key;
        client_state.bump = ctx.bumps.client_state;
    }
    client_state.window_start_ts = plan.client_rate.window_start_ts;
    client_state.tasks_in_window = plan.client_rate.tasks_in_window;
    client_state.total_tasks_created = plan.client_rate.total_tasks_created;
    // task_id IS the client-provided nonce now — no global counter read/increment,
    // so create_task no longer takes a write lock on GlobalState (creates scale).
    let task_id = nonce;
    let task_nonce = derive_task_nonce(&ctx.accounts.slot_hashes)?;
    init_task_account(
        &mut ctx.accounts.task,
        client_key,
        ctx.bumps.task,
        task_id,
        content_hash,
        task_nonce,
        plan.task,
    )?;
    // Interactions: transfer escrow from client to task PDA.
    transfer_escrow_to_task(&ctx, plan.escrow_inflow)?;
    emit!(TaskCreated {
        task_id,
        client: client_key,
        escrow_lamports,
        deadline,
        task_nonce,
        platform,
    });
    Ok(())
}

/// CPI: transfer `escrow_lamports` from the client wallet into the Task PDA.
fn transfer_escrow_to_task(ctx: &Context<CreateTask>, escrow_lamports: u64) -> Result<()> {
    system_program::transfer(
        CpiContext::new(
            ctx.accounts.system_program.to_account_info(),
            system_program::Transfer {
                from: ctx.accounts.client.to_account_info(),
                to: ctx.accounts.task.to_account_info(),
            },
        ),
        escrow_lamports,
    )
}

/// Validate every input that does not depend on Task / ClientState mutation.
/// Pure check phase — all `require!` lives here.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn validate_create_task_inputs(
    global: &GlobalState,
    platform: u8,
    content_hash: &[u8; 32],
    deadline: i64,
    submit_margin: i64,
    claim_buffer: i64,
    escrow_lamports: u64,
    attestation_delay_override: u32,
    challenge_window_override: u32,
    verification_timeout_override: u32,
    requires_approval: bool,
    verification_kind: u8,
    now: i64,
) -> Result<()> {
    shillbot_core::validate_create_task_inputs(
        global.to_core_params(),
        platform,
        *content_hash != [0u8; 32],
        deadline,
        submit_margin,
        claim_buffer,
        escrow_lamports,
        attestation_delay_override,
        challenge_window_override,
        verification_timeout_override,
        requires_approval,
        verification_kind,
        now,
    )
    .map_err(|err| error!(ShillbotError::from(err)))
}

/// Validate platform-specific invariants (`verification_kind`, `content_hash`,
/// `requires_approval`, minimum escrow, and devnet gating for `OnChainAction` and `LeanProof`).
#[cfg(test)]
pub(crate) fn validate_platform_and_kind(
    platform: u8,
    content_hash: &[u8; 32],
    requires_approval: bool,
    verification_kind: u8,
    devnet_enabled: bool,
    escrow_lamports: u64,
) -> Result<()> {
    shillbot_core::validate_platform_and_kind(
        platform,
        *content_hash != [0u8; 32],
        requires_approval,
        verification_kind,
        devnet_enabled,
        escrow_lamports,
    )
    .map_err(|err| error!(ShillbotError::from(err)))
}

/// Validate per-task timing overrides (`0` = global default) and `S02-F01`
/// timeout ordering (`effective_verification_timeout > effective_attestation_delay + staleness_window`).
#[cfg(test)]
fn validate_timing_overrides(
    global: &GlobalState,
    platform: u8,
    attestation_delay_override: u32,
    challenge_window_override: u32,
    verification_timeout_override: u32,
) -> Result<()> {
    shillbot_core::validate_timing_overrides(
        global.to_core_params(),
        platform,
        attestation_delay_override,
        challenge_window_override,
        verification_timeout_override,
    )
    .map_err(|err| error!(ShillbotError::from(err)))
}

/// Read 16 bytes from the SlotHashes sysvar (offset 8 — past the count
/// prefix) as the task nonce.
///
/// If the sysvar is malformed (truncated below the 24-byte minimum we
/// need), reject the transaction. Pre-fix the handler silently fell back
/// to a zero nonce; that made nonce-collision detection on the client
/// side meaningless.
fn derive_task_nonce(slot_hashes: &AccountInfo) -> Result<[u8; 16]> {
    let data = slot_hashes.data.borrow();
    let start = 8usize;
    let end = start
        .checked_add(16)
        .ok_or(ShillbotError::ArithmeticOverflow)?;
    require!(data.len() >= end, ShillbotError::MalformedSlotHashes);
    let mut task_nonce = [0u8; 16];
    task_nonce.copy_from_slice(&data[start..end]);
    Ok(task_nonce)
}

/// Write the Task PDA's initial field set from `shillbot_core::CoreTaskState`.
fn init_task_account(
    task: &mut Task,
    client: Pubkey,
    bump: u8,
    task_id: u64,
    content_hash: [u8; 32],
    task_nonce: [u8; 16],
    core_task: shillbot_core::CoreTaskState,
) -> Result<()> {
    task.task_id = task_id;
    task.client = client;
    task.agent = Pubkey::default();
    task.state = TaskState::from_core(core_task.status)?;
    task.platform = core_task.platform;
    task.escrow_lamports = core_task.escrow_lamports;
    task.content_hash = content_hash;
    task.content_id_hash = [0u8; 32];
    task.task_nonce = task_nonce;
    task.composite_score = core_task.composite_score;
    task.payment_amount = core_task.payment_amount;
    task.fee_amount = core_task.fee_amount;
    task.deadline = core_task.deadline;
    task.submit_margin = core_task.submit_margin;
    task.claim_buffer = core_task.claim_buffer;
    task.created_at = core_task.created_at;
    task.submitted_at = core_task.submitted_at;
    task.verified_at = core_task.verified_at;
    task.challenge_deadline = core_task.challenge_deadline;
    task.attestation_delay_override = core_task.attestation_delay_override;
    task.challenge_window_override = core_task.challenge_window_override;
    task.verification_timeout_override = core_task.verification_timeout_override;
    task.verification_hash = [0u8; 32];
    task.requires_approval = core_task.requires_approval;
    task.verification_kind = core_task.verification_kind;
    task.payout_route_kind = core_task.payout_route_kind;
    task._reserved = [0u8; 17];
    task.bump = bump;
    Ok(())
}

#[derive(Accounts)]
#[instruction(nonce: u64)]
pub struct CreateTask<'info> {
    // No longer `mut` — create_task doesn't write GlobalState (no counter), so
    // concurrent creates don't serialize on its write lock. Read-only for params.
    #[account(
        seeds = [b"shillbot_global"],
        bump = global_state.bump,
    )]
    pub global_state: Account<'info, GlobalState>,
    #[account(
        init,
        payer = client,
        space = Task::SPACE,
        seeds = [
            b"task",
            nonce.to_le_bytes().as_ref(),
            client.key().as_ref(),
        ],
        bump,
    )]
    pub task: Account<'info, Task>,
    /// Per-client rate-limit + lifetime-counter PDA (Phase 3 blocker #2).
    /// `init_if_needed` is allowed because ClientState holds no escrow
    /// funds — only counters and a timestamp — so a PDA-resurrection
    /// attack on a closed account would gain the attacker nothing.
    #[account(
        init_if_needed,
        payer = client,
        space = ClientState::SPACE,
        seeds = [b"client_state", client.key().as_ref()],
        bump,
    )]
    pub client_state: Account<'info, ClientState>,
    #[account(mut)]
    pub client: Signer<'info>,
    /// CHECK: SlotHashes sysvar for nonce generation.
    #[account(address = anchor_lang::solana_program::sysvar::slot_hashes::id())]
    pub slot_hashes: AccountInfo<'info>,
    pub system_program: Program<'info, System>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_global() -> GlobalState {
        GlobalState {
            task_counter: 0,
            authority: Pubkey::new_unique(),
            treasury: Pubkey::new_unique(),
            protocol_fee_bps: 500,
            quality_threshold: 200_000,
            challenge_window_seconds: 86_400,
            verification_timeout_seconds: 604_800,
            attestation_delay_seconds: 86_400,
            staleness_window_seconds: 86_400,
            max_concurrent_claims: 5,
            challenge_bond_multiplier_bps: 2,
            bond_slash_treasury_bps: 5_000,
            oracle_authority: Pubkey::new_unique(),
            paused: false,
            paused_platforms: 0,
            switchboard_feed: Pubkey::default(),
            min_escrow_lamports: 0,
            rate_limit_window_seconds: 3_600,
            max_tasks_per_rate_window: 100,
            dispute_resolution_window_seconds: 86_400,
            devnet_enabled: false,
            _reserved: [0; 3],
            bump: 255,
        }
    }

    #[test]
    fn lower_timing_overrides_are_gated_strictly_to_onchain_action() {
        let mut global = sample_global();
        let onchain = shared::PlatformType::OnChainAction.discriminant();
        let x_platform = shared::PlatformType::Twitter.discriminant();

        assert!(validate_timing_overrides(&global, onchain, 60, 900, 0).is_ok());
        assert!(validate_timing_overrides(&global, onchain, 59, 900, 0).is_err());
        assert!(validate_timing_overrides(&global, onchain, 60, 899, 0).is_err());

        // Effective attestation delay < 60 via global default must also fail on OnChainAction
        global.attestation_delay_seconds = 30;
        assert!(validate_timing_overrides(&global, onchain, 0, 900, 0).is_err());
        global.attestation_delay_seconds = 86_400;

        assert!(validate_timing_overrides(&global, x_platform, 60, 3_600, 0).is_err());
        assert!(validate_timing_overrides(&global, x_platform, 3_600, 900, 0).is_err());
        assert!(validate_timing_overrides(&global, x_platform, 3_600, 3_600, 0).is_ok());
    }

    #[test]
    fn onchain_action_requires_nonzero_content_hash_and_forbids_approval() {
        let onchain = shared::PlatformType::OnChainAction.discriminant();
        let min_escrow = crate::constants::MIN_CAMPAIGN_ESCROW_LAMPORTS;

        // Kind 1 (DeterministicAttested) allowed on mainnet (devnet_enabled = false) and devnet
        assert!(
            validate_platform_and_kind(onchain, &[0xAB; 32], false, 1, false, min_escrow).is_ok()
        );
        assert!(
            validate_platform_and_kind(onchain, &[0xAB; 32], false, 1, true, min_escrow).is_ok()
        );

        // Kind 0 gated strictly to devnet_enabled
        assert!(
            validate_platform_and_kind(onchain, &[0xAB; 32], false, 0, false, min_escrow).is_err()
        );
        assert!(
            validate_platform_and_kind(onchain, &[0xAB; 32], false, 0, true, min_escrow).is_ok()
        );

        // Content hash != 0, requires_approval == false, escrow >= 5_000_000
        assert!(
            validate_platform_and_kind(onchain, &[0u8; 32], false, 1, false, min_escrow).is_err()
        );
        assert!(
            validate_platform_and_kind(onchain, &[0xAB; 32], true, 1, false, min_escrow).is_err()
        );
        assert!(
            validate_platform_and_kind(onchain, &[0xAB; 32], false, 1, false, min_escrow - 1)
                .is_err()
        );
    }

    #[test]
    fn onchain_action_and_task_deadlines_are_bounded() {
        let global = sample_global();
        let onchain = shared::PlatformType::OnChainAction.discriminant();
        let now = 1_700_000_000i64;
        let max_onchain = now + crate::constants::MAX_ONCHAIN_ACTION_DEADLINE_HORIZON_SECONDS;
        assert!(validate_create_task_inputs(
            &global,
            onchain,
            &[0xAB; 32],
            max_onchain,
            600,
            1_200,
            crate::constants::MIN_CAMPAIGN_ESCROW_LAMPORTS,
            60,
            900,
            0,
            false,
            1,
            now,
        )
        .is_ok());
        assert!(validate_create_task_inputs(
            &global,
            onchain,
            &[0xAB; 32],
            max_onchain + 1,
            600,
            1_200,
            crate::constants::MIN_CAMPAIGN_ESCROW_LAMPORTS,
            60,
            900,
            0,
            false,
            1,
            now,
        )
        .is_err());
    }

    #[test]
    fn derive_task_nonce_rejects_truncated_slot_hashes_regression_69f048d7() {
        let key = anchor_lang::solana_program::sysvar::slot_hashes::ID;
        let owner = anchor_lang::solana_program::sysvar::ID;
        let mut lamports = 1u64;
        let mut short_data = vec![0xAAu8; 23];
        let short_info = AccountInfo::new(
            &key,
            false,
            false,
            &mut lamports,
            &mut short_data,
            &owner,
            false,
            0,
        );
        let err = derive_task_nonce(&short_info)
            .expect_err("truncated SlotHashes (<24 bytes) must return MalformedSlotHashes");
        assert_eq!(
            err,
            anchor_lang::error::Error::from(ShillbotError::MalformedSlotHashes)
        );

        let mut valid_data = vec![0u8; 24];
        for i in 0..16u8 {
            valid_data[8 + i as usize] = i + 1;
        }
        let valid_info = AccountInfo::new(
            &key,
            false,
            false,
            &mut lamports,
            &mut valid_data,
            &owner,
            false,
            0,
        );
        let nonce = derive_task_nonce(&valid_info).unwrap();
        assert_eq!(
            nonce,
            [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16]
        );
    }
}
