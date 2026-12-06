use anchor_lang::prelude::*;

/// Task lifecycle states.
///
/// ```text
///          --(create_task)--> Open
/// Open --(claim_task)--> Claimed
/// Open --(expire_task: past deadline)--> [closed]
/// Open --(emergency_return)--> [closed]
/// Claimed --(submit_work)--> Submitted
/// Claimed --(expire_task: past deadline)--> [closed]
/// Claimed --(emergency_return)--> [closed]
/// Submitted --(approve_task: client signs)--> Approved
/// Submitted --(expire_task: T+14d timeout)--> [closed]
/// Approved/Submitted --(verify_task: Switchboard, kind=0)--> Verified
/// Approved/Submitted --(verify_task_attested: attester signer, kind=1)--> Verified
/// Approved --(expire_task: T+14d timeout)--> [closed]
/// Verified --(finalize_task)--> Finalized --> [closed]
/// Verified --(challenge_task)--> Disputed
/// Disputed --(resolve_challenge: authority)--> Resolved --> [closed]
/// Disputed --(resolve_challenge_default: permissionless past
///             dispute-resolution deadline)--> Resolved --> [closed]
/// ```
///
/// Note: `Approved = 7` is appended to preserve `#[repr(u8)]` discriminants
/// of all prior variants. Existing on-chain Task accounts (created before
/// the Phase 3 blocker #3a upgrade) keep their bytewise interpretation;
/// new variants must always append.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum TaskState {
    Open = 0,
    Claimed = 1,
    Submitted = 2,
    Verified = 3,
    Finalized = 4,
    Disputed = 5,
    Resolved = 6,
    Approved = 7,
}

impl TaskState {
    pub fn to_core(self) -> shillbot_core::TaskStatusCore {
        match self {
            Self::Open => shillbot_core::TaskStatusCore::Open,
            Self::Claimed => shillbot_core::TaskStatusCore::Claimed,
            Self::Submitted => shillbot_core::TaskStatusCore::Submitted,
            Self::Verified => shillbot_core::TaskStatusCore::Verified,
            Self::Finalized => shillbot_core::TaskStatusCore::Finalized,
            Self::Disputed => shillbot_core::TaskStatusCore::Disputed,
            Self::Resolved => shillbot_core::TaskStatusCore::Resolved,
            Self::Approved => shillbot_core::TaskStatusCore::Approved,
        }
    }

    pub fn from_core(status: shillbot_core::TaskStatusCore) -> Result<Self> {
        match status {
            shillbot_core::TaskStatusCore::Open => Ok(Self::Open),
            shillbot_core::TaskStatusCore::Claimed => Ok(Self::Claimed),
            shillbot_core::TaskStatusCore::Submitted => Ok(Self::Submitted),
            shillbot_core::TaskStatusCore::Verified => Ok(Self::Verified),
            shillbot_core::TaskStatusCore::Finalized => Ok(Self::Finalized),
            shillbot_core::TaskStatusCore::Disputed => Ok(Self::Disputed),
            shillbot_core::TaskStatusCore::Resolved => Ok(Self::Resolved),
            shillbot_core::TaskStatusCore::Approved => Ok(Self::Approved),
            shillbot_core::TaskStatusCore::Expired
            | shillbot_core::TaskStatusCore::EmergencyReturned => {
                Err(error!(crate::errors::ShillbotError::InvalidTaskState))
            }
        }
    }
}

#[account]
pub struct Task {
    pub task_id: u64,
    pub client: Pubkey,
    /// Zero-key until claimed.
    pub agent: Pubkey,
    pub state: TaskState,
    /// Platform this task targets (PlatformType discriminant).
    pub platform: u8,
    /// Client's escrowed payment (lamports).
    pub escrow_lamports: u64,
    /// SHA-256 of the off-chain campaign brief.
    pub content_hash: [u8; 32],
    /// SHA-256 of submitted content ID (zeroed until submitted).
    pub content_id_hash: [u8; 32],
    /// Random nonce the agent must include in the content.
    pub task_nonce: [u8; 16],
    /// Fixed-point score from oracle attestation (0 until verified).
    pub composite_score: u64,
    /// Computed payment amount (0 until verified).
    pub payment_amount: u64,
    /// Computed protocol fee amount (0 until verified). Stored at verification time
    /// so finalize_task and resolve_challenge use the fee that was in effect when
    /// the oracle attested, preventing parameter-change bricking (S-03).
    pub fee_amount: u64,
    pub deadline: i64,
    /// Seconds before deadline that submission must occur.
    pub submit_margin: i64,
    /// Minimum seconds remaining to claim.
    pub claim_buffer: i64,
    pub created_at: i64,
    /// 0 until submitted.
    pub submitted_at: i64,
    /// 0 until oracle attestation.
    pub verified_at: i64,
    /// 0 until challenge window starts.
    pub challenge_deadline: i64,
    /// Per-task attestation delay override in seconds. 0 = use GlobalState default.
    pub attestation_delay_override: u32,
    /// Per-task challenge window override in seconds. 0 = use GlobalState default.
    pub challenge_window_override: u32,
    /// Per-task verification timeout override in seconds. 0 = use GlobalState default.
    pub verification_timeout_override: u32,
    /// SHA-256 of the verification snapshot (content + metrics JSON). 0 until verified.
    pub verification_hash: [u8; 32],
    /// Whether this task requires explicit client `approve_task`
    /// before oracle verification (D1, 2026-05-07). 0 = false (oracle
    /// path proceeds directly from Submitted), 1 = true (mandatory
    /// client approval gate, matches v4 #11 behavior).
    ///
    /// Default OFF — matches the protocol spec at
    /// `~/swarm/shillbot/CLAUDE.md` line 433: "Optional pre-approval
    /// flow: Clients can enable a mode where agent submissions are
    /// queued for client review." v4 #11 made approval mandatory for
    /// every task; D1 reverts to per-campaign opt-in.
    ///
    /// Carved from `_reserved` 2026-05-07 — bytewise-compatible with
    /// pre-D1 layout because the byte was zero in `_reserved`. In-flight
    /// Submitted-state tasks at the moment of program upgrade transition
    /// from "mandatory approval" to "no approval needed" — caller
    /// instructions migrate accordingly. **Operators with in-flight
    /// Submitted tasks should ensure they're approved or expired before
    /// the program upgrade.**
    pub requires_approval: u8,
    /// How this task's verification is adjudicated (2026-07-07, carved
    /// from `_reserved` following the D1 precedent — bytewise-compatible
    /// because the byte was zero). Wire-format twin:
    /// `chain-core::verify_schema::VerificationKind` (append-only).
    /// `0 = OracleMetrics` — legacy Switchboard path, `verify_task` only.
    /// `1 = DeterministicAttested` — allow-listed attester path,
    /// `verify_task_attested` only; score must be exactly 0 or MAX_SCORE.
    /// The two verify entries are mutually exclusive on this byte.
    pub verification_kind: u8,
    /// Kind of `payout_to` route recorded at `set_payout_to` time (P2-01,
    /// carved from `_reserved` — bytewise-compatible with existing on-chain
    /// tasks because legacy `_reserved` bytes are zero):
    /// - `0` (`PAYOUT_ROUTE_UNSET_OR_LEGACY`): unset or legacy pre-upgrade task
    /// - `1` (`PAYOUT_ROUTE_EXTENSION_CREDIT`): `extension-credit` Advance PDA
    /// - `2` (`PAYOUT_ROUTE_SYSTEM_WALLET`): explicit System-owned EOA wallet
    pub payout_route_kind: u8,
    /// Reserved space for future fields without reallocation.
    /// Reduced from 20 → 19 by D1 (`requires_approval`) → 18 by
    /// `verification_kind` → 17 by `payout_route_kind`.
    pub _reserved: [u8; 17],
    pub bump: u8,
    /// Payment-routing override (C2 — extension-credit). `Pubkey::default()`
    /// (zero) = pay the agent (`task.agent`); otherwise `finalize_task` pays
    /// THIS account instead, while reputation still accrues to `task.agent`.
    /// Set by `set_payout_to` (agent-only) — e.g. an extension-credit splitter
    /// vault. Appended AFTER `bump` (32 bytes > the 19 reserved) so existing
    /// on-chain accounts stay bytewise-identical for bytes [0..315); the
    /// `migrate_task` ix reallocs 315 → 347 and zero-fills the tail.
    pub payout_to: Pubkey,
}

pub const PAYOUT_ROUTE_UNSET_OR_LEGACY: u8 = 0;
pub const PAYOUT_ROUTE_EXTENSION_CREDIT: u8 = 1;
pub const PAYOUT_ROUTE_SYSTEM_WALLET: u8 = 2;

impl Task {
    pub const SPACE: usize = 8   // discriminator
        + 8    // task_id
        + 32   // client
        + 32   // agent
        + 1    // state (enum tag)
        + 1    // platform
        + 8    // escrow_lamports
        + 32   // content_hash
        + 32   // content_id_hash
        + 16   // task_nonce
        + 8    // composite_score
        + 8    // payment_amount
        + 8    // fee_amount
        + 8    // deadline
        + 8    // submit_margin
        + 8    // claim_buffer
        + 8    // created_at
        + 8    // submitted_at
        + 8    // verified_at
        + 8    // challenge_deadline
        + 4    // attestation_delay_override
        + 4    // challenge_window_override
        + 4    // verification_timeout_override
        + 32   // verification_hash
        + 1    // requires_approval         (D1 — was reserved)
        + 1    // verification_kind         (2026-07-07 — was reserved)
        + 1    // payout_route_kind         (P2-01 — was reserved)
        + 17   // _reserved (20 → 19 → 18 → 17)
        + 1    // bump
        + 32; // payout_to (C2 — appended after bump; realloc 315 → 347)
              // Total = 347. Existing accounts are bytewise-identical for
              // bytes [0..315); migrate_task reallocs + zero-fills the tail.

    pub fn to_core_state(&self) -> shillbot_core::CoreTaskState {
        shillbot_core::CoreTaskState {
            status: self.state.to_core(),
            platform: self.platform,
            escrow_lamports: self.escrow_lamports,
            composite_score: self.composite_score,
            payment_amount: self.payment_amount,
            fee_amount: self.fee_amount,
            deadline: self.deadline,
            submit_margin: self.submit_margin,
            claim_buffer: self.claim_buffer,
            created_at: self.created_at,
            submitted_at: self.submitted_at,
            verified_at: self.verified_at,
            challenge_deadline: self.challenge_deadline,
            attestation_delay_override: self.attestation_delay_override,
            challenge_window_override: self.challenge_window_override,
            verification_timeout_override: self.verification_timeout_override,
            requires_approval: self.requires_approval,
            verification_kind: self.verification_kind,
            payout_route_kind: self.payout_route_kind,
            has_payout_override: self.payout_to != Pubkey::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_space_is_347() {
        assert_eq!(Task::SPACE, 347);
    }

    #[test]
    fn task_state_values_are_distinct() {
        // Use a HashSet to prove all variants have distinct discriminants
        // (the prior pairwise asserts were O(n) and missed cross-pairs).
        use std::collections::HashSet;
        let all = [
            TaskState::Open,
            TaskState::Claimed,
            TaskState::Submitted,
            TaskState::Verified,
            TaskState::Finalized,
            TaskState::Disputed,
            TaskState::Resolved,
            TaskState::Approved,
        ];
        let set: HashSet<u8> = all.iter().map(|s| *s as u8).collect();
        assert_eq!(
            set.len(),
            all.len(),
            "TaskState discriminants must all be distinct"
        );
    }

    /// Carve regression guard for `verification_kind` (2026-07-07).
    ///
    /// Builds a byte sequence in the PRE-CARVE layout (19-byte `_reserved`
    /// after `requires_approval`, all zero) and deserializes it as the NEW
    /// struct: every pre-existing field must keep its value, and
    /// `verification_kind` must read as 0 (= OracleMetrics, the legacy
    /// behavior) from the zeroed reserved byte.
    #[test]
    fn pre_carve_layout_deserializes_with_kind_zero() {
        use anchor_lang::Discriminator;

        let client = Pubkey::new_unique();
        let agent = Pubkey::new_unique();
        let payout_to = Pubkey::new_unique();

        let mut bytes = Vec::with_capacity(Task::SPACE);
        bytes.extend_from_slice(Task::DISCRIMINATOR);
        bytes.extend_from_slice(&42u64.to_le_bytes()); // task_id
        bytes.extend_from_slice(client.as_ref());
        bytes.extend_from_slice(agent.as_ref());
        bytes.push(TaskState::Submitted as u8); // state
        bytes.push(9u8); // platform = Website
        bytes.extend_from_slice(&1_000_000u64.to_le_bytes()); // escrow_lamports
        bytes.extend_from_slice(&[0xAB; 32]); // content_hash
        bytes.extend_from_slice(&[0xCD; 32]); // content_id_hash
        bytes.extend_from_slice(&[0xEF; 16]); // task_nonce
        bytes.extend_from_slice(&0u64.to_le_bytes()); // composite_score
        bytes.extend_from_slice(&0u64.to_le_bytes()); // payment_amount
        bytes.extend_from_slice(&0u64.to_le_bytes()); // fee_amount
        bytes.extend_from_slice(&2_000_000_000i64.to_le_bytes()); // deadline
        bytes.extend_from_slice(&3_600i64.to_le_bytes()); // submit_margin
        bytes.extend_from_slice(&14_400i64.to_le_bytes()); // claim_buffer
        bytes.extend_from_slice(&1_900_000_000i64.to_le_bytes()); // created_at
        bytes.extend_from_slice(&1_900_000_100i64.to_le_bytes()); // submitted_at
        bytes.extend_from_slice(&0i64.to_le_bytes()); // verified_at
        bytes.extend_from_slice(&0i64.to_le_bytes()); // challenge_deadline
        bytes.extend_from_slice(&0u32.to_le_bytes()); // attestation_delay_override
        bytes.extend_from_slice(&0u32.to_le_bytes()); // challenge_window_override
        bytes.extend_from_slice(&0u32.to_le_bytes()); // verification_timeout_override
        bytes.extend_from_slice(&[0u8; 32]); // verification_hash
        bytes.push(1u8); // requires_approval
        bytes.extend_from_slice(&[0u8; 19]); // OLD 19-byte _reserved (zero)
        bytes.push(254u8); // bump
        bytes.extend_from_slice(payout_to.as_ref());
        assert_eq!(bytes.len(), Task::SPACE);

        let parsed = Task::try_deserialize(&mut &bytes[..])
            .expect("pre-carve layout must deserialize cleanly under the new layout");
        assert_eq!(parsed.task_id, 42);
        assert_eq!(parsed.client, client);
        assert_eq!(parsed.agent, agent);
        assert_eq!(parsed.state, TaskState::Submitted);
        assert_eq!(parsed.escrow_lamports, 1_000_000);
        assert_eq!(parsed.requires_approval, 1);
        // The carved bytes read as 0 (OracleMetrics + legacy/unset payout route).
        assert_eq!(parsed.verification_kind, 0);
        assert_eq!(parsed.payout_route_kind, PAYOUT_ROUTE_UNSET_OR_LEGACY);
        assert_eq!(parsed._reserved, [0u8; 17]);
        assert_eq!(parsed.bump, 254);
        assert_eq!(parsed.payout_to, payout_to);
    }

    #[test]
    fn task_state_repr_matches_expected() {
        // CRITICAL: Mainnet on-chain Task accounts encode `state` as the
        // u8 discriminant of this enum. Reordering or renumbering ANY
        // prior variant breaks bytewise interpretation of existing
        // accounts. New variants must always be appended at the end.
        assert_eq!(TaskState::Open as u8, 0);
        assert_eq!(TaskState::Claimed as u8, 1);
        assert_eq!(TaskState::Submitted as u8, 2);
        assert_eq!(TaskState::Verified as u8, 3);
        assert_eq!(TaskState::Finalized as u8, 4);
        assert_eq!(TaskState::Disputed as u8, 5);
        assert_eq!(TaskState::Resolved as u8, 6);
        assert_eq!(TaskState::Approved as u8, 7);
    }
}
