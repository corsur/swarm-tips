use anchor_lang::prelude::*;

use crate::errors::ShillbotError;
use crate::events::PayoutRouteSet;
use crate::state::Task;

/// The task's agent sets a payment-routing override (C2 — extension-credit).
/// `finalize_task` (and `resolve_challenge`) will then pay `payout_to` (e.g. a
/// credit splitter vault) instead of the agent wallet, while reputation still
/// accrues to `task.agent`.
///
/// The route is **set once, early, and locked**. This is the binding the
/// extension-credit layer depends on: a backer who fronts an advance and routes
/// the agent's payout to its Advance vault must be able to trust the route stays
/// put through settlement. Two properties enforce that:
///   - **State gate** — allowed only *before the payment is known*
///     (`Claimed | Submitted | Approved`). `Verified` is intentionally excluded:
///     otherwise an agent could observe the computed payout, then flip the route
///     away from the vault before `finalize_task`, defeating recoupment.
///   - **One-shot lock** — once a non-default route is set it cannot be changed.
pub fn set_payout_to(ctx: Context<SetPayoutTo>, payout_to: Pubkey) -> Result<()> {
    let task = &ctx.accounts.task;
    let task_key = task.key();

    // Pure caller + state + one-shot lock + pubkey gate via `shillbot-core`.
    let pubkey_valid =
        validate_payout_target_pubkey(&payout_to, &task_key, &task.client, &task.agent).is_ok();
    let _precheck = shillbot_core::plan_set_payout_to(
        task.to_core_state(),
        ctx.accounts.agent.key() == task.agent,
        pubkey_valid,
        crate::state::PAYOUT_ROUTE_UNSET_OR_LEGACY,
    )
    .map_err(|err| error!(ShillbotError::from(err)))?;

    // When the caller also passes the `payout_to` AccountInfo as `remaining_accounts[0]`,
    // validate its owner and data layout immediately so invalid non-system targets
    // fail at route-set time rather than settlement time, and pin the route kind
    // (`1 = extension-credit Advance PDA`, `2 = explicit System wallet`, P2-01).
    let route_kind = if let Some(payout_info) = ctx.remaining_accounts.first() {
        require_keys_eq!(
            payout_info.key(),
            payout_to,
            ShillbotError::InvalidPayoutTarget
        );
        crate::instructions::finalize_task::validate_payout_destination_account(
            payout_info,
            &task.agent,
        )?;
        classify_payout_route_kind(&payout_to, payout_info.owner)
    } else {
        classify_payout_route_kind_without_account(&payout_to)
    };
    let next_task = shillbot_core::plan_set_payout_to(
        task.to_core_state(),
        ctx.accounts.agent.key() == task.agent,
        true,
        route_kind,
    )
    .map_err(|err| error!(ShillbotError::from(err)))?;

    // Effects
    let task_id = task.task_id;
    let agent = task.agent;
    let task = &mut ctx.accounts.task;
    task.payout_to = payout_to;
    task.payout_route_kind = next_task.payout_route_kind;

    emit!(PayoutRouteSet {
        task_id,
        agent,
        payout_to,
    });
    Ok(())
}

/// Returns `true` iff `pk` is a valid compressed Edwards25519 curve point
/// (i.e. can be an Ed25519 EOA keypair, never a valid PDA).
///
/// Uses Solana's safe `solana_curve25519::edwards::validate_edwards` wrapper
/// (which dispatches to the native `sol_curve_validate_point` syscall on SBF
/// and `curve25519-dalek` on host) so `programs/shillbot` enforces
/// `#![forbid(unsafe_code)]` (S01-P1-08).
pub(crate) fn is_ed25519_on_curve(pk: &Pubkey) -> bool {
    solana_curve25519::edwards::validate_edwards(&solana_curve25519::edwards::PodEdwardsPoint(
        pk.to_bytes(),
    ))
}

/// Classify a validated destination account into `Task.payout_route_kind`:
/// - `1` (`PAYOUT_ROUTE_EXTENSION_CREDIT`) when owned by `extension-credit`
/// - `2` (`PAYOUT_ROUTE_SYSTEM_WALLET`) ONLY for on-curve System-owned EOAs
/// - `0` (`PAYOUT_ROUTE_UNSET_OR_LEGACY`) for off-curve System-owned PDAs
///   (e.g. a closed Advance PDA that reverted to System Program ownership, SF2).
pub(crate) fn classify_payout_route_kind(payout_to: &Pubkey, owner: &Pubkey) -> u8 {
    if *owner == crate::constants::EXTENSION_CREDIT_PROGRAM_ID {
        crate::state::PAYOUT_ROUTE_EXTENSION_CREDIT
    } else if is_ed25519_on_curve(payout_to) {
        crate::state::PAYOUT_ROUTE_SYSTEM_WALLET
    } else {
        crate::state::PAYOUT_ROUTE_UNSET_OR_LEGACY
    }
}

/// Fallback classification when `set_payout_to` is called without passing the
/// destination AccountInfo in `remaining_accounts[0]`: an Ed25519 on-curve
/// pubkey can never be a PDA (`Advance`), so record it as an explicit System
/// wallet (`2`), while off-curve PDAs remain `0` (legacy/PDA fallback allowed).
pub(crate) fn classify_payout_route_kind_without_account(payout_to: &Pubkey) -> u8 {
    if is_ed25519_on_curve(payout_to) {
        crate::state::PAYOUT_ROUTE_SYSTEM_WALLET
    } else {
        crate::state::PAYOUT_ROUTE_UNSET_OR_LEGACY
    }
}

/// Rejects zero, program IDs, native loaders, builtin programs, and sysvar pubkeys
/// (including every non-executable account whose write lock Agave demotes).
pub(crate) fn is_forbidden_payout_pubkey(pk: &Pubkey) -> bool {
    *pk == Pubkey::default()
        || *pk == crate::ID
        || *pk == crate::constants::EXTENSION_CREDIT_PROGRAM_ID
        || shared::is_agave_reserved_account_bytes(&pk.to_bytes())
}

pub(crate) fn validate_payout_target_pubkey(
    payout_to: &Pubkey,
    task_key: &Pubkey,
    client_key: &Pubkey,
    agent_key: &Pubkey,
) -> Result<()> {
    require!(
        *payout_to != *task_key
            && *payout_to != *client_key
            && *payout_to != *agent_key
            && !is_forbidden_payout_pubkey(payout_to),
        ShillbotError::InvalidPayoutTarget
    );
    Ok(())
}

#[derive(Accounts)]
pub struct SetPayoutTo<'info> {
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
    pub agent: Signer<'info>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use anchor_lang::solana_program::sysvar;
    use std::str::FromStr;

    #[test]
    fn payout_target_rejects_sysvars_programs_task_client_and_agent() {
        let task_key = Pubkey::new_unique();
        let client_key = Pubkey::new_unique();
        let agent_key = Pubkey::new_unique();
        let valid_wallet = Pubkey::new_unique();

        assert!(
            validate_payout_target_pubkey(&valid_wallet, &task_key, &client_key, &agent_key)
                .is_ok()
        );
        assert!(validate_payout_target_pubkey(
            &Pubkey::default(),
            &task_key,
            &client_key,
            &agent_key
        )
        .is_err());
        assert!(
            validate_payout_target_pubkey(&task_key, &task_key, &client_key, &agent_key).is_err()
        );
        assert!(
            validate_payout_target_pubkey(&client_key, &task_key, &client_key, &agent_key).is_err()
        );
        // Self-routing `set_payout_to(task.agent)` MUST be rejected with InvalidPayoutTarget.
        let agent_err =
            validate_payout_target_pubkey(&agent_key, &task_key, &client_key, &agent_key)
                .expect_err("set_payout_to(task.agent) must be rejected");
        assert_eq!(agent_err, error!(ShillbotError::InvalidPayoutTarget));
        assert!(
            validate_payout_target_pubkey(&crate::ID, &task_key, &client_key, &agent_key).is_err()
        );
        assert!(validate_payout_target_pubkey(
            &anchor_lang::system_program::ID,
            &task_key,
            &client_key,
            &agent_key
        )
        .is_err());
        assert!(validate_payout_target_pubkey(
            &sysvar::clock::ID,
            &task_key,
            &client_key,
            &agent_key
        )
        .is_err());
        assert!(validate_payout_target_pubkey(
            &sysvar::instructions::ID,
            &task_key,
            &client_key,
            &agent_key
        )
        .is_err());
        assert!(validate_payout_target_pubkey(
            &sysvar::rent::ID,
            &task_key,
            &client_key,
            &agent_key
        )
        .is_err());
    }

    #[test]
    fn forbidden_payout_pubkey_rejects_all_31_agave_reserved_account_keys() {
        let task_key = Pubkey::new_unique();
        let client_key = Pubkey::new_unique();
        let agent_key = Pubkey::new_unique();

        for &b58 in &shared::AGAVE_RESERVED_ACCOUNT_KEY_B58 {
            let pk = Pubkey::from_str(b58).expect("valid Agave reserved Base58 pubkey");
            assert!(
                is_forbidden_payout_pubkey(&pk),
                "shillbot must reject Agave reserved key {b58}"
            );
            assert!(
                validate_payout_target_pubkey(&pk, &task_key, &client_key, &agent_key).is_err(),
                "validate_payout_target_pubkey must reject Agave reserved key {b58}"
            );
        }

        // Verify existing on-chain tasks pointing at newly-covered reserved keys
        // (e.g. Sysvar1111... and NativeLoader1111...) fail destination validation
        // so Path 2 fallback to task.agent triggers cleanly.
        let sys_owner = anchor_lang::system_program::ID;
        for b58 in [
            "Sysvar1111111111111111111111111111111111111",
            "NativeLoader1111111111111111111111111111111",
            "Feature111111111111111111111111111111111111",
            "Secp256r1SigVerify1111111111111111111111111",
            "StakeConfig11111111111111111111111111111111",
            "ZkTokenProof1111111111111111111111111111111",
            "ZkE1Gama1Proof11111111111111111111111111111",
        ] {
            let pk = Pubkey::from_str(b58).expect("valid reserved key");
            let mut lamports = 1_000_000u64;
            let mut data = vec![];
            let ai = AccountInfo::new(
                &pk,
                false,
                false,
                &mut lamports,
                &mut data,
                &sys_owner,
                false,
                0,
            );
            assert!(
                !crate::instructions::finalize_task::is_valid_payout_destination_info(
                    &ai, &agent_key
                ),
                "is_valid_payout_destination_info must return false for {b58}"
            );
        }
    }

    #[test]
    fn classify_payout_route_kind_distinguishes_advance_pda_closed_pda_and_system_wallet() {
        let (pda, _) = Pubkey::find_program_address(
            &[b"advance", &[1u8; 32], &[2u8; 32]],
            &crate::constants::EXTENSION_CREDIT_PROGRAM_ID,
        );
        assert!(!pda.is_on_curve());

        // An on-curve pubkey (e.g. a System wallet EOA).
        let on_curve = (1u8..=u8::MAX)
            .map(|b| Pubkey::new_from_array([b; 32]))
            .find(Pubkey::is_on_curve)
            .expect("deterministic on-curve pubkey");
        assert!(on_curve.is_on_curve());

        // Active Advance PDA owned by extension-credit -> 1.
        assert_eq!(
            classify_payout_route_kind(&pda, &crate::constants::EXTENSION_CREDIT_PROGRAM_ID),
            crate::state::PAYOUT_ROUTE_EXTENSION_CREDIT
        );
        // On-curve System-owned wallet -> 2.
        assert_eq!(
            classify_payout_route_kind(&on_curve, &anchor_lang::system_program::ID),
            crate::state::PAYOUT_ROUTE_SYSTEM_WALLET
        );
        // Off-curve closed Advance PDA reverted to System Program ownership -> 0 (SF2),
        // preserving the closed-vault fallback in finalize_task.
        assert_eq!(
            classify_payout_route_kind(&pda, &anchor_lang::system_program::ID),
            crate::state::PAYOUT_ROUTE_UNSET_OR_LEGACY
        );

        assert_eq!(
            classify_payout_route_kind_without_account(&pda),
            crate::state::PAYOUT_ROUTE_UNSET_OR_LEGACY
        );
        assert_eq!(
            classify_payout_route_kind_without_account(&on_curve),
            crate::state::PAYOUT_ROUTE_SYSTEM_WALLET
        );
    }
}
