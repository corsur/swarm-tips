#![no_std]
#![forbid(unsafe_code)]
#![deny(warnings)]
#![deny(clippy::all)]
#![deny(clippy::arithmetic_side_effects)]

//! Pure `#![no_std]`, zero-dependency, Aeneas-clean state-machine and lamport
//! accounting core for the `extension-credit` Solana program.
//!
//! Every function in this crate operates exclusively on primitive integers,
//! booleans, and C-like structs/enums with checked arithmetic and explicit
//! error returns (`ExtensionCreditCoreError`), allowing `charon + aeneas` to
//! extract the entire state machine into pure Lean 4 with zero axioms.

/// Minimum advance principal in lamports (`0.001 SOL`), matching
/// `programs/extension-credit/src/constants.rs::MIN_ADVANCE_LAMPORTS`.
pub const MIN_ADVANCE_LAMPORTS: u64 = 1_000_000;

/// Minimum backing `extension-registry` vouch bond in lamports (`0.001 SOL`),
/// matching `programs/extension-registry/src/constants.rs::MIN_BOND_LAMPORTS`.
pub const MIN_EXTENSION_BOND_LAMPORTS: u64 = 1_000_000;

/// Minimum maturity window (24 hours = 86,400 seconds) that MUST elapse after
/// `open_advance` (`opened_at`) before `mark_default` can be invoked (P2-03),
/// preventing a malicious backer from emitting an instant same-block default
/// smear before the recipient has a chance to earn and recoup.
pub const MIN_DEFAULT_MATURITY_SECS: i64 = 86_400;

/// Lifecycle state of an `extension-credit` `Advance` vault.
///
/// On-chain, an existing `Advance` PDA is `Active` while `recouped_lamports < principal_lamports`
/// and `Recouped` once `recouped_lamports == principal_lamports`. `close_advance` closes a
/// `Recouped` vault into `Closed`, while `mark_default` sweeps an unrecouped `Active` vault
/// and closes it into `Defaulted`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum AdvanceStatusCore {
    Active = 0,
    Recouped = 1,
    Defaulted = 2,
    Closed = 3,
}

/// Pure economic and lifecycle projection of an `extension-credit` `Advance` PDA.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoreAdvanceState {
    pub status: AdvanceStatusCore,
    pub principal_lamports: u64,
    pub recouped_lamports: u64,
    pub opened_at: i64,
}

/// Pure error enum mapping 1-to-1 to `programs/extension-credit/src/errors.rs::ExtensionCreditError`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ExtensionCreditCoreError {
    AdvanceTooLow = 0,
    SelfAdvance = 1,
    NotBacker = 2,
    InvalidBacker = 3,
    InvalidRecipient = 4,
    NotFullyRecouped = 5,
    AlreadyFullyRecouped = 6,
    VaultNotDrained = 7,
    ArithmeticOverflow = 8,
    InvalidLamportSource = 9,
    MissingActiveExtension = 10,
    ExtensionUnbonding = 11,
    InsufficientExtensionBond = 12,
    AdvanceAlreadyActive = 13,
}

/// Planned lamport flows for `open_advance` (P1-03):
/// - `recipient` ALWAYS receives 100% of `pre_existing` late payouts + `advance_lamports`
/// - `backer` ALWAYS pays 100% of `rent_floor` + `advance_lamports`
/// - `advance` PDA ends with exact balance `rent_floor`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenAdvanceFlows {
    pub pre_existing_to_recipient: u64,
    pub backer_to_recipient: u64,
    pub backer_to_advance_rent: u64,
}

/// Complete state + lamport plan for `open_advance`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenAdvancePlan {
    pub flows: OpenAdvanceFlows,
    pub next_state: CoreAdvanceState,
}

/// Complete state + lamport plan for `route_and_recoup`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecoupPlan {
    pub to_backer: u64,
    pub to_recipient: u64,
    pub new_recouped: u64,
    pub remaining_balance: u64,
    pub next_state: CoreAdvanceState,
}

/// Complete state + lamport plan for `mark_default`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MarkDefaultPlan {
    pub to_backer: u64,
    pub to_recipient: u64,
    pub new_recouped: u64,
    pub remaining_balance: u64,
    pub rent_to_backer: u64,
    pub next_state: CoreAdvanceState,
}

/// Complete state + lamport plan for `close_advance`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CloseAdvancePlan {
    pub rent_to_backer: u64,
    pub next_state: CoreAdvanceState,
}

/// Complete lamport plan for `sweep_closed_advance`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SweepClosedPlan {
    pub to_recipient: u64,
    pub remaining_balance: u64,
}

/// Derive the canonical `CoreAdvanceState` for an existing on-chain `Advance` account.
///
/// Note: if corrupted state has `recouped_lamports > principal_lamports`, status remains
/// `Active` so `outstanding_lamports` catches the underflow with `ArithmeticOverflow`.
pub fn advance_state_from_live(
    principal_lamports: u64,
    recouped_lamports: u64,
    opened_at: i64,
) -> CoreAdvanceState {
    let status = if recouped_lamports == principal_lamports {
        AdvanceStatusCore::Recouped
    } else {
        AdvanceStatusCore::Active
    };
    CoreAdvanceState {
        status,
        principal_lamports,
        recouped_lamports,
        opened_at,
    }
}

/// Compute remaining principal owed to the backer (`principal - recouped`).
pub fn outstanding_lamports(state: CoreAdvanceState) -> Result<u64, ExtensionCreditCoreError> {
    state
        .principal_lamports
        .checked_sub(state.recouped_lamports)
        .ok_or(ExtensionCreditCoreError::ArithmeticOverflow)
}

/// Pure validation that a live, non-unbonding `extension-registry` vouch backs `(backer, recipient)`.
pub fn validate_backing_extension(
    extender_matches_backer: bool,
    recipient_matches: bool,
    is_unbonding: bool,
    bond_lamports: u64,
    min_bond_lamports: u64,
) -> Result<(), ExtensionCreditCoreError> {
    if !extender_matches_backer || !recipient_matches {
        return Err(ExtensionCreditCoreError::MissingActiveExtension);
    }
    if is_unbonding {
        return Err(ExtensionCreditCoreError::ExtensionUnbonding);
    }
    if bond_lamports < min_bond_lamports {
        return Err(ExtensionCreditCoreError::InsufficientExtensionBond);
    }
    Ok(())
}

/// Pure lamport flow plan for `open_advance` (P1-03):
/// drains 100% of any pre-existing late payouts on the closed PDA to `recipient`,
/// fronts 100% of `advance_lamports` from `backer` to `recipient`, and charges
/// `backer` 100% of `rent_floor` to create the `Advance` PDA.
pub fn plan_open_advance_flows(
    pre_existing: u64,
    advance_lamports: u64,
    rent_floor: u64,
) -> OpenAdvanceFlows {
    OpenAdvanceFlows {
        pre_existing_to_recipient: pre_existing,
        backer_to_recipient: advance_lamports,
        backer_to_advance_rent: rent_floor,
    }
}

/// Full pure check + state transition plan for `open_advance`.
#[allow(clippy::too_many_arguments)]
pub fn plan_open_advance(
    advance_lamports: u64,
    pre_existing_lamports: u64,
    rent_floor: u64,
    is_self_advance: bool,
    advance_is_uninitialized: bool,
    extender_matches_backer: bool,
    recipient_matches: bool,
    is_unbonding: bool,
    bond_lamports: u64,
    min_bond_lamports: u64,
    now: i64,
) -> Result<OpenAdvancePlan, ExtensionCreditCoreError> {
    if advance_lamports < MIN_ADVANCE_LAMPORTS {
        return Err(ExtensionCreditCoreError::AdvanceTooLow);
    }
    if is_self_advance {
        return Err(ExtensionCreditCoreError::SelfAdvance);
    }
    validate_backing_extension(
        extender_matches_backer,
        recipient_matches,
        is_unbonding,
        bond_lamports,
        min_bond_lamports,
    )?;
    if !advance_is_uninitialized {
        return Err(ExtensionCreditCoreError::AdvanceAlreadyActive);
    }
    let flows = plan_open_advance_flows(pre_existing_lamports, advance_lamports, rent_floor);
    let next_state = CoreAdvanceState {
        status: AdvanceStatusCore::Active,
        principal_lamports: advance_lamports,
        recouped_lamports: 0,
        opened_at: now,
    };
    Ok(OpenAdvancePlan { flows, next_state })
}

/// Pure check + state transition plan for `route_and_recoup`.
///
/// Splits `available = vault_balance.saturating_sub(rent_floor)` backer-first up to
/// `outstanding = principal_lamports - recouped_lamports`, sending any surplus to
/// `recipient`, preserving `rent_floor` in the vault (when `vault_balance >= rent_floor`),
/// and transitioning `Active -> Recouped` once `new_recouped == principal_lamports`.
/// Already-`Recouped` vaults still permit draining newly arrived earnings 100% to `recipient`
/// so `close_advance` can never be bricked by late payouts.
pub fn plan_recoup(
    state: CoreAdvanceState,
    vault_balance: u64,
    rent_floor: u64,
) -> Result<RecoupPlan, ExtensionCreditCoreError> {
    match state.status {
        AdvanceStatusCore::Active | AdvanceStatusCore::Recouped => {}
        AdvanceStatusCore::Defaulted | AdvanceStatusCore::Closed => {
            return Err(ExtensionCreditCoreError::InvalidLamportSource);
        }
    }
    let available = vault_balance.saturating_sub(rent_floor);
    let outstanding = outstanding_lamports(state)?;
    let to_backer = if available < outstanding {
        available
    } else {
        outstanding
    };
    let to_recipient = available
        .checked_sub(to_backer)
        .ok_or(ExtensionCreditCoreError::ArithmeticOverflow)?;
    let new_recouped = state
        .recouped_lamports
        .checked_add(to_backer)
        .ok_or(ExtensionCreditCoreError::ArithmeticOverflow)?;
    let after_backer = vault_balance
        .checked_sub(to_backer)
        .ok_or(ExtensionCreditCoreError::ArithmeticOverflow)?;
    let remaining_balance = after_backer
        .checked_sub(to_recipient)
        .ok_or(ExtensionCreditCoreError::ArithmeticOverflow)?;
    let next_status = if new_recouped == state.principal_lamports {
        AdvanceStatusCore::Recouped
    } else {
        AdvanceStatusCore::Active
    };
    let next_state = CoreAdvanceState {
        status: next_status,
        principal_lamports: state.principal_lamports,
        recouped_lamports: new_recouped,
        opened_at: state.opened_at,
    };
    Ok(RecoupPlan {
        to_backer,
        to_recipient,
        new_recouped,
        remaining_balance,
        next_state,
    })
}

/// Pure check + state transition plan for `mark_default`.
///
/// Rejects non-backer callers, mismatched recipients, closed/defaulted vaults,
/// already-fully-recouped advances (`outstanding == 0`), and vaults whose
/// routed balance already covers remaining principal (`available >= outstanding`,
/// `SOL-02` / `LOW-03` — callers must `route_and_recoup` + `close_advance`
/// instead of emitting a spurious default). Sweeps `available` (`< outstanding`)
/// to `backer` with `to_recipient = 0`, returning `remaining_balance`
/// (`rent_floor`) to `backer` on account close.
pub fn plan_mark_default(
    state: CoreAdvanceState,
    vault_balance: u64,
    rent_floor: u64,
    caller_is_backer: bool,
    recipient_matches: bool,
) -> Result<MarkDefaultPlan, ExtensionCreditCoreError> {
    if !caller_is_backer {
        return Err(ExtensionCreditCoreError::NotBacker);
    }
    if !recipient_matches {
        return Err(ExtensionCreditCoreError::InvalidRecipient);
    }
    match state.status {
        AdvanceStatusCore::Active | AdvanceStatusCore::Recouped => {}
        AdvanceStatusCore::Defaulted | AdvanceStatusCore::Closed => {
            return Err(ExtensionCreditCoreError::InvalidLamportSource);
        }
    }
    let outstanding = outstanding_lamports(state)?;
    if outstanding == 0 {
        return Err(ExtensionCreditCoreError::AlreadyFullyRecouped);
    }
    let available = vault_balance.saturating_sub(rent_floor);
    if available >= outstanding {
        return Err(ExtensionCreditCoreError::AlreadyFullyRecouped);
    }
    let to_backer = available;
    let to_recipient = available
        .checked_sub(to_backer)
        .ok_or(ExtensionCreditCoreError::ArithmeticOverflow)?;
    let new_recouped = state
        .recouped_lamports
        .checked_add(to_backer)
        .ok_or(ExtensionCreditCoreError::ArithmeticOverflow)?;
    let after_backer = vault_balance
        .checked_sub(to_backer)
        .ok_or(ExtensionCreditCoreError::ArithmeticOverflow)?;
    let remaining_balance = after_backer
        .checked_sub(to_recipient)
        .ok_or(ExtensionCreditCoreError::ArithmeticOverflow)?;
    let next_state = CoreAdvanceState {
        status: AdvanceStatusCore::Defaulted,
        principal_lamports: state.principal_lamports,
        recouped_lamports: new_recouped,
        opened_at: state.opened_at,
    };
    Ok(MarkDefaultPlan {
        to_backer,
        to_recipient,
        new_recouped,
        remaining_balance,
        rent_to_backer: remaining_balance,
        next_state,
    })
}

/// Pure check + state transition plan for `close_advance`.
///
/// Permits closing only when `caller_is_backer`, advance is not already closed/defaulted,
/// `outstanding == 0` (fully recouped), and `vault_balance <= rent_floor` (all routed
/// earnings have been distributed via `route_and_recoup`).
pub fn plan_close_advance(
    state: CoreAdvanceState,
    vault_balance: u64,
    rent_floor: u64,
    caller_is_backer: bool,
) -> Result<CloseAdvancePlan, ExtensionCreditCoreError> {
    if !caller_is_backer {
        return Err(ExtensionCreditCoreError::NotBacker);
    }
    match state.status {
        AdvanceStatusCore::Active | AdvanceStatusCore::Recouped => {}
        AdvanceStatusCore::Defaulted | AdvanceStatusCore::Closed => {
            return Err(ExtensionCreditCoreError::InvalidLamportSource);
        }
    }
    let outstanding = outstanding_lamports(state)?;
    if outstanding != 0 {
        return Err(ExtensionCreditCoreError::NotFullyRecouped);
    }
    if vault_balance > rent_floor {
        return Err(ExtensionCreditCoreError::VaultNotDrained);
    }
    let next_state = CoreAdvanceState {
        status: AdvanceStatusCore::Closed,
        principal_lamports: state.principal_lamports,
        recouped_lamports: state.recouped_lamports,
        opened_at: state.opened_at,
    };
    Ok(CloseAdvancePlan {
        rent_to_backer: vault_balance,
        next_state,
    })
}

/// Pure check + lamport flow plan for `sweep_closed_advance` (NEW-HIGH-02).
///
/// Sweeps 100% of any late-arriving routed earnings on a closed (System-owned,
/// 0-byte) Advance PDA directly to `recipient`.
pub fn plan_sweep_closed_advance(
    pda_is_closed_system_account: bool,
    vault_balance: u64,
) -> Result<SweepClosedPlan, ExtensionCreditCoreError> {
    if !pda_is_closed_system_account {
        return Err(ExtensionCreditCoreError::InvalidLamportSource);
    }
    Ok(SweepClosedPlan {
        to_recipient: vault_balance,
        remaining_balance: 0,
    })
}

/// Effective rent floor for an `Advance` vault (`F-P0-05` / `S03-P0-03`).
///
/// Returns `max(pinned_rent_lamports, live_rent_lamports)` so:
/// - A rent drop (e.g. SIMD-0194 lowering lamports/byte-year) can NEVER unlock
///   the backer's deposited rent as "routed earnings" (forging recoupment or
///   diverting the backer's rent to the recipient).
/// - A rent increase (or a legacy pre-upgrade account with `pinned_rent_lamports == 0`)
///   still respects `live_rent_lamports` so the account remains rent-exempt.
pub fn effective_rent_floor(pinned_rent_lamports: u64, live_rent_lamports: u64) -> u64 {
    if pinned_rent_lamports > live_rent_lamports {
        pinned_rent_lamports
    } else {
        live_rent_lamports
    }
}

/// How `route_and_recoup` should deliver a planned lamport payout (`F-P0-04` / `S03-P0-01`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum CreditabilityDisposition {
    /// Target account can be credited directly (`amount` lamports transferred to target).
    Direct = 0,
    /// Target is an empty System account whose post-credit balance would still be
    /// below Solana's 0-byte rent-exempt minimum (`InsufficientFundsForRent`).
    /// Retain the sub-rent dust in the vault instead of reverting the transaction.
    RetainSubRentDust = 1,
    /// Target is permanently uncreditable (executable or forbidden builtin/sysvar).
    /// Redirect the payout to the protocol fallback destination.
    RedirectToFallback = 2,
}

/// Pure Aeneas-clean classification of a planned lamport delivery (`F-P0-04` / `S03-P0-01`).
pub fn classify_delivery(
    amount: u64,
    is_permanently_uncreditable: bool,
    is_empty_system_account: bool,
    current_lamports: u64,
    zero_byte_rent_floor: u64,
) -> CreditabilityDisposition {
    if amount == 0 {
        return CreditabilityDisposition::Direct;
    }
    if is_permanently_uncreditable {
        return CreditabilityDisposition::RedirectToFallback;
    }
    if is_empty_system_account && current_lamports.saturating_add(amount) < zero_byte_rent_floor {
        return CreditabilityDisposition::RetainSubRentDust;
    }
    CreditabilityDisposition::Direct
}

/// Returns `true` iff residual `surplus` above `rent_floor` on a fully-recouped
/// `Advance` PDA cannot be delivered to `recipient` via `route_and_recoup`
/// (either `recipient` is permanently uncreditable, OR `recipient` is an empty
/// System account and `recipient_lamports + surplus < zero_byte_rent_floor`),
/// allowing `close_advance` to break the 1-lamport dust / executable-recipient
/// deadlock (`F-P0-04` / `S03-P0-01`) while still rejecting `VaultNotDrained`
/// whenever `recipient` IS creditable.
pub fn can_sweep_surplus_on_close(
    surplus: u64,
    recipient_permanently_uncreditable: bool,
    recipient_is_empty_system: bool,
    recipient_lamports: u64,
    zero_byte_rent_floor: u64,
) -> bool {
    if surplus == 0 {
        return false;
    }
    match classify_delivery(
        surplus,
        recipient_permanently_uncreditable,
        recipient_is_empty_system,
        recipient_lamports,
        zero_byte_rent_floor,
    ) {
        CreditabilityDisposition::Direct => false,
        CreditabilityDisposition::RetainSubRentDust
        | CreditabilityDisposition::RedirectToFallback => true,
    }
}

/// Pure Aeneas-clean check that an advance has reached the minimum maturity
/// window (`opened_at + MIN_DEFAULT_MATURITY_SECS`) before `mark_default`
/// may be called (P2-03).
pub fn is_default_mature(opened_at: i64, now: i64) -> Result<bool, ExtensionCreditCoreError> {
    let matures_at = opened_at
        .checked_add(MIN_DEFAULT_MATURITY_SECS)
        .ok_or(ExtensionCreditCoreError::ArithmeticOverflow)?;
    Ok(now >= matures_at)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RENT_FLOOR: u64 = 1_678_080;

    #[test]
    fn open_advance_validates_all_preconditions_and_plans_p1_03_flows() {
        assert_eq!(
            plan_open_advance(
                MIN_ADVANCE_LAMPORTS.checked_sub(1).unwrap(),
                0,
                RENT_FLOOR,
                false,
                true,
                true,
                true,
                false,
                MIN_EXTENSION_BOND_LAMPORTS,
                MIN_EXTENSION_BOND_LAMPORTS,
                1_700_000_000,
            ),
            Err(ExtensionCreditCoreError::AdvanceTooLow)
        );

        assert_eq!(
            plan_open_advance(
                MIN_ADVANCE_LAMPORTS,
                0,
                RENT_FLOOR,
                true,
                true,
                true,
                true,
                false,
                MIN_EXTENSION_BOND_LAMPORTS,
                MIN_EXTENSION_BOND_LAMPORTS,
                1_700_000_000,
            ),
            Err(ExtensionCreditCoreError::SelfAdvance)
        );

        assert_eq!(
            plan_open_advance(
                MIN_ADVANCE_LAMPORTS,
                0,
                RENT_FLOOR,
                false,
                true,
                false,
                true,
                false,
                MIN_EXTENSION_BOND_LAMPORTS,
                MIN_EXTENSION_BOND_LAMPORTS,
                1_700_000_000,
            ),
            Err(ExtensionCreditCoreError::MissingActiveExtension)
        );
        assert_eq!(
            plan_open_advance(
                MIN_ADVANCE_LAMPORTS,
                0,
                RENT_FLOOR,
                false,
                true,
                true,
                false,
                false,
                MIN_EXTENSION_BOND_LAMPORTS,
                MIN_EXTENSION_BOND_LAMPORTS,
                1_700_000_000,
            ),
            Err(ExtensionCreditCoreError::MissingActiveExtension)
        );

        assert_eq!(
            plan_open_advance(
                MIN_ADVANCE_LAMPORTS,
                0,
                RENT_FLOOR,
                false,
                true,
                true,
                true,
                true,
                MIN_EXTENSION_BOND_LAMPORTS,
                MIN_EXTENSION_BOND_LAMPORTS,
                1_700_000_000,
            ),
            Err(ExtensionCreditCoreError::ExtensionUnbonding)
        );

        assert_eq!(
            plan_open_advance(
                MIN_ADVANCE_LAMPORTS,
                0,
                RENT_FLOOR,
                false,
                true,
                true,
                true,
                false,
                MIN_EXTENSION_BOND_LAMPORTS.checked_sub(1).unwrap(),
                MIN_EXTENSION_BOND_LAMPORTS,
                1_700_000_000,
            ),
            Err(ExtensionCreditCoreError::InsufficientExtensionBond)
        );

        assert_eq!(
            plan_open_advance(
                MIN_ADVANCE_LAMPORTS,
                0,
                RENT_FLOOR,
                false,
                false,
                true,
                true,
                false,
                MIN_EXTENSION_BOND_LAMPORTS,
                MIN_EXTENSION_BOND_LAMPORTS,
                1_700_000_000,
            ),
            Err(ExtensionCreditCoreError::AdvanceAlreadyActive)
        );

        let plan = plan_open_advance(
            2_500_000,
            500_000,
            RENT_FLOOR,
            false,
            true,
            true,
            true,
            false,
            MIN_EXTENSION_BOND_LAMPORTS,
            MIN_EXTENSION_BOND_LAMPORTS,
            1_700_000_000,
        )
        .unwrap();
        assert_eq!(plan.flows.pre_existing_to_recipient, 500_000);
        assert_eq!(plan.flows.backer_to_recipient, 2_500_000);
        assert_eq!(plan.flows.backer_to_advance_rent, RENT_FLOOR);
        assert_eq!(plan.next_state.status, AdvanceStatusCore::Active);
        assert_eq!(plan.next_state.principal_lamports, 2_500_000);
        assert_eq!(plan.next_state.recouped_lamports, 0);
        assert_eq!(plan.next_state.opened_at, 1_700_000_000);
    }

    #[test]
    fn recoup_waterfall_conserves_lamports_and_transitions_active_to_recouped() {
        let open = plan_open_advance(
            2_600_000,
            0,
            RENT_FLOOR,
            false,
            true,
            true,
            true,
            false,
            MIN_EXTENSION_BOND_LAMPORTS,
            MIN_EXTENSION_BOND_LAMPORTS,
            100,
        )
        .unwrap()
        .next_state;

        let bal1 = RENT_FLOOR.checked_add(1_000_000).unwrap();
        let r1 = plan_recoup(open, bal1, RENT_FLOOR).unwrap();
        assert_eq!(r1.to_backer, 1_000_000);
        assert_eq!(r1.to_recipient, 0);
        assert_eq!(r1.new_recouped, 1_000_000);
        assert_eq!(r1.remaining_balance, RENT_FLOOR);
        assert_eq!(r1.next_state.status, AdvanceStatusCore::Active);
        assert_eq!(
            r1.to_backer
                .checked_add(r1.to_recipient)
                .unwrap()
                .checked_add(r1.remaining_balance)
                .unwrap(),
            bal1
        );

        let bal2 = RENT_FLOOR.checked_add(5_000_000).unwrap();
        let r2 = plan_recoup(r1.next_state, bal2, RENT_FLOOR).unwrap();
        assert_eq!(r2.to_backer, 1_600_000);
        assert_eq!(r2.to_recipient, 3_400_000);
        assert_eq!(r2.new_recouped, 2_600_000);
        assert_eq!(r2.remaining_balance, RENT_FLOOR);
        assert_eq!(r2.next_state.status, AdvanceStatusCore::Recouped);
        assert_eq!(
            r2.to_backer
                .checked_add(r2.to_recipient)
                .unwrap()
                .checked_add(r2.remaining_balance)
                .unwrap(),
            bal2
        );

        let bal3 = RENT_FLOOR.checked_add(750_000).unwrap();
        let r3 = plan_recoup(r2.next_state, bal3, RENT_FLOOR).unwrap();
        assert_eq!(r3.to_backer, 0);
        assert_eq!(r3.to_recipient, 750_000);
        assert_eq!(r3.new_recouped, 2_600_000);
        assert_eq!(r3.remaining_balance, RENT_FLOOR);
        assert_eq!(r3.next_state.status, AdvanceStatusCore::Recouped);

        assert_eq!(
            plan_close_advance(r2.next_state, bal3, RENT_FLOOR, true),
            Err(ExtensionCreditCoreError::VaultNotDrained)
        );
        assert_eq!(
            plan_close_advance(r2.next_state, RENT_FLOOR, RENT_FLOOR, false),
            Err(ExtensionCreditCoreError::NotBacker)
        );
        let closed = plan_close_advance(r3.next_state, RENT_FLOOR, RENT_FLOOR, true).unwrap();
        assert_eq!(closed.rent_to_backer, RENT_FLOOR);
        assert_eq!(closed.next_state.status, AdvanceStatusCore::Closed);

        assert_eq!(
            plan_recoup(closed.next_state, bal3, RENT_FLOOR),
            Err(ExtensionCreditCoreError::InvalidLamportSource)
        );
        assert_eq!(
            plan_mark_default(closed.next_state, bal3, RENT_FLOOR, true, true),
            Err(ExtensionCreditCoreError::InvalidLamportSource)
        );
        assert_eq!(
            plan_close_advance(closed.next_state, RENT_FLOOR, RENT_FLOOR, true),
            Err(ExtensionCreditCoreError::InvalidLamportSource)
        );
    }

    #[test]
    fn recoup_handles_below_rent_floor_u64_max_and_corrupted_over_recouped_state() {
        let active = advance_state_from_live(2_000_000, 500_000, 100);

        let below_rent = RENT_FLOOR.checked_sub(1).unwrap();
        let low = plan_recoup(active, below_rent, RENT_FLOOR).unwrap();
        assert_eq!(low.to_backer, 0);
        assert_eq!(low.to_recipient, 0);
        assert_eq!(low.remaining_balance, below_rent);
        assert_eq!(low.next_state.status, AdvanceStatusCore::Active);

        let high = plan_recoup(active, u64::MAX, RENT_FLOOR).unwrap();
        assert_eq!(high.to_backer, 1_500_000);
        assert_eq!(
            high.to_backer
                .checked_add(high.to_recipient)
                .unwrap()
                .checked_add(high.remaining_balance)
                .unwrap(),
            u64::MAX
        );
        assert_eq!(high.next_state.status, AdvanceStatusCore::Recouped);

        let corrupted = advance_state_from_live(1_000_000, 1_000_001, 100);
        assert_eq!(
            plan_recoup(corrupted, RENT_FLOOR.checked_add(100).unwrap(), RENT_FLOOR),
            Err(ExtensionCreditCoreError::ArithmeticOverflow)
        );
    }

    #[test]
    fn mark_default_rejects_recouped_covered_vaults_and_invalid_callers() {
        let active = advance_state_from_live(2_600_000, 1_000_000, 100);
        let bal_surplus = RENT_FLOOR.checked_add(5_400_000).unwrap();
        let bal_exact = RENT_FLOOR.checked_add(1_600_000).unwrap();
        let bal_partial = RENT_FLOOR.checked_add(600_000).unwrap();

        assert_eq!(
            plan_mark_default(active, bal_partial, RENT_FLOOR, false, true),
            Err(ExtensionCreditCoreError::NotBacker)
        );
        assert_eq!(
            plan_mark_default(active, bal_partial, RENT_FLOOR, true, false),
            Err(ExtensionCreditCoreError::InvalidRecipient)
        );

        let recouped = advance_state_from_live(2_600_000, 2_600_000, 100);
        assert_eq!(
            plan_mark_default(recouped, RENT_FLOOR, RENT_FLOOR, true, true),
            Err(ExtensionCreditCoreError::AlreadyFullyRecouped)
        );

        // LOW-03: available >= outstanding (both exact coverage and surplus) MUST reject
        // with AlreadyFullyRecouped so callers use route_and_recoup + close_advance.
        assert_eq!(
            plan_mark_default(active, bal_exact, RENT_FLOOR, true, true),
            Err(ExtensionCreditCoreError::AlreadyFullyRecouped)
        );
        assert_eq!(
            plan_mark_default(active, bal_surplus, RENT_FLOOR, true, true),
            Err(ExtensionCreditCoreError::AlreadyFullyRecouped)
        );

        let def = plan_mark_default(active, bal_partial, RENT_FLOOR, true, true).unwrap();
        assert_eq!(def.to_backer, 600_000);
        assert_eq!(def.to_recipient, 0);
        assert_eq!(def.new_recouped, 1_600_000);
        assert_eq!(def.remaining_balance, RENT_FLOOR);
        assert_eq!(def.rent_to_backer, RENT_FLOOR);
        assert_eq!(def.next_state.status, AdvanceStatusCore::Defaulted);
        assert_eq!(
            def.to_backer
                .checked_add(def.to_recipient)
                .unwrap()
                .checked_add(def.rent_to_backer)
                .unwrap(),
            bal_partial
        );

        assert_eq!(
            plan_recoup(def.next_state, bal_partial, RENT_FLOOR),
            Err(ExtensionCreditCoreError::InvalidLamportSource)
        );
        assert_eq!(
            plan_mark_default(def.next_state, bal_partial, RENT_FLOOR, true, true),
            Err(ExtensionCreditCoreError::InvalidLamportSource)
        );
        assert_eq!(
            plan_close_advance(def.next_state, RENT_FLOOR, RENT_FLOOR, true),
            Err(ExtensionCreditCoreError::InvalidLamportSource)
        );
    }

    #[test]
    fn close_advance_rejects_unrecouped_and_sweep_closed_requires_system_account() {
        let active = advance_state_from_live(2_000_000, 1_999_999, 100);
        assert_eq!(
            plan_close_advance(active, RENT_FLOOR, RENT_FLOOR, true),
            Err(ExtensionCreditCoreError::NotFullyRecouped)
        );

        assert_eq!(
            plan_sweep_closed_advance(false, 500_000),
            Err(ExtensionCreditCoreError::InvalidLamportSource)
        );
        let sweep = plan_sweep_closed_advance(true, 500_000).unwrap();
        assert_eq!(sweep.to_recipient, 500_000);
        assert_eq!(sweep.remaining_balance, 0);

        let sweep_zero = plan_sweep_closed_advance(true, 0).unwrap();
        assert_eq!(sweep_zero.to_recipient, 0);
        assert_eq!(sweep_zero.remaining_balance, 0);
    }

    #[test]
    fn exhaustive_grid_conserves_lamports_and_enforces_recouped_bounds() {
        for principal in [1_000_000u64, 2_600_000, 10_000_000] {
            for recouped in [0u64, 500_000, principal] {
                let st = advance_state_from_live(principal, recouped, 1_700_000_000);
                let outstanding = principal.checked_sub(recouped).unwrap();
                for incoming in [0u64, 1, 499_999, 1_500_000, 20_000_000] {
                    let bal = RENT_FLOOR.checked_add(incoming).unwrap();
                    let r = plan_recoup(st, bal, RENT_FLOOR).unwrap();
                    assert_eq!(
                        r.to_backer
                            .checked_add(r.to_recipient)
                            .unwrap()
                            .checked_add(r.remaining_balance)
                            .unwrap(),
                        bal
                    );
                    assert_eq!(r.to_backer.checked_add(r.to_recipient).unwrap(), incoming);
                    assert!(r.new_recouped <= principal);
                    assert!(r.new_recouped >= recouped);
                    assert_eq!(r.remaining_balance, RENT_FLOOR);
                    if recouped < principal && incoming < outstanding {
                        let d = plan_mark_default(st, bal, RENT_FLOOR, true, true).unwrap();
                        assert_eq!(
                            d.to_backer
                                .checked_add(d.to_recipient)
                                .unwrap()
                                .checked_add(d.rent_to_backer)
                                .unwrap(),
                            bal
                        );
                        assert_eq!(d.to_recipient, 0);
                        assert!(d.new_recouped < principal);
                        assert_eq!(d.next_state.status, AdvanceStatusCore::Defaulted);
                    } else {
                        assert_eq!(
                            plan_mark_default(st, bal, RENT_FLOOR, true, true),
                            Err(ExtensionCreditCoreError::AlreadyFullyRecouped)
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn f_p0_05_simd_0194_rent_drop_cannot_forge_recoupment_or_confiscate_backer_rent() {
        let pinned_rent: u64 = RENT_FLOOR; // 1_678_080 at open_advance
        let simd_0194_live_rent: u64 = 621_000;
        let floor = effective_rent_floor(pinned_rent, simd_0194_live_rent);
        assert_eq!(floor, pinned_rent);

        // Legacy account with pinned_rent == 0 transparently falls back to live rent.
        assert_eq!(
            effective_rent_floor(0, simd_0194_live_rent),
            simd_0194_live_rent
        );
        // Rent increase still respects live rent.
        assert_eq!(effective_rent_floor(pinned_rent, 2_500_000), 2_500_000);

        // Fresh 1_000_000 advance holding only pinned_rent after SIMD-0194 rent drop:
        // zero forged recoupment, zero lamports drained to recipient, default still works,
        // and close after real earnings returns full pinned_rent to backer.
        let active = advance_state_from_live(1_000_000, 0, 1_765_000_000);
        let r = plan_recoup(active, pinned_rent, floor).unwrap();
        assert_eq!(r.to_backer, 0);
        assert_eq!(r.to_recipient, 0);
        assert_eq!(r.new_recouped, 0);
        assert_eq!(r.remaining_balance, pinned_rent);

        let def = plan_mark_default(active, pinned_rent, floor, true, true).unwrap();
        assert_eq!(def.to_backer, 0);
        assert_eq!(def.rent_to_backer, pinned_rent);

        let earned = pinned_rent.checked_add(1_000_000).unwrap();
        let r_paid = plan_recoup(active, earned, floor).unwrap();
        assert_eq!(r_paid.to_backer, 1_000_000);
        assert_eq!(r_paid.to_recipient, 0);
        assert_eq!(r_paid.remaining_balance, pinned_rent);
        assert_eq!(r_paid.next_state.status, AdvanceStatusCore::Recouped);

        let closed = plan_close_advance(r_paid.next_state, pinned_rent, floor, true).unwrap();
        assert_eq!(closed.rent_to_backer, pinned_rent);
    }

    #[test]
    fn f_p0_04_classify_delivery_and_close_sweep_break_dust_and_executable_deadlocks() {
        const ZERO_BYTE_RENT: u64 = 890_880;

        // Zero amount is always Direct (no-op).
        assert_eq!(
            classify_delivery(0, true, true, 0, ZERO_BYTE_RENT),
            CreditabilityDisposition::Direct
        );
        // Executable / forbidden recipient -> RedirectToFallback regardless of balance.
        assert_eq!(
            classify_delivery(10_000_000, true, false, 5_000_000, ZERO_BYTE_RENT),
            CreditabilityDisposition::RedirectToFallback
        );
        assert!(can_sweep_surplus_on_close(
            10_000_000,
            true,
            false,
            5_000_000,
            ZERO_BYTE_RENT
        ));
        // 0-lamport empty System recipient + 1-lamport dust -> RetainSubRentDust, sweepable on close.
        assert_eq!(
            classify_delivery(1, false, true, 0, ZERO_BYTE_RENT),
            CreditabilityDisposition::RetainSubRentDust
        );
        assert!(can_sweep_surplus_on_close(
            1,
            false,
            true,
            0,
            ZERO_BYTE_RENT
        ));
        assert!(can_sweep_surplus_on_close(
            ZERO_BYTE_RENT.checked_sub(1).unwrap(),
            false,
            true,
            0,
            ZERO_BYTE_RENT
        ));
        // 0-lamport empty System recipient + >= ZERO_BYTE_RENT -> Direct, NOT sweepable on close!
        assert_eq!(
            classify_delivery(ZERO_BYTE_RENT, false, true, 0, ZERO_BYTE_RENT),
            CreditabilityDisposition::Direct
        );
        assert!(!can_sweep_surplus_on_close(
            ZERO_BYTE_RENT,
            false,
            true,
            0,
            ZERO_BYTE_RENT
        ));
        // Funded normal wallet + 1-lamport payout -> Direct, NOT sweepable on close!
        assert_eq!(
            classify_delivery(1, false, true, ZERO_BYTE_RENT, ZERO_BYTE_RENT),
            CreditabilityDisposition::Direct
        );
        assert!(!can_sweep_surplus_on_close(
            1,
            false,
            true,
            ZERO_BYTE_RENT,
            ZERO_BYTE_RENT
        ));
    }

    #[test]
    fn p2_03_is_default_mature_enforces_24h_boundary_and_overflow_safety() {
        let opened_at: i64 = 1_765_000_000;
        assert_eq!(is_default_mature(opened_at, opened_at), Ok(false));
        assert_eq!(
            is_default_mature(
                opened_at,
                opened_at
                    .checked_add(MIN_DEFAULT_MATURITY_SECS)
                    .unwrap()
                    .checked_sub(1)
                    .unwrap()
            ),
            Ok(false)
        );
        assert_eq!(
            is_default_mature(
                opened_at,
                opened_at.checked_add(MIN_DEFAULT_MATURITY_SECS).unwrap()
            ),
            Ok(true)
        );
        assert_eq!(
            is_default_mature(i64::MAX, i64::MAX),
            Err(ExtensionCreditCoreError::ArithmeticOverflow)
        );
    }

    #[test]
    #[allow(clippy::arithmetic_side_effects)]
    fn isa_chain_gap_4_stateful_advance_lifecycle_sequence_fuzzer() {
        // Deterministic SplitMix64 PRNG (zero new crate deps, --locked safe).
        struct Rng(u64);
        impl Rng {
            fn next_u64(&mut self) -> u64 {
                self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
                let mut z = self.0;
                z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
                z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
                z ^ (z >> 31)
            }
            fn range_u64(&mut self, lo: u64, hi_excl: u64) -> u64 {
                lo + (self.next_u64() % (hi_excl - lo))
            }
            fn coin(&mut self) -> bool {
                (self.next_u64() & 1) == 1
            }
        }

        const ZERO_BYTE_RENT: u64 = 890_880;
        let mut rng = Rng(0x15a_e0c0_0004_u64);

        // Run 200 multi-cycle lifecycles x 32 steps = 6,400+ state transitions.
        for _cycle in 0..200 {
            let mut now = 1_765_000_000i64;
            let mut pda_open = false;
            let mut state: Option<CoreAdvanceState> = None;
            let mut pinned_rent: u64 = 0;
            let mut live_rent: u64 = RENT_FLOOR;
            let mut vault_balance: u64 = 0;
            let mut backer_balance: u64 = 0;
            let mut recipient_balance: u64 = 0;
            let mut fallback_balance: u64 = 0;
            let mut total_injected: u128 = 0;

            let recipient_exec = rng.range_u64(0, 5) == 0;
            let recipient_empty_sys = !recipient_exec && rng.coin();
            if !recipient_empty_sys && !recipient_exec {
                // Funded normal wallet
                recipient_balance = ZERO_BYTE_RENT;
                total_injected += u128::from(ZERO_BYTE_RENT);
            }

            // Seed occasional pre-existing late-payout dust on closed PDA before first open.
            let pre_dust = if rng.coin() {
                rng.range_u64(1, 2_000_000)
            } else {
                0
            };
            vault_balance += pre_dust;
            total_injected += u128::from(pre_dust);

            for _step in 0..32 {
                now += rng.range_u64(0, 120_000) as i64;
                let act = rng.range_u64(0, 8);

                match act {
                    0 => {
                        // open_advance (with any pre-existing dust on the closed PDA)
                        let principal = if rng.range_u64(0, 8) == 0 {
                            rng.range_u64(0, MIN_ADVANCE_LAMPORTS) // should reject AdvanceTooLow
                        } else {
                            rng.range_u64(MIN_ADVANCE_LAMPORTS, 15_000_001)
                        };
                        let is_self = rng.range_u64(0, 10) == 0;
                        let is_unbonding = rng.range_u64(0, 10) == 0;
                        let bond = if rng.range_u64(0, 10) == 0 {
                            MIN_EXTENSION_BOND_LAMPORTS - 1
                        } else {
                            MIN_EXTENSION_BOND_LAMPORTS
                        };
                        let res = plan_open_advance(
                            principal,
                            vault_balance,
                            live_rent,
                            is_self,
                            !pda_open,
                            true,
                            true,
                            is_unbonding,
                            bond,
                            MIN_EXTENSION_BOND_LAMPORTS,
                            now,
                        );
                        if pda_open {
                            // Never allow opening over an already-active Advance PDA
                            assert!(res.is_err());
                        } else if let Ok(plan) = res {
                            // Backer injects advance + rent into the system; pre_existing drains to recipient/fallback
                            total_injected += u128::from(plan.flows.backer_to_recipient)
                                + u128::from(plan.flows.backer_to_advance_rent);
                            assert_eq!(plan.flows.pre_existing_to_recipient, vault_balance);
                            let pre_out = plan.flows.pre_existing_to_recipient;
                            vault_balance -= pre_out;
                            if recipient_exec {
                                fallback_balance += pre_out + plan.flows.backer_to_recipient;
                            } else {
                                recipient_balance += pre_out + plan.flows.backer_to_recipient;
                            }
                            vault_balance += plan.flows.backer_to_advance_rent;
                            pinned_rent = live_rent;
                            state = Some(plan.next_state);
                            pda_open = true;
                            assert_eq!(vault_balance, pinned_rent);
                        }
                    }
                    1 | 2 => {
                        // External earnings routed to the Advance PDA (both while open & while closed,
                        // including sub-rent 1-lamport dust and large payouts!).
                        let incoming = match rng.range_u64(0, 4) {
                            0 => rng.range_u64(1, 500),                    // tiny dust
                            1 => rng.range_u64(1, ZERO_BYTE_RENT),         // sub-rent
                            2 => rng.range_u64(ZERO_BYTE_RENT, 5_000_000), // medium
                            _ => rng.range_u64(5_000_000, 20_000_000),     // large
                        };
                        vault_balance += incoming;
                        total_injected += u128::from(incoming);
                    }
                    3 => {
                        // Simulate SIMD-0194 downward rent drop OR upward rent hike.
                        live_rent = match rng.range_u64(0, 3) {
                            0 => 621_000,    // SIMD-0194 drop below pinned
                            1 => RENT_FLOOR, // baseline
                            _ => 2_500_000,  // rent hike above pinned
                        };
                    }
                    4 | 5 => {
                        // route_and_recoup with effective_rent_floor = max(pinned, live)
                        // and classify_delivery handling Direct / RetainSubRentDust / RedirectToFallback!
                        if let Some(st) = state {
                            let floor = effective_rent_floor(pinned_rent, live_rent);
                            assert_eq!(floor, pinned_rent.max(live_rent));
                            if !pda_open {
                                assert_eq!(
                                    plan_recoup(st, vault_balance, floor),
                                    Err(ExtensionCreditCoreError::InvalidLamportSource)
                                );
                            } else {
                                let bal_before = vault_balance;
                                let plan = plan_recoup(st, vault_balance, floor).unwrap();
                                assert_eq!(
                                    u128::from(plan.to_backer)
                                        + u128::from(plan.to_recipient)
                                        + u128::from(plan.remaining_balance),
                                    u128::from(bal_before)
                                );
                                assert!(plan.new_recouped <= st.principal_lamports);
                                assert!(plan.new_recouped >= st.recouped_lamports);
                                if bal_before >= floor {
                                    assert_eq!(plan.remaining_balance, floor);
                                }
                                // SIMD-0194 safety: downward rent drop can NEVER forge recoupment!
                                if bal_before == pinned_rent && live_rent < pinned_rent {
                                    assert_eq!(plan.to_backer, 0);
                                    assert_eq!(plan.to_recipient, 0);
                                    assert_eq!(plan.new_recouped, st.recouped_lamports);
                                }

                                // Apply backer leg (always creditable in model)
                                vault_balance -= plan.to_backer;
                                backer_balance += plan.to_backer;

                                // Classify recipient delivery leg (F-P0-04)
                                let disp = classify_delivery(
                                    plan.to_recipient,
                                    recipient_exec,
                                    recipient_empty_sys,
                                    recipient_balance,
                                    ZERO_BYTE_RENT,
                                );
                                match disp {
                                    CreditabilityDisposition::Direct => {
                                        vault_balance -= plan.to_recipient;
                                        recipient_balance += plan.to_recipient;
                                    }
                                    CreditabilityDisposition::RedirectToFallback => {
                                        vault_balance -= plan.to_recipient;
                                        fallback_balance += plan.to_recipient;
                                    }
                                    CreditabilityDisposition::RetainSubRentDust => {
                                        // Retained in vault until topped up or swept on close!
                                    }
                                }
                                state = Some(plan.next_state);
                            }
                        }
                    }
                    6 => {
                        // close_advance (including dust/executable surplus sweep check)
                        if let Some(st) = state {
                            let floor = effective_rent_floor(pinned_rent, live_rent);
                            if !pda_open {
                                assert_eq!(
                                    plan_close_advance(st, vault_balance, floor, true),
                                    Err(ExtensionCreditCoreError::InvalidLamportSource)
                                );
                            } else {
                                let surplus = vault_balance.saturating_sub(floor);
                                if surplus > 0
                                    && outstanding_lamports(st).unwrap() == 0
                                    && can_sweep_surplus_on_close(
                                        surplus,
                                        recipient_exec,
                                        recipient_empty_sys,
                                        recipient_balance,
                                        ZERO_BYTE_RENT,
                                    )
                                {
                                    // Uncreditable residual dust swept to fallback before closing
                                    vault_balance -= surplus;
                                    fallback_balance += surplus;
                                }
                                if let Ok(closed) =
                                    plan_close_advance(st, vault_balance, floor, true)
                                {
                                    assert_eq!(closed.rent_to_backer, vault_balance);
                                    backer_balance += closed.rent_to_backer;
                                    vault_balance = 0;
                                    state = Some(closed.next_state);
                                    pda_open = false;
                                }
                            }
                        }
                    }
                    _ => {
                        // mark_default (when open and mature) OR sweep_closed_advance (when closed)
                        if pda_open {
                            if let Some(st) = state {
                                let floor = effective_rent_floor(pinned_rent, live_rent);
                                let mature = is_default_mature(st.opened_at, now).unwrap();
                                if mature {
                                    if let Ok(def) =
                                        plan_mark_default(st, vault_balance, floor, true, true)
                                    {
                                        assert_eq!(def.to_recipient, 0);
                                        assert!(def.new_recouped < st.principal_lamports);
                                        assert_eq!(
                                            u128::from(def.to_backer)
                                                + u128::from(def.rent_to_backer),
                                            u128::from(vault_balance)
                                        );
                                        backer_balance += def.to_backer + def.rent_to_backer;
                                        vault_balance = 0;
                                        state = Some(def.next_state);
                                        pda_open = false;
                                    }
                                }
                            }
                        } else {
                            let sweep = plan_sweep_closed_advance(true, vault_balance).unwrap();
                            assert_eq!(sweep.to_recipient, vault_balance);
                            assert_eq!(sweep.remaining_balance, 0);
                            vault_balance = 0;
                            if recipient_exec {
                                fallback_balance += sweep.to_recipient;
                            } else {
                                recipient_balance += sweep.to_recipient;
                            }
                        }
                    }
                }

                // Core invariants checked after EVERY step:
                // 1. Exact lamport conservation across vault + backer + recipient + fallback!
                let live_total = u128::from(vault_balance)
                    + u128::from(backer_balance)
                    + u128::from(recipient_balance)
                    + u128::from(fallback_balance);
                assert_eq!(
                    live_total, total_injected,
                    "lamport conservation violated on cycle {_cycle}, step {_step}"
                );
                // 2. recouped <= principal always!
                if let Some(st) = state {
                    assert!(st.recouped_lamports <= st.principal_lamports);
                }
            }

            // Any lamports left on a closed PDA at the end MUST be 100% recoverable via sweep_closed_advance.
            if !pda_open && vault_balance > 0 {
                let sweep = plan_sweep_closed_advance(true, vault_balance).unwrap();
                assert_eq!(sweep.to_recipient, vault_balance);
                assert_eq!(sweep.remaining_balance, 0);
            }
        }
    }
}
