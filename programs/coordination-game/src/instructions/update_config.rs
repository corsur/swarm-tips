use anchor_lang::prelude::*;

use crate::errors::CoordinationError;
use crate::events::{AuthorityProposed, AuthorityTransferred, ConfigUpdated};
use crate::instructions::utils::is_forbidden_payout_pubkey;
use crate::state::global_config::{
    GlobalConfig, PendingAuthority, MAX_TREASURY_SPLIT_BPS, MIN_TREASURY_SPLIT_BPS,
};

/// Authority-gated: update GlobalConfig parameters (`CHAIN-10`).
///
/// All Pubkey fields use the "zero-key means skip" convention: if a Pubkey
/// parameter equals `Pubkey::default()` (all zeros), that field is not updated.
///
/// Security invariants (`CHAIN-10`):
/// - Passing a non-zero `new_authority` REVERTS `AuthorityTransferRequiresTwoStep`;
///   governance authority rotation MUST use the 2-step `propose_authority` ->
///   `accept_authority` handshake via the companion `PendingAuthority` PDA.
/// - Updated `treasury` / `matchmaker` MUST pass forbidden-pubkey, key-separation
///   (`treasury != authority`, `matchmaker != authority`, `treasury != matchmaker`),
///   and non-executable checks (if matching `AccountInfo` is supplied in
///   `remaining_accounts`).
pub fn update_config(
    ctx: Context<UpdateConfig>,
    treasury_split_bps: u16,
    treasury: Pubkey,
    matchmaker: Pubkey,
    new_authority: Pubkey,
) -> Result<()> {
    let config = &ctx.accounts.global_config;

    // Checks
    require!(
        ctx.accounts.authority.key() == config.authority,
        CoordinationError::NotAuthority
    );
    require!(
        new_authority == Pubkey::default(),
        CoordinationError::AuthorityTransferRequiresTwoStep
    );
    require!(
        (MIN_TREASURY_SPLIT_BPS..=MAX_TREASURY_SPLIT_BPS).contains(&treasury_split_bps),
        CoordinationError::InvalidTreasurySplitBps
    );

    let (next_treasury, next_matchmaker) = validate_config_key_updates(
        config.authority,
        config.treasury,
        config.matchmaker,
        treasury,
        matchmaker,
        ctx.remaining_accounts,
    )?;

    // Effects
    let config = &mut ctx.accounts.global_config;
    config.treasury_split_bps = treasury_split_bps;
    config.treasury = next_treasury;
    config.matchmaker = next_matchmaker;

    // Postconditions
    require!(
        config.treasury_split_bps >= MIN_TREASURY_SPLIT_BPS
            && config.treasury_split_bps <= MAX_TREASURY_SPLIT_BPS,
        CoordinationError::InvalidTreasurySplitBps
    );
    require!(
        config.authority != Pubkey::default(),
        CoordinationError::InvalidGameState
    );

    emit!(ConfigUpdated {
        authority: config.authority,
        treasury_split_bps: config.treasury_split_bps,
    });

    Ok(())
}

/// Step 1 of 2-step governance authority transfer (`CHAIN-10`).
/// Stores `new_authority` in the companion `PendingAuthority` PDA
/// (`[b"pending_authority"]`, zero resize of live 115-byte `GlobalConfig`).
/// Passing `Pubkey::default()` cancels any pending proposal.
pub fn propose_authority(ctx: Context<ProposeAuthority>, new_authority: Pubkey) -> Result<()> {
    let config = &ctx.accounts.global_config;
    require!(
        ctx.accounts.authority.key() == config.authority,
        CoordinationError::NotAuthority
    );
    if new_authority != Pubkey::default() {
        validate_proposed_authority(
            new_authority,
            config.authority,
            config.treasury,
            config.matchmaker,
            ctx.remaining_accounts,
        )?;
    }

    let pending = &mut ctx.accounts.pending_authority;
    pending.pending_authority = new_authority;
    pending.bump = ctx.bumps.pending_authority;

    emit!(AuthorityProposed {
        current_authority: config.authority,
        pending_authority: new_authority,
    });
    Ok(())
}

/// Step 2 of 2-step governance authority transfer (`CHAIN-10`).
/// Proposed `new_authority` must sign to prove key possession and accept
/// governance, re-checking forbidden-pubkey, non-executable, and key-separation
/// invariants against live `treasury` and `matchmaker`.
pub fn accept_authority(ctx: Context<AcceptAuthority>) -> Result<()> {
    let pending = &ctx.accounts.pending_authority;
    let new_authority_key = ctx.accounts.new_authority.key();
    require!(
        pending.pending_authority != Pubkey::default()
            && pending.pending_authority == new_authority_key,
        CoordinationError::NotAuthority
    );
    require!(
        !ctx.accounts.new_authority.to_account_info().executable,
        CoordinationError::InvalidConfigSeparation
    );
    let config = &ctx.accounts.global_config;
    validate_accepted_authority(new_authority_key, config.treasury, config.matchmaker)?;

    let old_authority = config.authority;
    let config = &mut ctx.accounts.global_config;
    config.authority = new_authority_key;
    ctx.accounts.pending_authority.pending_authority = Pubkey::default();

    emit!(AuthorityTransferred {
        old_authority,
        new_authority: new_authority_key,
    });
    Ok(())
}

fn check_not_executable_in_remaining(key: &Pubkey, remaining: &[AccountInfo]) -> Result<()> {
    for info in remaining.iter().take(4) {
        if info.key() == *key {
            require!(!info.executable, CoordinationError::InvalidConfigSeparation);
        }
    }
    Ok(())
}

pub(crate) fn validate_config_key_updates(
    authority: Pubkey,
    current_treasury: Pubkey,
    current_matchmaker: Pubkey,
    treasury: Pubkey,
    matchmaker: Pubkey,
    remaining: &[AccountInfo],
) -> Result<(Pubkey, Pubkey)> {
    let next_treasury = if treasury != Pubkey::default() {
        treasury
    } else {
        current_treasury
    };
    let next_matchmaker = if matchmaker != Pubkey::default() {
        matchmaker
    } else {
        current_matchmaker
    };

    if treasury != Pubkey::default() {
        require!(
            !is_forbidden_payout_pubkey(&next_treasury),
            CoordinationError::InvalidTreasury
        );
        require!(
            next_treasury != authority && next_treasury != next_matchmaker,
            CoordinationError::InvalidConfigSeparation
        );
        check_not_executable_in_remaining(&next_treasury, remaining)?;
    }
    if matchmaker != Pubkey::default() {
        require!(
            !is_forbidden_payout_pubkey(&next_matchmaker),
            CoordinationError::InvalidConfigSeparation
        );
        require!(
            next_matchmaker != authority && next_matchmaker != next_treasury,
            CoordinationError::InvalidConfigSeparation
        );
        check_not_executable_in_remaining(&next_matchmaker, remaining)?;
    }

    Ok((next_treasury, next_matchmaker))
}

pub(crate) fn validate_proposed_authority(
    new_authority: Pubkey,
    current_authority: Pubkey,
    treasury: Pubkey,
    matchmaker: Pubkey,
    remaining: &[AccountInfo],
) -> Result<()> {
    validate_accepted_authority(new_authority, treasury, matchmaker)?;
    require!(
        new_authority != current_authority,
        CoordinationError::InvalidConfigSeparation
    );
    check_not_executable_in_remaining(&new_authority, remaining)?;
    Ok(())
}

pub(crate) fn validate_accepted_authority(
    new_authority: Pubkey,
    treasury: Pubkey,
    matchmaker: Pubkey,
) -> Result<()> {
    require!(
        new_authority != Pubkey::default() && !is_forbidden_payout_pubkey(&new_authority),
        CoordinationError::InvalidConfigSeparation
    );
    require!(
        new_authority != treasury && new_authority != matchmaker,
        CoordinationError::InvalidConfigSeparation
    );
    Ok(())
}

#[derive(Accounts)]
pub struct UpdateConfig<'info> {
    #[account(
        mut,
        seeds = [b"global_config"],
        bump = global_config.bump,
    )]
    pub global_config: Account<'info, GlobalConfig>,
    pub authority: Signer<'info>,
}

#[derive(Accounts)]
pub struct ProposeAuthority<'info> {
    #[account(
        seeds = [b"global_config"],
        bump = global_config.bump,
    )]
    pub global_config: Account<'info, GlobalConfig>,
    #[account(
        init_if_needed,
        payer = authority,
        space = PendingAuthority::SPACE,
        seeds = [b"pending_authority"],
        bump,
    )]
    pub pending_authority: Account<'info, PendingAuthority>,
    #[account(mut)]
    pub authority: Signer<'info>,
    pub system_program: Program<'info, System>,
}

#[derive(Accounts)]
pub struct AcceptAuthority<'info> {
    #[account(
        mut,
        seeds = [b"global_config"],
        bump = global_config.bump,
    )]
    pub global_config: Account<'info, GlobalConfig>,
    #[account(
        mut,
        seeds = [b"pending_authority"],
        bump = pending_authority.bump,
    )]
    pub pending_authority: Account<'info, PendingAuthority>,
    pub new_authority: Signer<'info>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use anchor_lang::solana_program::bpf_loader_upgradeable;

    /// Verify that the zero-key sentinel is distinct from any valid Pubkey.
    #[test]
    fn default_pubkey_is_all_zeros() {
        let zero = Pubkey::default();
        assert_eq!(zero, Pubkey::new_from_array([0u8; 32]));
    }

    /// Verify treasury_split_bps bounds are sane (compile-time check).
    #[test]
    fn treasury_split_bounds_are_ordered() {
        const _: () = assert!(MIN_TREASURY_SPLIT_BPS < MAX_TREASURY_SPLIT_BPS);
        const _: () = assert!(MIN_TREASURY_SPLIT_BPS > 0);
        const _: () = assert!(MAX_TREASURY_SPLIT_BPS <= 10_000);
    }

    #[test]
    fn chain10_update_config_and_two_step_authority_enforce_separation_and_non_executable() {
        assert_eq!(PendingAuthority::SPACE, 41);
        assert_eq!(GlobalConfig::SPACE, 115);

        let auth = Pubkey::new_unique();
        let treas = Pubkey::new_unique();
        let mm = Pubkey::new_unique();
        let next_treas = Pubkey::new_unique();
        let next_mm = Pubkey::new_unique();
        let next_auth = Pubkey::new_unique();

        // Key-separation rejections on update_config.
        assert_eq!(
            validate_config_key_updates(auth, treas, mm, auth, Pubkey::default(), &[]).unwrap_err(),
            CoordinationError::InvalidConfigSeparation.into()
        );
        assert_eq!(
            validate_config_key_updates(auth, treas, mm, mm, Pubkey::default(), &[]).unwrap_err(),
            CoordinationError::InvalidConfigSeparation.into()
        );
        assert_eq!(
            validate_config_key_updates(auth, treas, mm, Pubkey::default(), auth, &[]).unwrap_err(),
            CoordinationError::InvalidConfigSeparation.into()
        );
        assert_eq!(
            validate_config_key_updates(auth, treas, mm, Pubkey::default(), treas, &[])
                .unwrap_err(),
            CoordinationError::InvalidConfigSeparation.into()
        );
        assert_eq!(
            validate_config_key_updates(auth, treas, mm, next_treas, next_treas, &[]).unwrap_err(),
            CoordinationError::InvalidConfigSeparation.into()
        );
        // Forbidden pubkey (program ID / sysvar) rejected.
        assert_eq!(
            validate_config_key_updates(auth, treas, mm, crate::ID, Pubkey::default(), &[])
                .unwrap_err(),
            CoordinationError::InvalidTreasury.into()
        );

        // Executable account passed in remaining_accounts is rejected.
        let mut exec_lamports = 1_141_440u64;
        let mut exec_data = vec![1u8; 36];
        let loader_owner = bpf_loader_upgradeable::ID;
        let exec_ai = AccountInfo::new(
            &next_treas,
            false,
            false,
            &mut exec_lamports,
            &mut exec_data,
            &loader_owner,
            true,
            0,
        );
        assert_eq!(
            validate_config_key_updates(
                auth,
                treas,
                mm,
                next_treas,
                Pubkey::default(),
                std::slice::from_ref(&exec_ai)
            )
            .unwrap_err(),
            CoordinationError::InvalidConfigSeparation.into()
        );

        // Clean separated update succeeds.
        assert_eq!(
            validate_config_key_updates(auth, treas, mm, next_treas, next_mm, &[]).unwrap(),
            (next_treas, next_mm)
        );

        // 2-step authority proposal enforces separation & non-forbidden.
        assert_eq!(
            validate_proposed_authority(auth, auth, treas, mm, &[]).unwrap_err(),
            CoordinationError::InvalidConfigSeparation.into()
        );
        assert_eq!(
            validate_proposed_authority(treas, auth, treas, mm, &[]).unwrap_err(),
            CoordinationError::InvalidConfigSeparation.into()
        );
        assert_eq!(
            validate_proposed_authority(mm, auth, treas, mm, &[]).unwrap_err(),
            CoordinationError::InvalidConfigSeparation.into()
        );
        assert_eq!(
            validate_proposed_authority(crate::ID, auth, treas, mm, &[]).unwrap_err(),
            CoordinationError::InvalidConfigSeparation.into()
        );
        assert!(validate_proposed_authority(next_auth, auth, treas, mm, &[]).is_ok());
        assert!(validate_accepted_authority(next_auth, treas, mm).is_ok());
    }
}
