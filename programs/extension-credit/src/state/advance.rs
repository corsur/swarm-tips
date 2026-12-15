use anchor_lang::prelude::*;
use extension_credit_core::{advance_state_from_live, outstanding_lamports, CoreAdvanceState};

use crate::errors::ExtensionCreditError;

/// A backer's advance to a recipient agent. The account **doubles as the
/// earnings-routing vault**: the recipient's Shillbot `payout_to` points at this
/// PDA, so finalized-task lamports accumulate here on top of the rent-exempt
/// minimum, and `route_and_recoup` splits them (backer first, recipient the
/// remainder).
///
/// Seeds: `["advance", backer, recipient]` — one active advance per
/// (backer, recipient) pair. `init` (not `init_if_needed`) prevents
/// resurrection while active; closed (recouped or defaulted) the pair can
/// open again.
#[account]
pub struct Advance {
    /// The backer who fronted the capital and is recouped first.
    pub backer: Pubkey,
    /// The funded agent; earnings route here and the remainder returns to it.
    pub recipient: Pubkey,
    /// Total capital fronted, in lamports — the amount owed before any split
    /// flows to the recipient.
    pub advance_lamports: u64,
    /// Cumulative lamports recouped to the backer so far.
    pub recouped_lamports: u64,
    /// Unix timestamp the advance was opened.
    pub created_at: i64,
    /// PDA bump.
    pub bump: u8,
    /// Rent-exempt floor pinned at `open_advance` (`F-P0-05` / `S03-P0-03`).
    /// Protects the backer's deposited rent against SIMD-0194 rent drops:
    /// `effective_rent_floor` uses `max(rent_lamports, live_rent)`. Legacy
    /// pre-upgrade accounts hold `0` here (from `_reserved`) and fall back to
    /// `live_rent`.
    pub rent_lamports: u64,
    /// Reserved for future fields without reallocation.
    pub _reserved: [u8; 8],
}

impl Advance {
    // 8 + 32 + 32 + 8 + 8 + 8 + 1 + 8 + 8 = 113
    pub const SPACE: usize = 8 + 32 + 32 + 8 + 8 + 8 + 1 + 8 + 8;

    /// Effective rent floor: `max(pinned_rent, live_rent)` (`F-P0-05` / `S03-P0-03`).
    pub fn effective_rent_floor(&self, live_rent_lamports: u64) -> u64 {
        extension_credit_core::effective_rent_floor(self.rent_lamports, live_rent_lamports)
    }

    /// Project on-chain account state into the pure `extension-credit-core` state.
    pub fn to_core_state(&self) -> CoreAdvanceState {
        advance_state_from_live(
            self.advance_lamports,
            self.recouped_lamports,
            self.created_at,
        )
    }

    /// Lamports still owed to the backer.
    pub fn outstanding(&self) -> Result<u64> {
        outstanding_lamports(self.to_core_state())
            .map_err(|err| error!(ExtensionCreditError::from(err)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn advance_space_is_113() {
        assert_eq!(Advance::SPACE, 113);
    }

    #[test]
    fn f_p0_05_legacy_113_byte_advance_deserializes_with_zero_pinned_rent_and_falls_back_to_live_rent(
    ) {
        let backer = Pubkey::new_unique();
        let recipient = Pubkey::new_unique();
        let legacy = Advance {
            backer,
            recipient,
            advance_lamports: 2_000_000,
            recouped_lamports: 500_000,
            created_at: 1_765_000_000,
            bump: 254,
            rent_lamports: 0,
            _reserved: [0u8; 8],
        };
        let mut raw = [0u8; Advance::SPACE];
        legacy.try_serialize(&mut &mut raw[..]).unwrap();
        // Legacy layout had 16 zero bytes at offsets 97..113.
        assert_eq!(&raw[97..113], &[0u8; 16]);

        let decoded = Advance::try_deserialize(&mut &raw[..]).unwrap();
        assert_eq!(decoded.rent_lamports, 0);
        assert_eq!(decoded.effective_rent_floor(1_678_080), 1_678_080);
        assert_eq!(decoded.effective_rent_floor(621_000), 621_000);

        // Pinned rent survives SIMD-0194 rent drops while still respecting rent increases.
        let pinned = Advance {
            rent_lamports: 1_678_080,
            ..legacy
        };
        assert_eq!(pinned.effective_rent_floor(621_000), 1_678_080);
        assert_eq!(pinned.effective_rent_floor(2_500_000), 2_500_000);
    }
}
