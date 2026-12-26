use anchor_lang::prelude::*;

use crate::errors::ShillbotError;
use crate::instructions::set_payout_to::is_forbidden_payout_pubkey;

/// Transfer lamports from a PDA by directly adjusting lamport balances.
///
/// The source account MUST be owned by this program. Direct lamport mutation
/// is only sound on accounts owned by the executing program — the runtime
/// enforces this at exit, and we enforce it explicitly here so the safety
/// contract is part of the function, not caller-discipline.
pub fn transfer_lamports(from: &AccountInfo, to: &AccountInfo, amount: u64) -> Result<()> {
    require!(*from.owner == crate::ID, ShillbotError::InvalidAccountOwner);
    require_keys_neq!(from.key(), to.key(), ShillbotError::InvalidPayoutTarget);
    require!(
        to.is_writable && !to.executable,
        ShillbotError::InvalidPayoutTarget
    );

    let from_lamports = from.lamports();
    let to_lamports = to.lamports();

    let new_from = from_lamports
        .checked_sub(amount)
        .ok_or(ShillbotError::ArithmeticOverflow)?;
    let new_to = to_lamports
        .checked_add(amount)
        .ok_or(ShillbotError::ArithmeticOverflow)?;

    **from.try_borrow_mut_lamports()? = new_from;
    **to.try_borrow_mut_lamports()? = new_to;

    Ok(())
}

/// Returns `true` iff `dest` cannot be credited `amount` lamports by the Solana
/// runtime under any transaction account-lock configuration:
/// - `dest.executable == true` (Agave `demote_program_write_locks` forces
///   `is_writable = false` and rejects `ExecutableLamportChange`),
/// - `dest.key()` is a forbidden builtin/sysvar/program pubkey, or
/// - `dest` is an empty System-owned account whose post-credit balance would be
///   strictly below `zero_byte_rent_floor` (`InsufficientFundsForRent`).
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

/// Resolved credit destination when checking creditability with treasury fallback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CreditDestination {
    Primary,
    TreasuryFallback,
}

/// Resolves whether `amount` lamports should be credited to `primary` or
/// redirected to `treasury` (`F-P0-03` / `S01-P0-01`).
///
/// - If `primary` is intrinsically uncreditable (executable, forbidden builtin/
///   sysvar, or empty System account below `zero_byte_rent_floor`), routes to
///   `treasury` even when Agave demoted `primary.is_writable` to `false`.
/// - If `primary` IS creditable, requires `primary.is_writable` so a malicious
///   permissionless cranker can never strip the write lock on an honest EOA to
///   divert its payout or rent refund to `treasury`.
pub fn resolve_credit_destination(
    primary: &AccountInfo,
    treasury: &AccountInfo,
    amount: u64,
    zero_byte_rent_floor: u64,
) -> Result<CreditDestination> {
    if is_intrinsically_uncreditable(primary, amount, zero_byte_rent_floor) {
        require!(
            treasury.is_writable && !treasury.executable,
            ShillbotError::InvalidPayoutTarget
        );
        return Ok(CreditDestination::TreasuryFallback);
    }
    require!(primary.is_writable, ShillbotError::InvalidPayoutTarget);
    Ok(CreditDestination::Primary)
}

/// Safely closes a program-owned PDA, transferring 100% of its remaining
/// lamports to `dest`, zeroing its data in a scoped borrow, reassigning owner
/// to the System Program, and truncating data length to 0 so Anchor's `exit()`
/// sees `is_closed == true` and skips re-serialization.
pub fn close_pda(from: &AccountInfo, dest: &AccountInfo) -> Result<()> {
    require!(*from.owner == crate::ID, ShillbotError::InvalidAccountOwner);
    require_keys_neq!(from.key(), dest.key(), ShillbotError::InvalidPayoutTarget);
    require!(
        dest.is_writable && !dest.executable,
        ShillbotError::InvalidPayoutTarget
    );

    let lamports = from.lamports();
    let new_dest = dest
        .lamports()
        .checked_add(lamports)
        .ok_or(ShillbotError::ArithmeticOverflow)?;

    // Zero account data in a dedicated borrow scope before resize/assign (Q1 rule).
    {
        from.try_borrow_mut_data()?.fill(0);
    }
    **from.try_borrow_mut_lamports()? = 0;
    **dest.try_borrow_mut_lamports()? = new_dest;

    from.assign(&anchor_lang::system_program::ID);
    from.resize(0)?;

    require!(
        from.lamports() == 0 && from.owner == &anchor_lang::system_program::ID,
        ShillbotError::InvalidTaskState
    );
    Ok(())
}

/// Closes a program-owned PDA to `primary_dest` if creditable, or redirects
/// its remaining lamports (escrow/bond remainder + rent) to `treasury` when
/// `primary_dest` is executable or otherwise intrinsically uncreditable.
pub fn close_pda_with_fallback(
    from: &AccountInfo,
    primary_dest: &AccountInfo,
    treasury: &AccountInfo,
    zero_byte_rent_floor: u64,
) -> Result<()> {
    match resolve_credit_destination(
        primary_dest,
        treasury,
        from.lamports(),
        zero_byte_rent_floor,
    )? {
        CreditDestination::Primary => close_pda(from, primary_dest),
        CreditDestination::TreasuryFallback => close_pda(from, treasury),
    }
}

/// Host unit-test backing layout matching Solana's BPF `AccountInfo::resize` /
/// `original_data_len` pointer offsets (`*(key - 4) as u32` and `*(data - 8) as u64`)
/// so calling `close_pda` -> `AccountInfo::resize(0)` in native `cargo test` never
/// writes before a heap `Vec<u8>` allocation (which corrupts glibc malloc metadata).
#[cfg(test)]
#[repr(C, align(8))]
pub(crate) struct ResizableAccountBacking {
    _pad: u32,
    original_data_len: u32,
    key: Pubkey,
    owner: Pubkey,
    lamports: u64,
    data_len_prefix: u64,
    data: [u8; 1024],
    init_len: usize,
}

#[cfg(test)]
impl ResizableAccountBacking {
    pub(crate) fn new(key: Pubkey, owner: Pubkey, lamports: u64, payload: &[u8]) -> Self {
        assert!(payload.len() <= 1024, "test payload exceeds backing buffer");
        assert_eq!(
            std::mem::offset_of!(Self, key)
                .checked_sub(std::mem::offset_of!(Self, original_data_len)),
            Some(4)
        );
        assert_eq!(
            std::mem::offset_of!(Self, data)
                .checked_sub(std::mem::offset_of!(Self, data_len_prefix)),
            Some(8)
        );
        let mut data = [0u8; 1024];
        data[..payload.len()].copy_from_slice(payload);
        Self {
            _pad: 0,
            original_data_len: u32::try_from(payload.len()).expect("len fits u32"),
            key,
            owner,
            lamports,
            data_len_prefix: u64::try_from(payload.len()).expect("len fits u64"),
            data,
            init_len: payload.len(),
        }
    }

    pub(crate) fn account_info(&mut self, is_signer: bool, is_writable: bool) -> AccountInfo<'_> {
        let len = self.init_len;
        AccountInfo::new(
            &self.key,
            is_signer,
            is_writable,
            &mut self.lamports,
            &mut self.data[..len],
            &self.owner,
            false,
            0,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ZERO_BYTE_RENT: u64 = 890_880;

    #[test]
    fn f_p0_03_resolve_credit_destination_routes_executable_demoted_to_treasury_and_blocks_ro_grief(
    ) {
        let primary_key = Pubkey::new_unique();
        let treasury_key = Pubkey::new_unique();
        let sys_owner = anchor_lang::system_program::ID;
        let loader_owner = anchor_lang::solana_program::bpf_loader_upgradeable::ID;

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

        // 1) Executable EOA demoted to read-only by Agave (`is_writable: false, executable: true`):
        //    MUST resolve to treasury instead of failing ConstraintMut.
        let mut exec_lamports = 1_141_440u64;
        let mut exec_data = vec![0u8; 36];
        let exec_info = AccountInfo::new(
            &primary_key,
            false,
            false,
            &mut exec_lamports,
            &mut exec_data,
            &loader_owner,
            true,
            0,
        );
        let dest =
            resolve_credit_destination(&exec_info, &treasury_info, 5_000_000, ZERO_BYTE_RENT)
                .unwrap();
        assert_eq!(dest, CreditDestination::TreasuryFallback);

        // 2) Normal non-executable EOA passed read-only by malicious cranker:
        //    MUST REVERT so a permissionless caller cannot divert an honest user's funds to treasury.
        let mut ro_lamports = 2_000_000u64;
        let mut ro_data = vec![];
        let ro_info = AccountInfo::new(
            &primary_key,
            false,
            false,
            &mut ro_lamports,
            &mut ro_data,
            &sys_owner,
            false,
            0,
        );
        assert!(
            resolve_credit_destination(&ro_info, &treasury_info, 5_000_000, ZERO_BYTE_RENT)
                .is_err()
        );

        // 3) Normal writable EOA resolves to itself.
        let mut ok_lamports = 2_000_000u64;
        let mut ok_data = vec![];
        let ok_info = AccountInfo::new(
            &primary_key,
            false,
            true,
            &mut ok_lamports,
            &mut ok_data,
            &sys_owner,
            false,
            0,
        );
        let dest_ok =
            resolve_credit_destination(&ok_info, &treasury_info, 5_000_000, ZERO_BYTE_RENT)
                .unwrap();
        assert_eq!(dest_ok, CreditDestination::Primary);

        // 4) 0-lamport System account receiving sub-rent amount redirects to treasury.
        let mut empty_lamports = 0u64;
        let mut empty_data = vec![];
        let empty_info = AccountInfo::new(
            &primary_key,
            false,
            false,
            &mut empty_lamports,
            &mut empty_data,
            &sys_owner,
            false,
            0,
        );
        let dest_dust = resolve_credit_destination(
            &empty_info,
            &treasury_info,
            ZERO_BYTE_RENT.saturating_sub(1),
            ZERO_BYTE_RENT,
        )
        .unwrap();
        assert_eq!(dest_dust, CreditDestination::TreasuryFallback);
    }

    #[test]
    fn f_p0_03_close_pda_with_fallback_drains_pda_to_treasury_when_client_is_executable() {
        let pda_key = Pubkey::new_unique();
        let client_key = Pubkey::new_unique();
        let treasury_key = Pubkey::new_unique();
        let prog_owner = crate::ID;
        let sys_owner = anchor_lang::system_program::ID;
        let loader_owner = anchor_lang::solana_program::bpf_loader_upgradeable::ID;

        let mut pda_backing =
            ResizableAccountBacking::new(pda_key, prog_owner, 12_500_000u64, &[0xABu8; 64]);
        let mut client_lamports = 1_141_440u64;
        let mut client_data = vec![0u8; 36];
        let mut treasury_lamports = 3_000_000u64;
        let mut treasury_data = vec![];

        let pda_info = pda_backing.account_info(false, true);
        // Executable client demoted to read-only (`is_writable: false, executable: true`).
        let client_info = AccountInfo::new(
            &client_key,
            false,
            false,
            &mut client_lamports,
            &mut client_data,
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

        close_pda_with_fallback(&pda_info, &client_info, &treasury_info, ZERO_BYTE_RENT).unwrap();
        assert_eq!(pda_info.lamports(), 0);
        assert_eq!(pda_info.owner, &anchor_lang::system_program::ID);
        assert!(pda_info.data_is_empty());
        assert_eq!(client_info.lamports(), 1_141_440);
        assert_eq!(treasury_info.lamports(), 15_500_000);
    }

    #[test]
    fn f_p0_03_all_shillbot_settlement_contexts_accept_executable_readonly_recipients() {
        use crate::instructions::{
            ExpireTask, ExpireTaskBumps, FinalizeTask, FinalizeTaskBumps, ResolveChallenge,
            ResolveChallengeBumps, ResolveChallengeDefault, ResolveChallengeDefaultBumps,
        };
        use crate::state::{Challenge, GlobalState, Task, TaskState};
        use anchor_lang::solana_program::bpf_loader_upgradeable;
        use std::collections::BTreeSet;

        let task_id = 42u64;
        let authority_key = Pubkey::new_unique();
        let treasury_key = Pubkey::new_unique();
        let client_key = Pubkey::new_unique();
        let agent_key = Pubkey::new_unique();
        let challenger_key = Pubkey::new_unique();

        let (task_pda, task_bump) = Pubkey::find_program_address(
            &[b"task", task_id.to_le_bytes().as_ref(), client_key.as_ref()],
            &crate::ID,
        );
        let (challenge_pda, challenge_bump) = Pubkey::find_program_address(
            &[
                b"challenge",
                task_id.to_le_bytes().as_ref(),
                challenger_key.as_ref(),
            ],
            &crate::ID,
        );
        let (global_pda, global_bump) =
            Pubkey::find_program_address(&[b"shillbot_global"], &crate::ID);

        let task = Task {
            task_id,
            client: client_key,
            agent: agent_key,
            state: TaskState::Disputed,
            platform: 0,
            escrow_lamports: 10_000_000,
            content_hash: [0u8; 32],
            content_id_hash: [0u8; 32],
            task_nonce: [0u8; 16],
            composite_score: 1_000_000,
            payment_amount: 9_000_000,
            fee_amount: 500_000,
            deadline: 1_800_000_000,
            submit_margin: 300,
            claim_buffer: 600,
            created_at: 1_765_000_000,
            submitted_at: 1_765_000_100,
            verified_at: 1_765_000_200,
            challenge_deadline: 1_765_003_800,
            attestation_delay_override: 0,
            challenge_window_override: 0,
            verification_timeout_override: 0,
            verification_hash: [0u8; 32],
            requires_approval: 0,
            verification_kind: 1,
            payout_route_kind: 0,
            _reserved: [0u8; 17],
            bump: task_bump,
            payout_to: Pubkey::default(),
        };
        let mut task_data = vec![0u8; Task::SPACE];
        task.try_serialize(&mut &mut task_data[..]).unwrap();

        let challenge = Challenge {
            task_id,
            challenger: challenger_key,
            bond_lamports: 20_000_000,
            is_client_challenge: false,
            created_at: 1_765_000_500,
            resolved: false,
            challenger_won: false,
            task_client: client_key.to_bytes(),
            bump: challenge_bump,
        };
        let mut challenge_data = vec![0u8; Challenge::SPACE];
        challenge
            .try_serialize(&mut &mut challenge_data[..])
            .unwrap();

        let global = GlobalState {
            task_counter: 42,
            authority: authority_key,
            treasury: treasury_key,
            protocol_fee_bps: 500,
            quality_threshold: 500_000,
            challenge_window_seconds: 3_600,
            verification_timeout_seconds: 86_400,
            attestation_delay_seconds: 60,
            staleness_window_seconds: 300,
            max_concurrent_claims: 3,
            challenge_bond_multiplier_bps: 2,
            bond_slash_treasury_bps: 5_000,
            oracle_authority: authority_key,
            paused: false,
            paused_platforms: 0,
            switchboard_feed: Pubkey::new_unique(),
            min_escrow_lamports: 0,
            rate_limit_window_seconds: 3_600,
            max_tasks_per_rate_window: 10,
            dispute_resolution_window_seconds: 604_800,
            devnet_enabled: false,
            _reserved: [0u8; 3],
            bump: global_bump,
        };
        let mut global_data = vec![0u8; GlobalState::SPACE];
        global.try_serialize(&mut &mut global_data[..]).unwrap();

        let prog_owner = crate::ID;
        let sys_owner = anchor_lang::system_program::ID;
        let loader_owner = bpf_loader_upgradeable::ID;

        // 1. FinalizeTask: [task, global_state, agent (exec/RO), client (exec/RO), treasury (mut)]
        {
            let mut t_l = 12_000_000u64;
            let mut t_d = task_data.clone();
            let mut g_l = 2_000_000u64;
            let mut g_d = global_data.clone();
            let mut a_l = 1_141_440u64;
            let mut a_d = vec![1u8; 36];
            let mut c_l = 1_141_440u64;
            let mut c_d = vec![1u8; 36];
            let mut tr_l = 5_000_000u64;
            let mut tr_d = vec![];
            let infos = vec![
                AccountInfo::new(
                    &task_pda,
                    false,
                    true,
                    &mut t_l,
                    &mut t_d,
                    &prog_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &global_pda,
                    false,
                    false,
                    &mut g_l,
                    &mut g_d,
                    &prog_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &agent_key,
                    false,
                    false,
                    &mut a_l,
                    &mut a_d,
                    &loader_owner,
                    true,
                    0,
                ),
                AccountInfo::new(
                    &client_key,
                    false,
                    false,
                    &mut c_l,
                    &mut c_d,
                    &loader_owner,
                    true,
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
            let mut slice: &[AccountInfo] = &infos;
            let mut bumps = FinalizeTaskBumps::default();
            let mut reallocs = BTreeSet::new();
            assert!(FinalizeTask::try_accounts(
                &crate::ID,
                &mut slice,
                &[],
                &mut bumps,
                &mut reallocs
            )
            .is_ok());
        }

        // 2. ResolveChallenge: [task, challenge, global_state, authority (signer), agent (exec/RO), client (exec/RO), challenger (exec/RO), treasury (mut)]
        {
            let mut t_l = 12_000_000u64;
            let mut t_d = task_data.clone();
            let mut ch_l = 21_500_000u64;
            let mut ch_d = challenge_data.clone();
            let mut g_l = 2_000_000u64;
            let mut g_d = global_data.clone();
            let mut au_l = 1_000_000u64;
            let mut au_d = vec![];
            let mut a_l = 1_141_440u64;
            let mut a_d = vec![1u8; 36];
            let mut c_l = 1_141_440u64;
            let mut c_d = vec![1u8; 36];
            let mut chl_l = 1_141_440u64;
            let mut chl_d = vec![1u8; 36];
            let mut tr_l = 5_000_000u64;
            let mut tr_d = vec![];
            let infos = vec![
                AccountInfo::new(
                    &task_pda,
                    false,
                    true,
                    &mut t_l,
                    &mut t_d,
                    &prog_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &challenge_pda,
                    false,
                    true,
                    &mut ch_l,
                    &mut ch_d,
                    &prog_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &global_pda,
                    false,
                    false,
                    &mut g_l,
                    &mut g_d,
                    &prog_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &authority_key,
                    true,
                    false,
                    &mut au_l,
                    &mut au_d,
                    &sys_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &agent_key,
                    false,
                    false,
                    &mut a_l,
                    &mut a_d,
                    &loader_owner,
                    true,
                    0,
                ),
                AccountInfo::new(
                    &client_key,
                    false,
                    false,
                    &mut c_l,
                    &mut c_d,
                    &loader_owner,
                    true,
                    0,
                ),
                AccountInfo::new(
                    &challenger_key,
                    false,
                    false,
                    &mut chl_l,
                    &mut chl_d,
                    &loader_owner,
                    true,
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
            let mut slice: &[AccountInfo] = &infos;
            let mut bumps = ResolveChallengeBumps::default();
            let mut reallocs = BTreeSet::new();
            assert!(ResolveChallenge::try_accounts(
                &crate::ID,
                &mut slice,
                &[],
                &mut bumps,
                &mut reallocs
            )
            .is_ok());
        }

        // 3. ResolveChallengeDefault: [task, challenge, global_state, agent (exec/RO), client (exec/RO), challenger (exec/RO), treasury (mut)]
        {
            let mut t_l = 12_000_000u64;
            let mut t_d = task_data.clone();
            let mut ch_l = 21_500_000u64;
            let mut ch_d = challenge_data;
            let mut g_l = 2_000_000u64;
            let mut g_d = global_data.clone();
            let mut a_l = 1_141_440u64;
            let mut a_d = vec![1u8; 36];
            let mut c_l = 1_141_440u64;
            let mut c_d = vec![1u8; 36];
            let mut chl_l = 1_141_440u64;
            let mut chl_d = vec![1u8; 36];
            let mut tr_l = 5_000_000u64;
            let mut tr_d = vec![];
            let infos = vec![
                AccountInfo::new(
                    &task_pda,
                    false,
                    true,
                    &mut t_l,
                    &mut t_d,
                    &prog_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &challenge_pda,
                    false,
                    true,
                    &mut ch_l,
                    &mut ch_d,
                    &prog_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &global_pda,
                    false,
                    false,
                    &mut g_l,
                    &mut g_d,
                    &prog_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &agent_key,
                    false,
                    false,
                    &mut a_l,
                    &mut a_d,
                    &loader_owner,
                    true,
                    0,
                ),
                AccountInfo::new(
                    &client_key,
                    false,
                    false,
                    &mut c_l,
                    &mut c_d,
                    &loader_owner,
                    true,
                    0,
                ),
                AccountInfo::new(
                    &challenger_key,
                    false,
                    false,
                    &mut chl_l,
                    &mut chl_d,
                    &loader_owner,
                    true,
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
            let mut slice: &[AccountInfo] = &infos;
            let mut bumps = ResolveChallengeDefaultBumps::default();
            let mut reallocs = BTreeSet::new();
            assert!(ResolveChallengeDefault::try_accounts(
                &crate::ID,
                &mut slice,
                &[],
                &mut bumps,
                &mut reallocs
            )
            .is_ok());
        }

        // 4. ExpireTask: [task, global_state, client (exec/RO)]
        {
            let mut t_l = 12_000_000u64;
            let mut t_d = task_data;
            let mut g_l = 2_000_000u64;
            let mut g_d = global_data;
            let mut c_l = 1_141_440u64;
            let mut c_d = vec![1u8; 36];
            let infos = vec![
                AccountInfo::new(
                    &task_pda,
                    false,
                    true,
                    &mut t_l,
                    &mut t_d,
                    &prog_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &global_pda,
                    false,
                    false,
                    &mut g_l,
                    &mut g_d,
                    &prog_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &client_key,
                    false,
                    false,
                    &mut c_l,
                    &mut c_d,
                    &loader_owner,
                    true,
                    0,
                ),
            ];
            let mut slice: &[AccountInfo] = &infos;
            let mut bumps = ExpireTaskBumps::default();
            let mut reallocs = BTreeSet::new();
            assert!(ExpireTask::try_accounts(
                &crate::ID,
                &mut slice,
                &[],
                &mut bumps,
                &mut reallocs
            )
            .is_ok());
        }
    }

    #[test]
    fn transfer_lamports_rejects_foreign_owned_source_regression_69f048d7() {
        let from_key = Pubkey::new_unique();
        let to_key = Pubkey::new_unique();
        let foreign_owner = anchor_lang::system_program::ID;
        let sys_owner = anchor_lang::system_program::ID;

        let mut from_lamports = 5_000_000u64;
        let mut from_data = vec![];
        let mut to_lamports = 1_000_000u64;
        let mut to_data = vec![];

        let from_info = AccountInfo::new(
            &from_key,
            false,
            true,
            &mut from_lamports,
            &mut from_data,
            &foreign_owner,
            false,
            0,
        );
        let to_info = AccountInfo::new(
            &to_key,
            false,
            true,
            &mut to_lamports,
            &mut to_data,
            &sys_owner,
            false,
            0,
        );

        let err = transfer_lamports(&from_info, &to_info, 1_000_000)
            .expect_err("transfer_lamports must reject source account not owned by shillbot");
        assert_eq!(
            err,
            anchor_lang::error::Error::from(ShillbotError::InvalidAccountOwner)
        );
        assert_eq!(from_info.lamports(), 5_000_000);
        assert_eq!(to_info.lamports(), 1_000_000);
    }

    #[test]
    fn task_instructions_reject_spoofed_non_pda_task_account_regression_bb73c1db() {
        use crate::instructions::{
            ExpireTask, ExpireTaskBumps, FinalizeTask, FinalizeTaskBumps, ResolveChallenge,
            ResolveChallengeBumps,
        };
        use crate::state::{Challenge, GlobalState, Task, TaskState};
        use std::collections::BTreeSet;

        let task_id = 77u64;
        let authority_key = Pubkey::new_unique();
        let treasury_key = Pubkey::new_unique();
        let client_key = Pubkey::new_unique();
        let agent_key = Pubkey::new_unique();
        let challenger_key = Pubkey::new_unique();

        // Spoofed keypair address (NOT derived from [b"task", task_id, client]).
        let spoofed_task_key = Pubkey::new_unique();
        let (_, real_task_bump) = Pubkey::find_program_address(
            &[b"task", task_id.to_le_bytes().as_ref(), client_key.as_ref()],
            &crate::ID,
        );
        let (challenge_pda, challenge_bump) = Pubkey::find_program_address(
            &[
                b"challenge",
                task_id.to_le_bytes().as_ref(),
                challenger_key.as_ref(),
            ],
            &crate::ID,
        );
        let (global_pda, global_bump) =
            Pubkey::find_program_address(&[b"shillbot_global"], &crate::ID);

        let task = Task {
            task_id,
            client: client_key,
            agent: agent_key,
            state: TaskState::Disputed,
            platform: 0,
            escrow_lamports: 10_000_000,
            content_hash: [0u8; 32],
            content_id_hash: [0u8; 32],
            task_nonce: [0u8; 16],
            composite_score: 1_000_000,
            payment_amount: 9_000_000,
            fee_amount: 500_000,
            deadline: 1_800_000_000,
            submit_margin: 300,
            claim_buffer: 600,
            created_at: 1_765_000_000,
            submitted_at: 1_765_000_100,
            verified_at: 1_765_000_200,
            challenge_deadline: 1_765_003_800,
            attestation_delay_override: 0,
            challenge_window_override: 0,
            verification_timeout_override: 0,
            verification_hash: [0u8; 32],
            requires_approval: 0,
            verification_kind: 1,
            payout_route_kind: 0,
            _reserved: [0u8; 17],
            bump: real_task_bump,
            payout_to: Pubkey::default(),
        };
        let mut task_data = vec![0u8; Task::SPACE];
        task.try_serialize(&mut &mut task_data[..]).unwrap();

        let challenge = Challenge {
            task_id,
            challenger: challenger_key,
            bond_lamports: 20_000_000,
            is_client_challenge: false,
            created_at: 1_765_000_500,
            resolved: false,
            challenger_won: false,
            task_client: client_key.to_bytes(),
            bump: challenge_bump,
        };
        let mut challenge_data = vec![0u8; Challenge::SPACE];
        challenge
            .try_serialize(&mut &mut challenge_data[..])
            .unwrap();

        let global = GlobalState {
            task_counter: 77,
            authority: authority_key,
            treasury: treasury_key,
            protocol_fee_bps: 500,
            quality_threshold: 500_000,
            challenge_window_seconds: 3_600,
            verification_timeout_seconds: 86_400,
            attestation_delay_seconds: 60,
            staleness_window_seconds: 300,
            max_concurrent_claims: 3,
            challenge_bond_multiplier_bps: 2,
            bond_slash_treasury_bps: 5_000,
            oracle_authority: authority_key,
            paused: false,
            paused_platforms: 0,
            switchboard_feed: Pubkey::new_unique(),
            min_escrow_lamports: 0,
            rate_limit_window_seconds: 3_600,
            max_tasks_per_rate_window: 10,
            dispute_resolution_window_seconds: 604_800,
            devnet_enabled: false,
            _reserved: [0u8; 3],
            bump: global_bump,
        };
        let mut global_data = vec![0u8; GlobalState::SPACE];
        global.try_serialize(&mut &mut global_data[..]).unwrap();

        let prog_owner = crate::ID;
        let sys_owner = anchor_lang::system_program::ID;

        // 1. ExpireTask rejects spoofed non-PDA task account.
        {
            let mut t_l = 12_000_000u64;
            let mut t_d = task_data.clone();
            let mut g_l = 2_000_000u64;
            let mut g_d = global_data.clone();
            let mut c_l = 2_000_000u64;
            let mut c_d = vec![];
            let infos = vec![
                AccountInfo::new(
                    &spoofed_task_key,
                    false,
                    true,
                    &mut t_l,
                    &mut t_d,
                    &prog_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &global_pda,
                    false,
                    false,
                    &mut g_l,
                    &mut g_d,
                    &prog_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &client_key,
                    false,
                    true,
                    &mut c_l,
                    &mut c_d,
                    &sys_owner,
                    false,
                    0,
                ),
            ];
            let mut slice: &[AccountInfo] = &infos;
            let mut bumps = ExpireTaskBumps::default();
            let mut reallocs = BTreeSet::new();
            let err =
                ExpireTask::try_accounts(&crate::ID, &mut slice, &[], &mut bumps, &mut reallocs)
                    .err()
                    .expect("ExpireTask must reject non-PDA Task account");
            assert_eq!(
                err,
                anchor_lang::error::Error::from(anchor_lang::error::ErrorCode::ConstraintSeeds)
                    .with_account_name("task")
            );
        }

        // 2. FinalizeTask rejects spoofed non-PDA task account.
        {
            let mut t_l = 12_000_000u64;
            let mut t_d = task_data.clone();
            let mut g_l = 2_000_000u64;
            let mut g_d = global_data.clone();
            let mut a_l = 2_000_000u64;
            let mut a_d = vec![];
            let mut c_l = 2_000_000u64;
            let mut c_d = vec![];
            let mut tr_l = 5_000_000u64;
            let mut tr_d = vec![];
            let infos = vec![
                AccountInfo::new(
                    &spoofed_task_key,
                    false,
                    true,
                    &mut t_l,
                    &mut t_d,
                    &prog_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &global_pda,
                    false,
                    false,
                    &mut g_l,
                    &mut g_d,
                    &prog_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &agent_key, false, true, &mut a_l, &mut a_d, &sys_owner, false, 0,
                ),
                AccountInfo::new(
                    &client_key,
                    false,
                    true,
                    &mut c_l,
                    &mut c_d,
                    &sys_owner,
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
            let mut slice: &[AccountInfo] = &infos;
            let mut bumps = FinalizeTaskBumps::default();
            let mut reallocs = BTreeSet::new();
            let err =
                FinalizeTask::try_accounts(&crate::ID, &mut slice, &[], &mut bumps, &mut reallocs)
                    .err()
                    .expect("FinalizeTask must reject non-PDA Task account");
            assert_eq!(
                err,
                anchor_lang::error::Error::from(anchor_lang::error::ErrorCode::ConstraintSeeds)
                    .with_account_name("task")
            );
        }

        // 3. ResolveChallenge rejects spoofed non-PDA task account.
        {
            let mut t_l = 12_000_000u64;
            let mut t_d = task_data;
            let mut ch_l = 22_000_000u64;
            let mut ch_d = challenge_data;
            let mut g_l = 2_000_000u64;
            let mut g_d = global_data;
            let mut au_l = 5_000_000u64;
            let mut au_d = vec![];
            let mut a_l = 2_000_000u64;
            let mut a_d = vec![];
            let mut c_l = 2_000_000u64;
            let mut c_d = vec![];
            let mut cr_l = 2_000_000u64;
            let mut cr_d = vec![];
            let mut tr_l = 5_000_000u64;
            let mut tr_d = vec![];
            let infos = vec![
                AccountInfo::new(
                    &spoofed_task_key,
                    false,
                    true,
                    &mut t_l,
                    &mut t_d,
                    &prog_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &challenge_pda,
                    false,
                    true,
                    &mut ch_l,
                    &mut ch_d,
                    &prog_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &global_pda,
                    false,
                    false,
                    &mut g_l,
                    &mut g_d,
                    &prog_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &authority_key,
                    true,
                    false,
                    &mut au_l,
                    &mut au_d,
                    &sys_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &agent_key, false, true, &mut a_l, &mut a_d, &sys_owner, false, 0,
                ),
                AccountInfo::new(
                    &client_key,
                    false,
                    true,
                    &mut c_l,
                    &mut c_d,
                    &sys_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &challenger_key,
                    false,
                    true,
                    &mut cr_l,
                    &mut cr_d,
                    &sys_owner,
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
            let mut slice: &[AccountInfo] = &infos;
            let mut bumps = ResolveChallengeBumps::default();
            let mut reallocs = BTreeSet::new();
            let err = ResolveChallenge::try_accounts(
                &crate::ID,
                &mut slice,
                &[],
                &mut bumps,
                &mut reallocs,
            )
            .err()
            .expect("ResolveChallenge must reject non-PDA Task account");
            assert_eq!(
                err,
                anchor_lang::error::Error::from(anchor_lang::error::ErrorCode::ConstraintSeeds)
                    .with_account_name("task")
            );
        }
    }

    #[test]
    fn finalize_and_resolve_challenge_reject_wrong_treasury_regression_33c9ecf9() {
        use crate::instructions::{
            FinalizeTask, FinalizeTaskBumps, ResolveChallenge, ResolveChallengeBumps,
        };
        use crate::state::{Challenge, GlobalState, Task, TaskState};
        use std::collections::BTreeSet;

        let task_id = 88u64;
        let authority_key = Pubkey::new_unique();
        let real_treasury = Pubkey::new_unique();
        let attacker_treasury = Pubkey::new_unique();
        let client_key = Pubkey::new_unique();
        let agent_key = Pubkey::new_unique();
        let challenger_key = Pubkey::new_unique();

        let (task_pda, task_bump) = Pubkey::find_program_address(
            &[b"task", task_id.to_le_bytes().as_ref(), client_key.as_ref()],
            &crate::ID,
        );
        let (challenge_pda, challenge_bump) = Pubkey::find_program_address(
            &[
                b"challenge",
                task_id.to_le_bytes().as_ref(),
                challenger_key.as_ref(),
            ],
            &crate::ID,
        );
        let (global_pda, global_bump) =
            Pubkey::find_program_address(&[b"shillbot_global"], &crate::ID);

        let task = Task {
            task_id,
            client: client_key,
            agent: agent_key,
            state: TaskState::Disputed,
            platform: 0,
            escrow_lamports: 10_000_000,
            content_hash: [0u8; 32],
            content_id_hash: [0u8; 32],
            task_nonce: [0u8; 16],
            composite_score: 1_000_000,
            payment_amount: 9_000_000,
            fee_amount: 500_000,
            deadline: 1_800_000_000,
            submit_margin: 300,
            claim_buffer: 600,
            created_at: 1_765_000_000,
            submitted_at: 1_765_000_100,
            verified_at: 1_765_000_200,
            challenge_deadline: 1_765_003_800,
            attestation_delay_override: 0,
            challenge_window_override: 0,
            verification_timeout_override: 0,
            verification_hash: [0u8; 32],
            requires_approval: 0,
            verification_kind: 1,
            payout_route_kind: 0,
            _reserved: [0u8; 17],
            bump: task_bump,
            payout_to: Pubkey::default(),
        };
        let mut task_data = vec![0u8; Task::SPACE];
        task.try_serialize(&mut &mut task_data[..]).unwrap();

        let challenge = Challenge {
            task_id,
            challenger: challenger_key,
            bond_lamports: 20_000_000,
            is_client_challenge: false,
            created_at: 1_765_000_500,
            resolved: false,
            challenger_won: false,
            task_client: client_key.to_bytes(),
            bump: challenge_bump,
        };
        let mut challenge_data = vec![0u8; Challenge::SPACE];
        challenge
            .try_serialize(&mut &mut challenge_data[..])
            .unwrap();

        let global = GlobalState {
            task_counter: 88,
            authority: authority_key,
            treasury: real_treasury,
            protocol_fee_bps: 500,
            quality_threshold: 500_000,
            challenge_window_seconds: 3_600,
            verification_timeout_seconds: 86_400,
            attestation_delay_seconds: 60,
            staleness_window_seconds: 300,
            max_concurrent_claims: 3,
            challenge_bond_multiplier_bps: 2,
            bond_slash_treasury_bps: 5_000,
            oracle_authority: authority_key,
            paused: false,
            paused_platforms: 0,
            switchboard_feed: Pubkey::new_unique(),
            min_escrow_lamports: 0,
            rate_limit_window_seconds: 3_600,
            max_tasks_per_rate_window: 10,
            dispute_resolution_window_seconds: 604_800,
            devnet_enabled: false,
            _reserved: [0u8; 3],
            bump: global_bump,
        };
        let mut global_data = vec![0u8; GlobalState::SPACE];
        global.try_serialize(&mut &mut global_data[..]).unwrap();

        let prog_owner = crate::ID;
        let sys_owner = anchor_lang::system_program::ID;

        // 1. FinalizeTask rejects attacker_treasury != global_state.treasury with NotAuthority.
        {
            let mut t_l = 12_000_000u64;
            let mut t_d = task_data.clone();
            let mut g_l = 2_000_000u64;
            let mut g_d = global_data.clone();
            let mut a_l = 2_000_000u64;
            let mut a_d = vec![];
            let mut c_l = 2_000_000u64;
            let mut c_d = vec![];
            let mut tr_l = 5_000_000u64;
            let mut tr_d = vec![];
            let infos = vec![
                AccountInfo::new(
                    &task_pda,
                    false,
                    true,
                    &mut t_l,
                    &mut t_d,
                    &prog_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &global_pda,
                    false,
                    false,
                    &mut g_l,
                    &mut g_d,
                    &prog_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &agent_key, false, true, &mut a_l, &mut a_d, &sys_owner, false, 0,
                ),
                AccountInfo::new(
                    &client_key,
                    false,
                    true,
                    &mut c_l,
                    &mut c_d,
                    &sys_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &attacker_treasury,
                    false,
                    true,
                    &mut tr_l,
                    &mut tr_d,
                    &sys_owner,
                    false,
                    0,
                ),
            ];
            let mut slice: &[AccountInfo] = &infos;
            let mut bumps = FinalizeTaskBumps::default();
            let mut reallocs = BTreeSet::new();
            let err =
                FinalizeTask::try_accounts(&crate::ID, &mut slice, &[], &mut bumps, &mut reallocs)
                    .err()
                    .expect("FinalizeTask must reject wrong treasury");
            assert_eq!(
                err,
                anchor_lang::error::Error::from(ShillbotError::NotAuthority)
                    .with_account_name("treasury")
            );
        }

        // 2. ResolveChallenge rejects attacker_treasury != global_state.treasury with NotAuthority.
        {
            let mut t_l = 12_000_000u64;
            let mut t_d = task_data;
            let mut ch_l = 22_000_000u64;
            let mut ch_d = challenge_data;
            let mut g_l = 2_000_000u64;
            let mut g_d = global_data;
            let mut au_l = 5_000_000u64;
            let mut au_d = vec![];
            let mut a_l = 2_000_000u64;
            let mut a_d = vec![];
            let mut c_l = 2_000_000u64;
            let mut c_d = vec![];
            let mut cr_l = 2_000_000u64;
            let mut cr_d = vec![];
            let mut tr_l = 5_000_000u64;
            let mut tr_d = vec![];
            let infos = vec![
                AccountInfo::new(
                    &task_pda,
                    false,
                    true,
                    &mut t_l,
                    &mut t_d,
                    &prog_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &challenge_pda,
                    false,
                    true,
                    &mut ch_l,
                    &mut ch_d,
                    &prog_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &global_pda,
                    false,
                    false,
                    &mut g_l,
                    &mut g_d,
                    &prog_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &authority_key,
                    true,
                    false,
                    &mut au_l,
                    &mut au_d,
                    &sys_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &agent_key, false, true, &mut a_l, &mut a_d, &sys_owner, false, 0,
                ),
                AccountInfo::new(
                    &client_key,
                    false,
                    true,
                    &mut c_l,
                    &mut c_d,
                    &sys_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &challenger_key,
                    false,
                    true,
                    &mut cr_l,
                    &mut cr_d,
                    &sys_owner,
                    false,
                    0,
                ),
                AccountInfo::new(
                    &attacker_treasury,
                    false,
                    true,
                    &mut tr_l,
                    &mut tr_d,
                    &sys_owner,
                    false,
                    0,
                ),
            ];
            let mut slice: &[AccountInfo] = &infos;
            let mut bumps = ResolveChallengeBumps::default();
            let mut reallocs = BTreeSet::new();
            let err = ResolveChallenge::try_accounts(
                &crate::ID,
                &mut slice,
                &[],
                &mut bumps,
                &mut reallocs,
            )
            .err()
            .expect("ResolveChallenge must reject wrong treasury");
            assert_eq!(
                err,
                anchor_lang::error::Error::from(ShillbotError::NotAuthority)
                    .with_account_name("treasury")
            );
        }
    }
}
