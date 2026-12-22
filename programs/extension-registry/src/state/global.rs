use anchor_lang::prelude::*;

/// Registry-wide config: who arbitrates defaults and where slashed bonds go.
/// Set by `initialize` and rotatable via 2-step `update_config` + `accept_authority`.
///
/// Seeds: `["extension_global"]`
#[account]
pub struct GlobalState {
    /// Arbitrates defaults (`default_extension`) and rotates treasury/authority.
    pub authority: Pubkey,
    /// Receives slashed bonds on default.
    pub treasury: Pubkey,
    /// PDA bump.
    pub bump: u8,
    /// Pending authority for 2-step governance rotation (`Pubkey::default()` = none).
    /// Occupies the exact 32-byte `_reserved` slot from the initial 105-byte layout
    /// so existing live Mainnet `GlobalState` accounts deserialize with zero migration.
    pub pending_authority: Pubkey,
}

impl GlobalState {
    // 8 + 32 + 32 + 1 + 32 = 105
    pub const SPACE: usize = 8 + 32 + 32 + 1 + 32;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn global_state_space_is_105_and_legacy_zero_reserved_deserializes_as_none() {
        assert_eq!(GlobalState::SPACE, 105);
        let authority = Pubkey::new_unique();
        let treasury = Pubkey::new_unique();
        let state = GlobalState {
            authority,
            treasury,
            bump: 254,
            pending_authority: Pubkey::default(),
        };
        let mut raw = [0u8; GlobalState::SPACE];
        state.try_serialize(&mut &mut raw[..]).unwrap();
        // Trailing 32 bytes match legacy `_reserved = [0u8; 32]`.
        assert_eq!(&raw[73..105], &[0u8; 32]);
        let decoded = GlobalState::try_deserialize(&mut &raw[..]).unwrap();
        assert_eq!(decoded.authority, authority);
        assert_eq!(decoded.treasury, treasury);
        assert_eq!(decoded.bump, 254);
        assert_eq!(decoded.pending_authority, Pubkey::default());
    }
}
