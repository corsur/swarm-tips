use anchor_lang::prelude::*;

use crate::errors::ShillbotError;
use crate::events::TaskExpired;
use crate::state::{AgentState, GlobalState, Task};
use crate::transfers::{close_pda, is_intrinsically_uncreditable};

/// Upper bound on `remaining_accounts` inspected during `expire_task` (Anchor Rule 2).
const MAX_EXPIRE_REMAINING_ACCOUNTS: usize = 4;

/// Permissionless crank: anyone can call after deadline (Open/Claimed) or
/// T+verification_timeout verification timeout (Submitted). Returns escrow +
/// rent to client (or treasury fallback via `remaining_accounts` when client is
/// executable / uncreditable, `F-P0-03`).
///
/// When expiring a Claimed task, the agent's AgentState account must be passed
/// as `remaining_accounts[0]` (mut) so `claimed_count` can be decremented.
pub fn expire_task(ctx: Context<ExpireTask>) -> Result<()> {
    let clock = Clock::get()?;
    let zero_byte_rent_floor = Rent::get()?.minimum_balance(0);
    let task = &ctx.accounts.task;
    let global = &ctx.accounts.global_state;
    let state_at_expiry = task.state;

    // Checks + refund plan via `shillbot-core`.
    let plan = shillbot_core::plan_expire(
        task.to_core_state(),
        global.to_core_params(),
        clock.unix_timestamp,
    )
    .map_err(|err| error!(ShillbotError::from(err)))?;
    let task_info = ctx.accounts.task.to_account_info();
    require!(
        plan.escrow_to_client <= task_info.lamports(),
        ShillbotError::PaymentExceedsEscrow
    );
    let client_info = ctx.accounts.client.to_account_info();
    let close_dest = resolve_expire_close_destination(
        &client_info,
        &global.treasury,
        ctx.remaining_accounts,
        task_info.lamports(),
        zero_byte_rent_floor,
    )?;

    // Effects: if task was Claimed, decrement the agent's claim count.
    if plan.decrement_agent_claimed_count {
        decrement_agent_claim_count(ctx.remaining_accounts, ctx.program_id, &task.agent)?;
    }

    let task_id = task.task_id;
    let platform = task.platform;

    // Interactions: close task PDA (returns escrow + rent atomically to `close_dest`).
    match close_dest {
        ExpireCloseDestination::Client => close_pda(&task_info, &client_info)?,
        ExpireCloseDestination::RemainingTreasury(idx) => {
            close_pda(&task_info, &ctx.remaining_accounts[idx])?;
        }
    }

    emit!(TaskExpired {
        task_id,
        state_at_expiry: state_at_expiry as u8,
        platform,
    });

    Ok(())
}

/// Destination selector for `expire_task` PDA closure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExpireCloseDestination {
    Client,
    RemainingTreasury(usize),
}

/// Resolves the close destination for `expire_task`:
/// - When `client` is creditable, requires `client.is_writable` and closes directly to `client`
///   (preserving the 3-account ABI with zero extra accounts needed).
/// - When `client` is executable / forbidden / sub-rent uncreditable (`F-P0-03`), locates the
///   writable, non-executable `global.treasury` account in `remaining_accounts`.
pub(crate) fn resolve_expire_close_destination(
    client: &AccountInfo,
    treasury_key: &Pubkey,
    remaining_accounts: &[AccountInfo],
    total_lamports: u64,
    zero_byte_rent_floor: u64,
) -> Result<ExpireCloseDestination> {
    if !is_intrinsically_uncreditable(client, total_lamports, zero_byte_rent_floor) {
        require!(client.is_writable, ShillbotError::InvalidPayoutTarget);
        return Ok(ExpireCloseDestination::Client);
    }
    require!(
        remaining_accounts.len() <= MAX_EXPIRE_REMAINING_ACCOUNTS,
        ShillbotError::InvalidAccountPairs
    );
    for (idx, acc) in remaining_accounts.iter().enumerate() {
        if acc.key() == *treasury_key && acc.is_writable && !acc.executable {
            return Ok(ExpireCloseDestination::RemainingTreasury(idx));
        }
    }
    Err(error!(ShillbotError::NotAuthority))
}

#[derive(Accounts)]
pub struct ExpireTask<'info> {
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
    /// CHECK: Validated as `task.client`. Emits `writable: true` in the IDL
    /// while omitting `ConstraintMut` in the compiled sBPF runtime so an
    /// executable client demoted by Agave cannot brick task expiry (`F-P0-03` /
    /// `S01-P0-01`); writability is enforced inside the handler whenever
    /// creditable, else `global_state.treasury` is accepted via `remaining_accounts`.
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
    // For Claimed tasks, the agent's AgentState account must be passed
    // as the first remaining_account (mut) so claimed_count can be decremented.
    // If `client` is executable/uncreditable, `global_state.treasury` (mut) may
    // be passed in `remaining_accounts` as the fallback close destination.
}

/// Decrement the agent's concurrent claim count when a Claimed task expires.
/// The canonical writable `AgentState` PDA must be passed as `remaining_accounts[0]` (F1-9).
fn decrement_agent_claim_count(
    remaining_accounts: &[AccountInfo],
    program_id: &Pubkey,
    expected_agent: &Pubkey,
) -> Result<()> {
    let agent_state_info = remaining_accounts
        .first()
        .ok_or(ShillbotError::MissingAgentState)?;

    let (expected_pda, _) =
        Pubkey::find_program_address(&[b"agent_state", expected_agent.as_ref()], program_id);
    require_keys_eq!(
        agent_state_info.key(),
        expected_pda,
        ShillbotError::MissingAgentState
    );
    require!(
        agent_state_info.is_writable,
        ShillbotError::MissingAgentState
    );
    require_keys_eq!(
        *agent_state_info.owner,
        *program_id,
        ShillbotError::InvalidAccountOwner
    );

    let mut data = agent_state_info.try_borrow_mut_data()?;
    let mut agent_state = AgentState::try_deserialize(&mut &data[..])?;

    require!(
        agent_state.agent == *expected_agent,
        ShillbotError::NotTaskAgent
    );
    decrement_claimed_count_saturating(&mut agent_state);

    agent_state.try_serialize(&mut &mut data[..])?;
    Ok(())
}

/// Saturating decrement (matching `emergency_return`) so any historical
/// `AgentState` whose `claimed_count` was previously undercounted before P1-02
/// can never permanently strand a client's escrow on `expire_task` (SF3).
pub(crate) fn decrement_claimed_count_saturating(agent_state: &mut AgentState) {
    agent_state.claimed_count = agent_state.claimed_count.saturating_sub(1);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn serialize_agent_state(state: &AgentState) -> Vec<u8> {
        let mut buf = vec![0u8; AgentState::SPACE];
        state
            .try_serialize(&mut &mut buf[..])
            .expect("AgentState serialization must succeed");
        buf
    }

    #[test]
    fn expire_task_decrement_saturates_at_zero_for_legacy_undercount() {
        let mut state = AgentState {
            agent: Pubkey::new_unique(),
            claimed_count: 2,
            total_completed: 0,
            total_earned: 0,
            total_score_sum: 0,
            total_tasks_claimed: 2,
            total_challenges_lost: 0,
            last_strike_at: 0,
            bump: 255,
        };

        decrement_claimed_count_saturating(&mut state);
        assert_eq!(state.claimed_count, 1);

        decrement_claimed_count_saturating(&mut state);
        assert_eq!(state.claimed_count, 0);

        // Pre-P1-02 undercounted account at 0 must saturate instead of stranding escrow.
        decrement_claimed_count_saturating(&mut state);
        assert_eq!(state.claimed_count, 0);
    }

    #[test]
    fn f1_9_decrement_agent_claim_count_validates_canonical_pda_writable_and_owner() {
        let program_id = crate::ID;
        let agent = Pubkey::new_unique();
        let (canonical_pda, bump) =
            Pubkey::find_program_address(&[b"agent_state", agent.as_ref()], &program_id);
        let state = AgentState {
            agent,
            claimed_count: 2,
            total_completed: 0,
            total_earned: 0,
            total_score_sum: 0,
            total_tasks_claimed: 2,
            total_challenges_lost: 0,
            last_strike_at: 0,
            bump,
        };

        // 1) Missing remaining_accounts -> MissingAgentState
        assert_eq!(
            decrement_agent_claim_count(&[], &program_id, &agent).unwrap_err(),
            ShillbotError::MissingAgentState.into()
        );

        // 2) Wrong (non-canonical) PDA key -> MissingAgentState
        let fake_pda = Pubkey::new_unique();
        let mut lamports = 1_000_000u64;
        let mut fake_data = serialize_agent_state(&state);
        let fake_info = AccountInfo::new(
            &fake_pda,
            false,
            true,
            &mut lamports,
            &mut fake_data,
            &program_id,
            false,
            0,
        );
        assert_eq!(
            decrement_agent_claim_count(std::slice::from_ref(&fake_info), &program_id, &agent)
                .unwrap_err(),
            ShillbotError::MissingAgentState.into()
        );

        // 3) Canonical PDA marked read-only -> MissingAgentState
        let mut ro_lamports = 1_000_000u64;
        let mut ro_data = serialize_agent_state(&state);
        let ro_info = AccountInfo::new(
            &canonical_pda,
            false,
            false,
            &mut ro_lamports,
            &mut ro_data,
            &program_id,
            false,
            0,
        );
        assert_eq!(
            decrement_agent_claim_count(std::slice::from_ref(&ro_info), &program_id, &agent)
                .unwrap_err(),
            ShillbotError::MissingAgentState.into()
        );

        // 4) Canonical writable PDA owned by wrong program -> InvalidAccountOwner
        let wrong_owner = anchor_lang::system_program::ID;
        let mut bad_owner_lamports = 1_000_000u64;
        let mut bad_owner_data = serialize_agent_state(&state);
        let bad_owner_info = AccountInfo::new(
            &canonical_pda,
            false,
            true,
            &mut bad_owner_lamports,
            &mut bad_owner_data,
            &wrong_owner,
            false,
            0,
        );
        assert_eq!(
            decrement_agent_claim_count(std::slice::from_ref(&bad_owner_info), &program_id, &agent)
                .unwrap_err(),
            ShillbotError::InvalidAccountOwner.into()
        );

        // 5) Canonical writable program-owned PDA succeeds and persists decremented claimed_count.
        let mut ok_lamports = 1_000_000u64;
        let mut ok_data = serialize_agent_state(&state);
        {
            let ok_info = AccountInfo::new(
                &canonical_pda,
                false,
                true,
                &mut ok_lamports,
                &mut ok_data,
                &program_id,
                false,
                0,
            );
            assert!(decrement_agent_claim_count(
                std::slice::from_ref(&ok_info),
                &program_id,
                &agent
            )
            .is_ok());
        }
        let updated = AgentState::try_deserialize(&mut &ok_data[..]).unwrap();
        assert_eq!(updated.claimed_count, 1);
    }

    #[test]
    fn f_p0_03_resolve_expire_close_destination_handles_executable_client_and_blocks_ro_grief() {
        use anchor_lang::solana_program::bpf_loader_upgradeable;

        const ZERO_BYTE_RENT: u64 = 890_880;
        let client_key = Pubkey::new_unique();
        let treasury_key = Pubkey::new_unique();
        let sys_owner = anchor_lang::system_program::ID;
        let loader_owner = bpf_loader_upgradeable::ID;

        let mut treasury_lamports = 5_000_000u64;
        let mut treasury_data = vec![];
        let treasury_info = AccountInfo::new(
            &treasury_key,
            false,
            true,
            &mut treasury_lamports,
            &mut treasury_data,
            &sys_owner,
            false,
            0,
        );

        // 1. Executable client demoted to read-only -> resolves to remaining_accounts treasury.
        let mut exec_lamports = 1_141_440u64;
        let mut exec_data = vec![1u8; 36];
        let exec_client = AccountInfo::new(
            &client_key,
            false,
            false,
            &mut exec_lamports,
            &mut exec_data,
            &loader_owner,
            true,
            0,
        );
        assert!(resolve_expire_close_destination(
            &exec_client,
            &treasury_key,
            &[],
            12_000_000,
            ZERO_BYTE_RENT
        )
        .is_err());
        assert_eq!(
            resolve_expire_close_destination(
                &exec_client,
                &treasury_key,
                std::slice::from_ref(&treasury_info),
                12_000_000,
                ZERO_BYTE_RENT
            )
            .unwrap(),
            ExpireCloseDestination::RemainingTreasury(0)
        );

        // 2. Normal non-executable client passed read-only -> MUST REVERT (anti-grief).
        let mut ro_lamports = 2_000_000u64;
        let mut ro_data = vec![];
        let ro_client = AccountInfo::new(
            &client_key,
            false,
            false,
            &mut ro_lamports,
            &mut ro_data,
            &sys_owner,
            false,
            0,
        );
        assert!(resolve_expire_close_destination(
            &ro_client,
            &treasury_key,
            std::slice::from_ref(&treasury_info),
            12_000_000,
            ZERO_BYTE_RENT
        )
        .is_err());

        // 3. Normal writable client -> resolves directly to Client with empty remaining_accounts.
        let mut ok_lamports = 2_000_000u64;
        let mut ok_data = vec![];
        let ok_client = AccountInfo::new(
            &client_key,
            false,
            true,
            &mut ok_lamports,
            &mut ok_data,
            &sys_owner,
            false,
            0,
        );
        assert_eq!(
            resolve_expire_close_destination(
                &ok_client,
                &treasury_key,
                &[],
                12_000_000,
                ZERO_BYTE_RENT
            )
            .unwrap(),
            ExpireCloseDestination::Client
        );
    }
}
