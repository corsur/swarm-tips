use anchor_lang::prelude::*;

/// Cross-chain match state machine (the Solana leg; mirrors the EVM
/// CrossChainGame contract). Each chain holds one player's native-coin
/// stake and settles only its own leg of a co-signed certificate.
///
/// ```text
///   None --create_xmatch--> Funded --lock_xtranche--> Locked --settle_xmatch--> Settled
///           (player+stake)    |        (operator)        |       (terminal 3+3-sig)
///           +matchmaker       |                          |
///                             |                          +--open_xclaim--> Claiming
///                             |                          |   (2-sig checkpoint)  |
///                             |                          |   supersede / equivocation
///                             |                          |                       |
///                             |                          |   settle_xclaim (window closed)
///                             |                          |                       v
///                             |                          |                  ClaimSettled
///   Funded --refund_xmatch_nocert--> RefundedNoCert      |
///           (t > fund_deadline,                          +--refund_xmatch_timeout-->
///            never locked)                                  RefundedTimeout
///                                                           (t > match_deadline +
///                                                            max_claim_window + 2*skew)
/// ```
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum XChainStatus {
    None,
    Funded,
    Locked,
    Claiming,
    Settled,
    ClaimSettled,
    RefundedNoCert,
    RefundedTimeout,
}

impl XChainStatus {
    pub(crate) fn to_core(self) -> xchain_core::XMatchStatusCore {
        match self {
            Self::None => xchain_core::XMatchStatusCore::None,
            Self::Funded => xchain_core::XMatchStatusCore::Funded,
            Self::Locked => xchain_core::XMatchStatusCore::Locked,
            Self::Claiming => xchain_core::XMatchStatusCore::Claiming,
            Self::Settled => xchain_core::XMatchStatusCore::Settled,
            Self::ClaimSettled => xchain_core::XMatchStatusCore::ClaimSettled,
            Self::RefundedNoCert => xchain_core::XMatchStatusCore::RefundedNoCert,
            Self::RefundedTimeout => xchain_core::XMatchStatusCore::RefundedTimeout,
        }
    }

    pub(crate) fn from_core(status: xchain_core::XMatchStatusCore) -> Self {
        match status {
            xchain_core::XMatchStatusCore::None => Self::None,
            xchain_core::XMatchStatusCore::Funded => Self::Funded,
            xchain_core::XMatchStatusCore::Locked => Self::Locked,
            xchain_core::XMatchStatusCore::Claiming => Self::Claiming,
            xchain_core::XMatchStatusCore::Settled => Self::Settled,
            xchain_core::XMatchStatusCore::ClaimSettled => Self::ClaimSettled,
            xchain_core::XMatchStatusCore::RefundedNoCert => Self::RefundedNoCert,
            xchain_core::XMatchStatusCore::RefundedTimeout => Self::RefundedTimeout,
        }
    }
}

/// Per-match cross-chain escrow + claim state. Doubles as the stake
/// lamport vault. Cross-chain deadlines are unix seconds (NOT slots) so
/// the certificate means the same thing on both legs.
///
/// Seeds: `["xmatch", match_id]`
#[account]
pub struct XChainMatch {
    pub match_id: [u8; 32],
    pub tournament_id: u64,
    /// Local player wallet (payout/refund recipient).
    pub player: Pubkey,
    /// 1 when this player is P1 in the payoff matrix, else 0.
    pub player_is_p1: u8,
    /// This player's per-match secp256k1 session key (eth-address form).
    pub session_key: [u8; 20],
    /// Counterparty's session key (cert cross-check).
    pub counter_session_key: [u8; 20],
    pub stake_lamports: u64,
    /// 0 until locked. Max cross-chain payout from the float pool.
    pub tranche_lamports: u64,
    pub fund_deadline: i64,
    pub match_deadline: i64,
    /// Quote-freshness anchor; set at lock.
    pub locked_at: i64,
    /// Anchored claim window end: match_deadline + claim_window_secs.
    pub claim_window_end: i64,
    pub claim_window_secs: u32,
    pub match_live_digest: [u8; 32],
    /// 255 once an equivocation verdict is final.
    pub best_step_count: u8,
    pub best_outcome_kind: u8,
    /// Equivocation flags — verdict is order-independent (mirrors the EVM
    /// fix: never inferred from best_outcome_kind).
    pub local_equivocated: bool,
    pub counter_equivocated: bool,
    pub status: XChainStatus,
    pub bump: u8,
}

impl XChainMatch {
    pub const SPACE: usize = 8  // discriminator
        + 32 // match_id
        + 8  // tournament_id
        + 32 // player
        + 1  // player_is_p1 (bit 0 = is_p1, bit 1 = claim_extended)
        + 20 // session_key
        + 20 // counter_session_key
        + 8  // stake_lamports
        + 8  // tranche_lamports
        + 8  // fund_deadline
        + 8  // match_deadline
        + 8  // locked_at
        + 8  // claim_window_end
        + 4  // claim_window_secs
        + 32 // match_live_digest
        + 1  // best_step_count
        + 1  // best_outcome_kind
        + 1  // local_equivocated
        + 1  // counter_equivocated
        + 1  // status (enum tag)
        + 1; // bump

    pub const PLAYER_IS_P1_MASK: u8 = xchain_core::PLAYER_IS_P1_MASK;
    pub const CLAIM_EXTENDED_FLAG: u8 = xchain_core::CLAIM_EXTENDED_FLAG;
    pub const LATE_MIRROR_CLAIM_FLAG: u8 = xchain_core::LATE_MIRROR_CLAIM_FLAG;
    pub const MIRROR_LOCK_CLAMPED_FLAG: u8 = xchain_core::MIRROR_LOCK_CLAMPED_FLAG;
    pub const FUNDED_COUNT_TRACKED_FLAG: u8 = xchain_core::FUNDED_COUNT_TRACKED_FLAG;

    pub fn is_p1(&self) -> bool {
        xchain_core::flag_is_p1(self.player_is_p1)
    }

    pub fn claim_extended(&self) -> bool {
        xchain_core::flag_claim_extended(self.player_is_p1)
    }

    pub fn set_claim_extended(&mut self) {
        self.player_is_p1 = xchain_core::set_claim_extended_flag(self.player_is_p1);
    }

    pub fn is_late_mirror_claim(&self) -> bool {
        xchain_core::flag_is_late_mirror_claim(self.player_is_p1)
    }

    pub fn set_late_mirror_claim(&mut self) {
        self.player_is_p1 = xchain_core::set_late_mirror_claim_flag(self.player_is_p1);
    }

    pub fn is_mirror_lock_clamped(&self) -> bool {
        xchain_core::flag_is_mirror_lock_clamped(self.player_is_p1)
    }

    pub fn is_funded_count_tracked(&self) -> bool {
        xchain_core::flag_is_funded_count_tracked(self.player_is_p1)
    }

    pub fn set_funded_count_tracked(&mut self) {
        self.player_is_p1 = xchain_core::set_funded_count_tracked_flag(self.player_is_p1);
    }

    pub fn clear_funded_count_tracked(&mut self) {
        self.player_is_p1 = xchain_core::clear_funded_count_tracked_flag(self.player_is_p1);
    }

    pub(crate) fn to_core(&self) -> xchain_core::CoreXMatch {
        xchain_core::CoreXMatch {
            flags: self.player_is_p1,
            stake_lamports: self.stake_lamports,
            tranche_lamports: self.tranche_lamports,
            fund_deadline: self.fund_deadline,
            match_deadline: self.match_deadline,
            locked_at: self.locked_at,
            claim_window_end: self.claim_window_end,
            claim_window_secs: self.claim_window_secs,
            best_step_count: self.best_step_count,
            best_outcome_kind: self.best_outcome_kind,
            local_equivocated: self.local_equivocated,
            counter_equivocated: self.counter_equivocated,
            status: self.status.to_core(),
        }
    }

    pub(crate) fn apply_core(&mut self, core: xchain_core::CoreXMatch) {
        self.player_is_p1 = core.flags;
        self.stake_lamports = core.stake_lamports;
        self.tranche_lamports = core.tranche_lamports;
        self.fund_deadline = core.fund_deadline;
        self.match_deadline = core.match_deadline;
        self.locked_at = core.locked_at;
        self.claim_window_end = core.claim_window_end;
        self.claim_window_secs = core.claim_window_secs;
        self.best_step_count = core.best_step_count;
        self.best_outcome_kind = core.best_outcome_kind;
        self.local_equivocated = core.local_equivocated;
        self.counter_equivocated = core.counter_equivocated;
        self.status = XChainStatus::from_core(core.status);
    }
}

/// Singleton operator float pool — the on-chain collateral that pays
/// cross-chain winners. Lamport vault tracked by free/locked split.
///
/// Seeds: `["xpool"]`
#[account]
pub struct XPayoutPool {
    /// Operator (float manager + tranche locker).
    pub operator: Pubkey,
    /// Dedicated secp256k1 certificate signer (eth-address form). NOT the
    /// operator key, NOT the program upgrade authority.
    pub operator_signer: [u8; 20],
    pub free_lamports: u64,
    pub locked_lamports: u64,
    pub max_tranche_lamports: u64,
    pub max_claim_window_secs: u32,
    pub skew_margin_secs: u32,
    pub bump: u8,
}

impl XPayoutPool {
    pub const SPACE: usize = 8  // discriminator
        + 32 // operator
        + 20 // operator_signer
        + 8  // free_lamports
        + 8  // locked_lamports
        + 8  // max_tranche_lamports
        + 4  // max_claim_window_secs
        + 4  // skew_margin_secs
        + 1; // bump

    pub(crate) fn to_core(&self) -> xchain_core::CoreXPool {
        xchain_core::CoreXPool {
            free_lamports: self.free_lamports,
            locked_lamports: self.locked_lamports,
            max_tranche_lamports: self.max_tranche_lamports,
            max_claim_window_secs: self.max_claim_window_secs,
            skew_margin_secs: self.skew_margin_secs,
        }
    }

    pub(crate) fn apply_core(&mut self, core: xchain_core::CoreXPool) {
        self.free_lamports = core.free_lamports;
        self.locked_lamports = core.locked_lamports;
        self.max_tranche_lamports = core.max_tranche_lamports;
        self.max_claim_window_secs = core.max_claim_window_secs;
        self.skew_margin_secs = core.skew_margin_secs;
    }
}

/// Companion PDA tracking the rolling 24-hour aggregate tranche-lock outflow cap
/// for `XPayoutPool` (Solana parity with EVM `CrossChainGame.dailyTrancheCapWei`, M6).
/// Stored as a sibling PDA so existing `XPayoutPool` accounts need zero migration.
///
/// Seeds: `["xpool_daily"]`
#[account]
pub struct XPoolDailyWindow {
    /// Maximum aggregate lamports lockable per rolling 24h window (`>= pool.max_tranche_lamports`).
    pub daily_tranche_cap: u64,
    /// Unix start timestamp of the current rolling 24h window.
    pub window_start: i64,
    /// Cumulative tranche lamports locked since `window_start`.
    pub locked_in_window: u64,
    pub bump: u8,
}

impl XPoolDailyWindow {
    pub const SPACE: usize = 8  // discriminator
        + 8 // daily_tranche_cap
        + 8 // window_start
        + 8 // locked_in_window
        + 1; // bump

    pub(crate) fn to_core(&self) -> xchain_core::DailyTrancheWindow {
        xchain_core::DailyTrancheWindow {
            daily_tranche_cap: self.daily_tranche_cap,
            window_start: self.window_start,
            locked_in_window: self.locked_in_window,
            window_secs: xchain_core::TRANCHE_WINDOW_SECS,
        }
    }

    pub(crate) fn apply_core(&mut self, core: xchain_core::DailyTrancheWindow) {
        self.daily_tranche_cap = core.daily_tranche_cap;
        self.window_start = core.window_start;
        self.locked_in_window = core.locked_in_window;
    }
}

/// Companion PDA storing a dedicated hot `lock_operator` key for `XPayoutPool`
/// (`P0-06`). Authorized ONLY for `lock_xtranche` during the exclusive
/// mirror-lock grace window `(fund_deadline - 2*skew, fund_deadline]`;
/// NEVER authorized for `xpool_withdraw`, `set_xpool_daily_cap`, or
/// `set_xlock_operator`.
///
/// Stored as a sibling PDA seeded by `[b"xlock_operator", pool.key().as_ref()]`
/// so live Mainnet `XPayoutPool` accounts require zero migration.
///
/// Seeds: `["xlock_operator", pool]`
#[account]
pub struct XLockOperator {
    /// Hot watchtower key authorized solely for `lock_xtranche` operator grace/mirror-lock.
    /// `Pubkey::default()` disables hot-key delegation (only `pool.operator` remains privileged).
    pub lock_operator: Pubkey,
    pub bump: u8,
}

impl XLockOperator {
    pub const SPACE: usize = 8  // discriminator
        + 32 // lock_operator
        + 1; // bump
}

/// Companion PDA tracking aggregate mirror-lock shortfalls for `XPayoutPool` (`CHAIN-2`,
/// 100% EVM `CrossChainGame.totalShortfallWei` + `totalPendingShortfallWei` parity).
/// Stored as a sibling PDA so live 93-byte `XPayoutPool` accounts need zero migration.
///
/// Seeds: `["xpool_shortfall"]`
#[account]
pub struct XPoolShortfall {
    /// Aggregate owed player shortfalls from settled clamped `WinAll` matches.
    /// Senior to new tranche locks and blocks `xpool_withdraw` while `> 0`.
    pub total_shortfall_lamports: u64,
    /// Aggregate pending shortfalls across unsettled (`Locked`/`Claiming`) clamped matches.
    /// Blocks `xpool_withdraw` while `> 0` so float cannot exit before clamped matches settle.
    pub total_pending_shortfall_lamports: u64,
    pub bump: u8,
}

impl XPoolShortfall {
    pub const SPACE: usize = 8  // discriminator
        + 8 // total_shortfall_lamports
        + 8 // total_pending_shortfall_lamports
        + 1; // bump

    pub(crate) fn to_core(&self) -> xchain_core::CoreXPoolShortfall {
        xchain_core::CoreXPoolShortfall {
            total_shortfall_lamports: self.total_shortfall_lamports,
            total_pending_shortfall_lamports: self.total_pending_shortfall_lamports,
        }
    }

    pub(crate) fn apply_core(&mut self, core: xchain_core::CoreXPoolShortfall) {
        self.total_shortfall_lamports = core.total_shortfall_lamports;
        self.total_pending_shortfall_lamports = core.total_pending_shortfall_lamports;
    }
}

/// Companion PDA tracking a clamped cross-chain match's pending and owed player
/// shortfall (`CHAIN-2`). Stored separately so live 211-byte `XChainMatch` accounts
/// need zero migration.
///
/// Seeds: `["xmatch_shortfall", match_id]`
#[account]
pub struct XMatchShortfall {
    pub match_id: [u8; 32],
    pub player: Pubkey,
    /// `signed_tranche - locked_tranche` recorded at clamped mirror-lock time; cleared on settle/timeout.
    pub pending_shortfall_lamports: u64,
    /// Unpaid shortfall owed to `player` after settling `WinAll`; reduced via permissionless `claim_xshortfall`.
    pub owed_shortfall_lamports: u64,
    pub bump: u8,
}

impl XMatchShortfall {
    pub const SPACE: usize = 8   // discriminator
        + 32 // match_id
        + 32 // player
        + 8  // pending_shortfall_lamports
        + 8  // owed_shortfall_lamports
        + 1; // bump

    pub(crate) fn to_core(&self) -> xchain_core::CoreXMatchShortfall {
        xchain_core::CoreXMatchShortfall {
            pending_shortfall_lamports: self.pending_shortfall_lamports,
            owed_shortfall_lamports: self.owed_shortfall_lamports,
        }
    }

    pub(crate) fn apply_core(&mut self, core: xchain_core::CoreXMatchShortfall) {
        self.pending_shortfall_lamports = core.pending_shortfall_lamports;
        self.owed_shortfall_lamports = core.owed_shortfall_lamports;
    }
}

/// Companion PDA tracking the count of live `Funded` cross-chain matches
/// created with funded-count tracking enabled (`ISA-CHAIN-5`). Stored as a
/// sibling PDA so live 93-byte `XPayoutPool` accounts need zero migration.
///
/// Seeds: `["xpool_funded_count"]`
#[account]
pub struct XPoolFundedCount {
    /// Number of live tracked `Funded` matches awaiting `lock_xtranche` or
    /// `refund_xmatch_nocert`. Blocks quiescence-requiring `update_xpool_config`
    /// rotations (`operator_signer` change or `max_tranche_lamports` reduction)
    /// while `> 0`.
    pub funded_match_count: u64,
    pub bump: u8,
}

impl XPoolFundedCount {
    pub const SPACE: usize = 8 // discriminator
        + 8 // funded_match_count
        + 1; // bump
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_variants_distinct() {
        assert_ne!(XChainStatus::Funded, XChainStatus::Locked);
        assert_ne!(XChainStatus::Settled, XChainStatus::ClaimSettled);
        assert_ne!(XChainStatus::RefundedNoCert, XChainStatus::RefundedTimeout);
    }

    #[test]
    fn status_core_roundtrip_is_bijective() {
        for status in [
            XChainStatus::None,
            XChainStatus::Funded,
            XChainStatus::Locked,
            XChainStatus::Claiming,
            XChainStatus::Settled,
            XChainStatus::ClaimSettled,
            XChainStatus::RefundedNoCert,
            XChainStatus::RefundedTimeout,
        ] {
            assert_eq!(XChainStatus::from_core(status.to_core()), status);
        }
    }

    #[test]
    fn xmatch_space_is_211_and_claim_extended_preserves_p1_bit() {
        assert_eq!(XChainMatch::SPACE, 211);
        assert_eq!(XPayoutPool::SPACE, 93);
        assert_eq!(XPoolDailyWindow::SPACE, 33);
        assert_eq!(XLockOperator::SPACE, 41);
        let mut m = XChainMatch {
            match_id: [0; 32],
            tournament_id: 1,
            player: Pubkey::default(),
            player_is_p1: 1,
            session_key: [0; 20],
            counter_session_key: [0; 20],
            stake_lamports: 0,
            tranche_lamports: 0,
            fund_deadline: 0,
            match_deadline: 0,
            locked_at: 0,
            claim_window_end: 0,
            claim_window_secs: 0,
            match_live_digest: [0; 32],
            best_step_count: 0,
            best_outcome_kind: 0,
            local_equivocated: false,
            counter_equivocated: false,
            status: XChainStatus::Locked,
            bump: 0,
        };
        assert!(m.is_p1());
        assert!(!m.claim_extended());
        m.set_claim_extended();
        assert!(m.is_p1());
        assert!(m.claim_extended());

        m.player_is_p1 = 0;
        assert!(!m.is_p1());
        assert!(!m.claim_extended());
        m.set_claim_extended();
        assert!(!m.is_p1());
        assert!(m.claim_extended());
    }
}
