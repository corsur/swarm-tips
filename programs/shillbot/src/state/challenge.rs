use anchor_lang::prelude::*;

#[account]
pub struct Challenge {
    pub task_id: u64,
    pub challenger: Pubkey,
    pub bond_lamports: u64,
    /// True if challenger is the task's client.
    pub is_client_challenge: bool,
    pub created_at: i64,
    pub resolved: bool,
    pub challenger_won: bool,
    /// Client pubkey bytes of the challenged `Task`, binding this Challenge PDA
    /// to `(task_id, task.client)` without changing account layout (occupies the
    /// former 32-byte `_reserved` slot in-place; MED-02).
    pub task_client: [u8; 32],
    pub bump: u8,
}

impl Challenge {
    // 8 + 8 + 32 + 8 + 1 + 8 + 1 + 1 + 32 + 1 = 100
    pub const SPACE: usize = 8   // discriminator
        + 8    // task_id
        + 32   // challenger
        + 8    // bond_lamports
        + 1    // is_client_challenge
        + 8    // created_at
        + 1    // resolved
        + 1    // challenger_won
        + 32   // task_client
        + 1; // bump

    pub fn to_core_state(&self) -> shillbot_core::CoreChallengeState {
        shillbot_core::CoreChallengeState {
            bond_lamports: self.bond_lamports,
            is_client_challenge: self.is_client_challenge,
            created_at: self.created_at,
            resolved: self.resolved,
            challenger_won: self.challenger_won,
        }
    }
}

#[account]
pub struct SessionDelegate {
    /// The agent who delegated.
    pub agent: Pubkey,
    /// The session key (MCP server holds this).
    pub delegate: Pubkey,
    /// Bitmask: 0x01 = claim_task, 0x02 = submit_work.
    pub allowed_instructions: u8,
    pub created_at: i64,
    /// Unix timestamp when this session delegation expires (0 = no expiry).
    pub expires_at: i64,
    /// Reserved space for future fields without reallocation.
    pub _reserved: [u8; 32],
    pub bump: u8,
}

impl SessionDelegate {
    /// Permission bit: session key may call `claim_task_session`.
    pub const CLAIM_TASK_BIT: u8 = 0x01;
    /// Permission bit: session key may call `submit_work_session`.
    pub const SUBMIT_WORK_BIT: u8 = 0x02;
    /// All bits with defined meaning. `create_session` rejects any grant
    /// outside this mask (reject at the boundary — see that handler).
    pub const DEFINED_INSTRUCTION_BITS: u8 = Self::CLAIM_TASK_BIT | Self::SUBMIT_WORK_BIT;

    // 8 + 32 + 32 + 1 + 8 + 8 + 32 + 1 = 122
    pub const SPACE: usize = 8   // discriminator
        + 32   // agent
        + 32   // delegate
        + 1    // allowed_instructions
        + 8    // created_at
        + 8    // expires_at
        + 32   // _reserved
        + 1; // bump

    pub fn to_core_state(&self) -> shillbot_core::CoreSessionState {
        shillbot_core::CoreSessionState {
            allowed_instructions: self.allowed_instructions,
            expires_at: self.expires_at,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn challenge_space_is_100() {
        assert_eq!(Challenge::SPACE, 100);
    }

    #[test]
    fn challenge_task_client_layout_matches_legacy_reserved_bytes() {
        use anchor_lang::Discriminator;

        let challenger = Pubkey::new_unique();
        let client_bytes = [0x42u8; 32];

        let mut bytes = Vec::with_capacity(Challenge::SPACE);
        bytes.extend_from_slice(Challenge::DISCRIMINATOR);
        bytes.extend_from_slice(&7u64.to_le_bytes()); // task_id
        bytes.extend_from_slice(challenger.as_ref()); // challenger
        bytes.extend_from_slice(&500_000u64.to_le_bytes()); // bond_lamports
        bytes.push(1u8); // is_client_challenge
        bytes.extend_from_slice(&1_700_000_000i64.to_le_bytes()); // created_at
        bytes.push(0u8); // resolved
        bytes.push(0u8); // challenger_won
        bytes.extend_from_slice(&client_bytes); // former _reserved, now task_client
        bytes.push(253u8); // bump
        assert_eq!(bytes.len(), Challenge::SPACE);

        let parsed = Challenge::try_deserialize(&mut &bytes[..])
            .expect("legacy Challenge bytes must deserialize cleanly into task_client");
        assert_eq!(parsed.task_id, 7);
        assert_eq!(parsed.challenger, challenger);
        assert_eq!(parsed.bond_lamports, 500_000);
        assert!(parsed.is_client_challenge);
        assert_eq!(parsed.created_at, 1_700_000_000);
        assert!(!parsed.resolved);
        assert!(!parsed.challenger_won);
        assert_eq!(parsed.task_client, client_bytes);
        assert_eq!(parsed.bump, 253);
    }

    #[test]
    fn defined_session_bits_are_claim_and_submit_only() {
        assert_eq!(SessionDelegate::DEFINED_INSTRUCTION_BITS, 0x03);
        // Any bit outside the mask must trip the create_session boundary check.
        for undefined_bit in [0x04u8, 0x08, 0x10, 0x20, 0x40, 0x80] {
            assert_ne!(
                undefined_bit & !SessionDelegate::DEFINED_INSTRUCTION_BITS,
                0
            );
        }
    }

    #[test]
    fn session_delegate_space_is_122() {
        assert_eq!(SessionDelegate::SPACE, 122);
    }
}
