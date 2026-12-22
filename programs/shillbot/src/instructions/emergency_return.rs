use anchor_lang::prelude::*;

use crate::errors::ShillbotError;
use crate::events::EmergencyReturn;
use crate::state::{AgentState, GlobalState, Task};
use crate::transfers::{close_pda, close_pda_with_fallback, is_intrinsically_uncreditable};
use crate::MAX_EMERGENCY_RETURN_ACCOUNTS;

/// Authority only. Returns escrow for Open/Claimed tasks.
/// Accepts `[task_account, client_account, ...]` pairs as `remaining_accounts`,
/// followed by required writable canonical `AgentState` PDAs for any `Claimed`
/// tasks (P1-06: omitting or passing a read-only/wrong `AgentState` rejects with
/// `MissingAgentState`) and an optional writable `global_state.treasury` account
/// for executable / intrinsically uncreditable clients (`F-P0-03` / `P1-06`).
pub fn emergency_return(ctx: Context<EmergencyReturnAccounts>) -> Result<()> {
    let global = &ctx.accounts.global_state;

    // Checks: authority is the multisig
    require!(
        ctx.accounts.authority.key() == global.authority,
        ShillbotError::NotAuthority
    );

    // Bounded iteration: limit remaining accounts
    require!(
        ctx.remaining_accounts.len() <= MAX_EMERGENCY_RETURN_ACCOUNTS,
        ShillbotError::InvalidAccountPairs
    );

    let zero_byte_rent_floor = Rent::get()?.minimum_balance(0);
    let accounts = ctx.remaining_accounts;
    let pair_end = split_pair_end(accounts, ctx.program_id, &global.treasury)?;
    let fallback_treasury = find_fallback_treasury(accounts, &global.treasury);

    let pair_accounts = &accounts[..pair_end];
    require!(
        pair_accounts.len().is_multiple_of(2),
        ShillbotError::InvalidAccountPairs
    );
    let pair_count = pair_accounts
        .len()
        .checked_div(2)
        .ok_or(ShillbotError::ArithmeticOverflow)?;

    let mut task_ids: Vec<u64> = Vec::with_capacity(pair_count);

    let mut i: usize = 0;
    while i < pair_count {
        let idx = i.checked_mul(2).ok_or(ShillbotError::ArithmeticOverflow)?;
        let task_info = &pair_accounts[idx];
        let client_idx = idx
            .checked_add(1)
            .ok_or(ShillbotError::ArithmeticOverflow)?;
        let client_info = &pair_accounts[client_idx];

        require!(
            task_info.owner == ctx.program_id && task_info.is_writable,
            ShillbotError::InvalidTaskState
        );

        if let Some((task_id, claimed_agent)) = process_emergency_task(
            task_info,
            client_info,
            fallback_treasury,
            zero_byte_rent_floor,
            i,
        )? {
            if let Some(agent_pubkey) = claimed_agent {
                decrement_agent_claimed_count(accounts, ctx.program_id, &agent_pubkey)?;
            }
            task_ids.push(task_id);
        }

        i = i.checked_add(1).ok_or(ShillbotError::ArithmeticOverflow)?;
    }

    emit!(EmergencyReturn { task_ids });

    Ok(())
}

fn is_agent_state_account(acc: &AccountInfo, program_id: &Pubkey) -> Result<bool> {
    if acc.owner != program_id {
        return Ok(false);
    }
    let data = acc.try_borrow_data()?;
    Ok(data.len() >= 8 && &data[..8] == AgentState::DISCRIMINATOR)
}

fn is_task_account(acc: &AccountInfo, program_id: &Pubkey) -> Result<bool> {
    if acc.owner != program_id {
        return Ok(false);
    }
    let data = acc.try_borrow_data()?;
    Ok(data.len() >= 8 && &data[..8] == Task::DISCRIMINATOR)
}

/// Splits trailing auxiliary accounts (`AgentState` PDAs and an optional
/// fallback `global.treasury`) from the leading `[task, client]` pairs while
/// preserving pairs where `global.treasury` itself is a task's `client`.
pub(crate) fn split_pair_end(
    accounts: &[AccountInfo],
    program_id: &Pubkey,
    treasury_key: &Pubkey,
) -> Result<usize> {
    let mut pair_end = accounts.len();
    let mut peeled_treasury = false;
    while pair_end > 0 {
        let last_idx = pair_end.saturating_sub(1);
        let candidate = &accounts[last_idx];
        if is_agent_state_account(candidate, program_id)? {
            pair_end = last_idx;
            continue;
        }
        if !peeled_treasury
            && candidate.key() == *treasury_key
            && !is_task_account(candidate, program_id)?
        {
            let prev_is_agent_state = if last_idx > 0 {
                is_agent_state_account(&accounts[last_idx.saturating_sub(1)], program_id)?
            } else {
                false
            };
            if !pair_end.is_multiple_of(2) || prev_is_agent_state {
                pair_end = last_idx;
                peeled_treasury = true;
                continue;
            }
        }
        break;
    }
    Ok(pair_end)
}

/// Locates a writable, non-executable `global.treasury` account in `remaining_accounts`
/// to receive redirected lamports when a task's `client` is executable / uncreditable.
pub(crate) fn find_fallback_treasury<'a, 'info>(
    accounts: &'a [AccountInfo<'info>],
    treasury_key: &Pubkey,
) -> Option<&'a AccountInfo<'info>> {
    accounts
        .iter()
        .find(|acc| acc.key() == *treasury_key && acc.is_writable && !acc.executable)
}

/// Validate, close, and return escrow for a single task account.
/// Returns `(task_id, Some(agent))` if a `Claimed` task was processed,
/// `(task_id, None)` if an `Open` task was processed, or `None` if skipped.
pub(crate) fn process_emergency_task(
    task_info: &AccountInfo,
    client_info: &AccountInfo,
    fallback_treasury: Option<&AccountInfo>,
    zero_byte_rent_floor: u64,
    pair_index: usize,
) -> Result<Option<(u64, Option<Pubkey>)>> {
    let data = task_info.try_borrow_data()?;

    if data.len() < Task::SPACE {
        msg!(
            "emergency_return: skipped account at index {} (insufficient data)",
            pair_index
        );
        return Ok(None);
    }

    if &data[..8] != Task::DISCRIMINATOR {
        msg!(
            "emergency_return: skipped account at index {} (discriminator mismatch)",
            pair_index
        );
        return Ok(None);
    }

    let task = match Task::try_deserialize(&mut &data[..]) {
        Ok(t) => t,
        Err(_) => {
            msg!(
                "emergency_return: skipped account at index {} (deserialization failed)",
                pair_index
            );
            return Ok(None);
        }
    };

    let plan = shillbot_core::plan_emergency_return(
        task.to_core_state(),
        true,
        client_info.key() == task.client,
        task_info.lamports(),
    )
    .map_err(|err| error!(ShillbotError::from(err)))?;

    let task_id = task.task_id;
    let claimed_agent = if plan.decrement_agent_claimed_count {
        Some(task.agent)
    } else {
        None
    };
    drop(data);

    require!(
        plan.lamports_to_client == task_info.lamports(),
        ShillbotError::InvalidTaskState
    );

    // Close task via `close_pda_with_fallback` / `close_pda`: zeroes data,
    // transfers ALL lamports to `client` (or to `global.treasury` when `client`
    // is executable / intrinsically uncreditable so Agave write-lock demotion
    // cannot revert with ReadonlyLamportChange, P1-06), reassigns to System,
    // and truncates account data length to 0 (`F1-9`).
    if is_intrinsically_uncreditable(client_info, plan.lamports_to_client, zero_byte_rent_floor) {
        let treasury_info = fallback_treasury.ok_or(ShillbotError::InvalidPayoutTarget)?;
        close_pda_with_fallback(task_info, client_info, treasury_info, zero_byte_rent_floor)?;
    } else {
        require!(client_info.is_writable, ShillbotError::InvalidPayoutTarget);
        close_pda(task_info, client_info)?;
    }

    Ok(Some((task_id, claimed_agent)))
}

/// Decrements `AgentState.claimed_count` when a `Claimed` task is emergency-returned.
/// Requires the canonical writable `AgentState` PDA in `remaining_accounts`
/// (matching `expire_task.rs`, P1-06: returns `MissingAgentState` if omitted,
/// wrong key, or read-only, and `InvalidAccountOwner` if owned by another program).
pub(crate) fn decrement_agent_claimed_count(
    remaining_accounts: &[AccountInfo],
    program_id: &Pubkey,
    expected_agent: &Pubkey,
) -> Result<()> {
    require!(
        *expected_agent != Pubkey::default(),
        ShillbotError::MissingAgentState
    );
    let (expected_pda, _) =
        Pubkey::find_program_address(&[b"agent_state", expected_agent.as_ref()], program_id);
    let agent_state_info = remaining_accounts
        .iter()
        .find(|acc| acc.key() == expected_pda)
        .ok_or(ShillbotError::MissingAgentState)?;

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
    agent_state.claimed_count = agent_state.claimed_count.saturating_sub(1);
    agent_state.try_serialize(&mut &mut data[..])?;
    Ok(())
}

/// Pre-submission states eligible for `emergency_return` (`Open` and `Claimed` only;
/// post-submission states use `expire_task` / `resolve_challenge` so authority cannot
/// confiscate escrow after an agent has submitted work).
#[cfg(test)]
pub(crate) fn is_emergency_returnable_state(state: crate::state::TaskState) -> bool {
    shillbot_core::is_emergency_returnable_status(state.to_core())
}

#[derive(Accounts)]
pub struct EmergencyReturnAccounts<'info> {
    #[account(
        seeds = [b"shillbot_global"],
        bump = global_state.bump,
    )]
    pub global_state: Account<'info, GlobalState>,
    pub authority: Signer<'info>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::TaskState;
    use anchor_lang::solana_program::bpf_loader_upgradeable;

    const ZERO_BYTE_RENT: u64 = 890_880;

    fn sample_task(task_id: u64, client: Pubkey, agent: Pubkey, state: TaskState) -> Task {
        Task {
            task_id,
            client,
            agent,
            state,
            platform: 0,
            escrow_lamports: 10_000_000,
            content_hash: [0u8; 32],
            content_id_hash: [0u8; 32],
            task_nonce: [0u8; 16],
            composite_score: 0,
            payment_amount: 0,
            fee_amount: 0,
            deadline: 1_800_000_000,
            submit_margin: 300,
            claim_buffer: 600,
            created_at: 1_765_000_000,
            submitted_at: 0,
            verified_at: 0,
            challenge_deadline: 0,
            attestation_delay_override: 0,
            challenge_window_override: 0,
            verification_timeout_override: 0,
            verification_hash: [0u8; 32],
            requires_approval: 0,
            verification_kind: 1,
            payout_route_kind: 0,
            _reserved: [0u8; 17],
            bump: 255,
            payout_to: Pubkey::default(),
        }
    }

    fn serialize_task(task: &Task) -> Vec<u8> {
        let mut buf = vec![0u8; Task::SPACE];
        task.try_serialize(&mut &mut buf[..])
            .expect("Task serialization must succeed");
        buf
    }

    fn serialize_agent_state(state: &AgentState) -> Vec<u8> {
        let mut buf = vec![0u8; AgentState::SPACE];
        state
            .try_serialize(&mut &mut buf[..])
            .expect("AgentState serialization must succeed");
        buf
    }

    #[test]
    fn emergency_return_admits_only_open_and_claimed_states() {
        assert!(is_emergency_returnable_state(TaskState::Open));
        assert!(is_emergency_returnable_state(TaskState::Claimed));
        for post_submission in [
            TaskState::Submitted,
            TaskState::Approved,
            TaskState::Verified,
            TaskState::Disputed,
            TaskState::Finalized,
            TaskState::Resolved,
        ] {
            assert!(!is_emergency_returnable_state(post_submission));
        }
    }

    #[test]
    fn p1_06_decrement_agent_claimed_count_requires_canonical_writable_pda() {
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

        // 1) Omitted AgentState -> MissingAgentState (no silent leak)
        assert_eq!(
            decrement_agent_claimed_count(&[], &program_id, &agent).unwrap_err(),
            ShillbotError::MissingAgentState.into()
        );

        // 2) Wrong (non-canonical) PDA -> MissingAgentState
        let fake_pda = Pubkey::new_unique();
        let mut fake_lamports = 1_000_000u64;
        let mut fake_data = serialize_agent_state(&state);
        let fake_info = AccountInfo::new(
            &fake_pda,
            false,
            true,
            &mut fake_lamports,
            &mut fake_data,
            &program_id,
            false,
            0,
        );
        assert_eq!(
            decrement_agent_claimed_count(std::slice::from_ref(&fake_info), &program_id, &agent)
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
            decrement_agent_claimed_count(std::slice::from_ref(&ro_info), &program_id, &agent)
                .unwrap_err(),
            ShillbotError::MissingAgentState.into()
        );

        // 4) Canonical writable PDA owned by wrong program -> InvalidAccountOwner
        let wrong_owner = anchor_lang::system_program::ID;
        let mut bad_lamports = 1_000_000u64;
        let mut bad_data = serialize_agent_state(&state);
        let bad_info = AccountInfo::new(
            &canonical_pda,
            false,
            true,
            &mut bad_lamports,
            &mut bad_data,
            &wrong_owner,
            false,
            0,
        );
        assert_eq!(
            decrement_agent_claimed_count(std::slice::from_ref(&bad_info), &program_id, &agent)
                .unwrap_err(),
            ShillbotError::InvalidAccountOwner.into()
        );

        // 5) Canonical writable program-owned PDA decrements and persists claimed_count.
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
            decrement_agent_claimed_count(std::slice::from_ref(&ok_info), &program_id, &agent)
                .expect("valid canonical AgentState must decrement cleanly");
        }
        let updated = AgentState::try_deserialize(&mut &ok_data[..]).unwrap();
        assert_eq!(updated.claimed_count, 1);
    }

    #[test]
    fn p1_06_process_emergency_task_closes_normal_and_routes_executable_client_to_treasury() {
        let sys_owner = anchor_lang::system_program::ID;
        let loader_owner = bpf_loader_upgradeable::ID;
        let task_key = Pubkey::new_unique();
        let client_key = Pubkey::new_unique();
        let agent_key = Pubkey::new_unique();
        let treasury_key = Pubkey::new_unique();

        // 1) Normal writable client: closes PDA, truncates to 0 bytes (F1-9), returns all lamports.
        {
            let task = sample_task(7, client_key, agent_key, TaskState::Claimed);
            let mut task_lamports = 12_500_000u64;
            let mut task_data = serialize_task(&task);
            let mut client_lamports = 1_000_000u64;
            let mut client_data = vec![];

            let prog_owner = crate::ID;
            let task_info = AccountInfo::new(
                &task_key,
                false,
                true,
                &mut task_lamports,
                &mut task_data,
                &prog_owner,
                false,
                0,
            );
            let client_info = AccountInfo::new(
                &client_key,
                false,
                true,
                &mut client_lamports,
                &mut client_data,
                &sys_owner,
                false,
                0,
            );
            let res = process_emergency_task(&task_info, &client_info, None, ZERO_BYTE_RENT, 0)
                .expect("normal emergency_return must succeed")
                .expect("task must not be skipped");
            assert_eq!(res, (7, Some(agent_key)));
            assert_eq!(task_info.lamports(), 0);
            assert!(task_info.data_is_empty());
            assert_eq!(task_info.owner, &sys_owner);
            assert_eq!(client_info.lamports(), 13_500_000);
        }

        // 2) Executable read-only client: fails without treasury fallback, succeeds with treasury.
        {
            let task = sample_task(8, client_key, Pubkey::default(), TaskState::Open);
            let mut task_lamports = 12_500_000u64;
            let mut task_data = serialize_task(&task);
            let mut exec_lamports = 1_141_440u64;
            let mut exec_data = vec![1u8; 36];
            let mut treasury_lamports = 5_000_000u64;
            let mut treasury_data = vec![];

            let prog_owner = crate::ID;
            let task_info = AccountInfo::new(
                &task_key,
                false,
                true,
                &mut task_lamports,
                &mut task_data,
                &prog_owner,
                false,
                0,
            );
            let exec_client = AccountInfo::new(
                &client_key,
                false,
                false, // Agave demotes executable accounts to read-only
                &mut exec_lamports,
                &mut exec_data,
                &loader_owner,
                true,
                0,
            );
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

            assert_eq!(
                process_emergency_task(&task_info, &exec_client, None, ZERO_BYTE_RENT, 0)
                    .unwrap_err(),
                ShillbotError::InvalidPayoutTarget.into()
            );

            let res = process_emergency_task(
                &task_info,
                &exec_client,
                Some(&treasury_info),
                ZERO_BYTE_RENT,
                0,
            )
            .expect("executable client must route through treasury fallback")
            .expect("task must not be skipped");
            assert_eq!(res, (8, None));
            assert_eq!(task_info.lamports(), 0);
            assert!(task_info.data_is_empty());
            assert_eq!(task_info.owner, &sys_owner);
            assert_eq!(exec_client.lamports(), 1_141_440);
            assert_eq!(treasury_info.lamports(), 17_500_000);
        }

        // 3) Anti-grief: normal creditable client passed read-only MUST revert even if treasury is present.
        {
            let task = sample_task(9, client_key, Pubkey::default(), TaskState::Open);
            let mut task_lamports = 12_500_000u64;
            let mut task_data = serialize_task(&task);
            let mut ro_client_lamports = 2_000_000u64;
            let mut ro_client_data = vec![];
            let mut treasury_lamports = 5_000_000u64;
            let mut treasury_data = vec![];

            let prog_owner = crate::ID;
            let task_info = AccountInfo::new(
                &task_key,
                false,
                true,
                &mut task_lamports,
                &mut task_data,
                &prog_owner,
                false,
                0,
            );
            let ro_client = AccountInfo::new(
                &client_key,
                false,
                false,
                &mut ro_client_lamports,
                &mut ro_client_data,
                &sys_owner,
                false,
                0,
            );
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

            assert_eq!(
                process_emergency_task(
                    &task_info,
                    &ro_client,
                    Some(&treasury_info),
                    ZERO_BYTE_RENT,
                    0,
                )
                .unwrap_err(),
                ShillbotError::InvalidPayoutTarget.into()
            );
        }
    }

    #[test]
    fn p1_06_split_pair_end_handles_trailing_agent_state_and_fallback_treasury_orders() {
        let program_id = crate::ID;
        let sys_owner = anchor_lang::system_program::ID;
        let task_key = Pubkey::new_unique();
        let client_key = Pubkey::new_unique();
        let agent_key = Pubkey::new_unique();
        let treasury_key = Pubkey::new_unique();
        let (agent_pda, bump) =
            Pubkey::find_program_address(&[b"agent_state", agent_key.as_ref()], &program_id);

        let task = sample_task(1, client_key, agent_key, TaskState::Claimed);
        let agent_state = AgentState {
            agent: agent_key,
            claimed_count: 1,
            total_completed: 0,
            total_earned: 0,
            total_score_sum: 0,
            total_tasks_claimed: 1,
            total_challenges_lost: 0,
            last_strike_at: 0,
            bump,
        };

        let mut tl1 = 10_000_000u64;
        let mut td1 = serialize_task(&task);
        let mut cl1 = 1_000_000u64;
        let mut cd1 = vec![];
        let mut trl1 = 5_000_000u64;
        let mut trd1 = vec![];
        let mut agl1 = 1_000_000u64;
        let mut agd1 = serialize_agent_state(&agent_state);

        // [task, client, treasury, agent_state] -> pair_end = 2
        let order_a = vec![
            AccountInfo::new(
                &task_key,
                false,
                true,
                &mut tl1,
                &mut td1,
                &program_id,
                false,
                0,
            ),
            AccountInfo::new(
                &client_key,
                false,
                false,
                &mut cl1,
                &mut cd1,
                &sys_owner,
                true,
                0,
            ),
            AccountInfo::new(
                &treasury_key,
                false,
                true,
                &mut trl1,
                &mut trd1,
                &sys_owner,
                false,
                0,
            ),
            AccountInfo::new(
                &agent_pda,
                false,
                true,
                &mut agl1,
                &mut agd1,
                &program_id,
                false,
                0,
            ),
        ];
        assert_eq!(
            split_pair_end(&order_a, &program_id, &treasury_key).unwrap(),
            2
        );

        // [task, client, agent_state, treasury] -> pair_end = 2
        let mut tl2 = 10_000_000u64;
        let mut td2 = serialize_task(&task);
        let mut cl2 = 1_000_000u64;
        let mut cd2 = vec![];
        let mut trl2 = 5_000_000u64;
        let mut trd2 = vec![];
        let mut agl2 = 1_000_000u64;
        let mut agd2 = serialize_agent_state(&agent_state);
        let order_b = vec![
            AccountInfo::new(
                &task_key,
                false,
                true,
                &mut tl2,
                &mut td2,
                &program_id,
                false,
                0,
            ),
            AccountInfo::new(
                &client_key,
                false,
                false,
                &mut cl2,
                &mut cd2,
                &sys_owner,
                true,
                0,
            ),
            AccountInfo::new(
                &agent_pda,
                false,
                true,
                &mut agl2,
                &mut agd2,
                &program_id,
                false,
                0,
            ),
            AccountInfo::new(
                &treasury_key,
                false,
                true,
                &mut trl2,
                &mut trd2,
                &sys_owner,
                false,
                0,
            ),
        ];
        assert_eq!(
            split_pair_end(&order_b, &program_id, &treasury_key).unwrap(),
            2
        );

        // [task, treasury] (treasury itself IS the task client) -> pair_end = 2
        let mut tl3 = 10_000_000u64;
        let mut td3 = serialize_task(&task);
        let mut trl3 = 5_000_000u64;
        let mut trd3 = vec![];
        let order_c = vec![
            AccountInfo::new(
                &task_key,
                false,
                true,
                &mut tl3,
                &mut td3,
                &program_id,
                false,
                0,
            ),
            AccountInfo::new(
                &treasury_key,
                false,
                true,
                &mut trl3,
                &mut trd3,
                &sys_owner,
                false,
                0,
            ),
        ];
        assert_eq!(
            split_pair_end(&order_c, &program_id, &treasury_key).unwrap(),
            2
        );
    }
}
