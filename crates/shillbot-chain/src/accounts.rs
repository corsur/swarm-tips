//! Canonical Shillbot & `extension-credit` on-chain account decoders and timeout-ordering
//! invariants shared across off-chain services (`shillbot-api`, `shillbot-verifier`,
//! `shillbot-attester`, `mcp-server`).

use anchor_lang::{AccountDeserialize, Discriminator};
use sha2::{Digest, Sha256};
use solana_sdk::{account::Account, pubkey::Pubkey};

use crate::{task_pda, ValidationError, EXTENSION_CREDIT_PROGRAM_ID};

/// Default attestation delay on-chain (7 days in seconds).
pub const DEFAULT_ATTESTATION_DELAY_SECS: u32 = 604_800;

/// Default verification timeout on-chain (14 days in seconds).
pub const DEFAULT_VERIFICATION_TIMEOUT_SECS: u32 = 1_209_600;

/// Default oracle staleness window enforced by off-chain task builders/validators (1 hour in seconds).
pub const DEFAULT_STALENESS_WINDOW_SECS: u32 = 3_600;

/// Exact Anchor-serialized byte length of `shillbot::instruction::CreateTask`
/// (`8` disc + `8` nonce + `8` escrow + `32` content_hash + `8` deadline + `8` submit_margin
/// + `8` claim_buffer + `1` platform + `4` att_delay + `4` challenge_window
/// + `4` verify_timeout + `1` requires_approval + `1` verification_kind = `95`).
pub const CREATE_TASK_DATA_LEN: usize = 95;

/// Byte length of `extension_credit::state::Advance` (`8 + 32 + 32 + 8 + 8 + 8 + 1 + 16`).
pub const ADVANCE_ACCOUNT_SPACE: usize = 113;

/// Byte offset of `Task.payout_to` in v2 `shillbot::state::Task` accounts (`315..347`).
pub const TASK_PAYOUT_TO_OFFSET: usize = 315;

/// Byte length of a v2 `shillbot::state::Task` account (`Task::SPACE`).
pub const TASK_FULL_DATA_LEN: usize = shillbot::state::Task::SPACE;

/// Compute the 8-byte Anchor account discriminator (`sha256("account:<Name>")[..8]`).
pub fn anchor_account_discriminator(account_name: &str) -> [u8; 8] {
    let mut hasher = Sha256::new();
    hasher.update(b"account:");
    hasher.update(account_name.as_bytes());
    let hash = hasher.finalize();
    let mut out = [0u8; 8];
    out.copy_from_slice(&hash[..8]);
    out
}

/// Validate that effective `verification_timeout` strictly exceeds effective
/// `attestation_delay + staleness_window` so `expire_task` cannot fire before the
/// oracle attestation window closes (`S02-F01` / `S06-P1-05`).
///
/// Zero overrides resolve to the on-chain defaults (`DEFAULT_ATTESTATION_DELAY_SECS`
/// and `DEFAULT_VERIFICATION_TIMEOUT_SECS`).
pub fn validate_task_timeout_ordering(
    attestation_delay_override: u32,
    verification_timeout_override: u32,
    staleness_window_secs: u32,
) -> Result<(), ValidationError> {
    let effective_attestation_delay = if attestation_delay_override == 0 {
        DEFAULT_ATTESTATION_DELAY_SECS
    } else {
        attestation_delay_override
    };
    let effective_verification_timeout = if verification_timeout_override == 0 {
        DEFAULT_VERIFICATION_TIMEOUT_SECS
    } else {
        verification_timeout_override
    };
    let min_timeout = effective_attestation_delay.saturating_add(staleness_window_secs);
    if effective_verification_timeout <= min_timeout {
        return Err(ValidationError::Rejected(format!(
            "verification_timeout ({effective_verification_timeout}s) must exceed \
             attestation_delay ({effective_attestation_delay}s) + staleness_window ({staleness_window_secs}s)"
        )));
    }
    Ok(())
}

/// Structured decoding failures for on-chain Shillbot and `extension-credit` accounts.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum AccountDecodeError {
    #[error("account {account} is owned by {actual}, expected {expected}")]
    WrongOwner {
        account: Pubkey,
        expected: Pubkey,
        actual: Pubkey,
    },
    #[error("account {account} does not match expected Anchor discriminator")]
    InvalidDiscriminator { account: Pubkey },
    #[error(
        "task account {account} uses legacy pre-v2 layout ({actual_len} bytes; required {required_len} bytes)"
    )]
    LegacyLayout {
        account: Pubkey,
        actual_len: usize,
        required_len: usize,
    },
    #[error("task account {account} does not match canonical PDA seeds for task_id {task_id} and client {client}")]
    NonCanonicalPda {
        account: Pubkey,
        task_id: u64,
        client: Pubkey,
    },
    #[error("corrupt account data for {account}: {reason}")]
    CorruptData { account: Pubkey, reason: String },
}

/// Full decoded on-chain `shillbot::state::Task` v2 account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnChainTaskFull {
    pub task_nonce: [u8; 16],
    pub task_id: u64,
    pub client: Pubkey,
    pub agent: Pubkey,
    pub state: u8,
    pub platform: u8,
    pub escrow_lamports: u64,
    pub composite_score: u64,
    pub payment_amount: u64,
    pub fee_amount: u64,
    pub verified_at: i64,
    pub challenge_deadline: i64,
    pub verification_hash: [u8; 32],
    pub content_hash: [u8; 32],
    pub content_id_hash: [u8; 32],
    pub requires_approval: u8,
    pub verification_kind: u8,
    pub payout_route_kind: u8,
    pub payout_to: Pubkey,
}

/// Pure decoder for a v2 `shillbot::state::Task` PDA account.
///
/// Validates program ownership, Anchor account discriminator, full v2 `Task::SPACE`
/// byte length, Anchor deserialization, and canonical `task_pda(task_id, &client)` seeds.
pub fn decode_on_chain_task_full(
    task_pda_key: Pubkey,
    account: &Account,
) -> Result<OnChainTaskFull, AccountDecodeError> {
    if account.owner != shillbot::ID {
        return Err(AccountDecodeError::WrongOwner {
            account: task_pda_key,
            expected: shillbot::ID,
            actual: account.owner,
        });
    }
    let Some(disc) = account.data.get(..8) else {
        return Err(AccountDecodeError::InvalidDiscriminator {
            account: task_pda_key,
        });
    };
    if disc != <shillbot::state::Task as Discriminator>::DISCRIMINATOR {
        return Err(AccountDecodeError::InvalidDiscriminator {
            account: task_pda_key,
        });
    }
    let required_len = TASK_FULL_DATA_LEN;
    if account.data.len() < required_len {
        return Err(AccountDecodeError::LegacyLayout {
            account: task_pda_key,
            actual_len: account.data.len(),
            required_len,
        });
    }
    let mut slice = account.data.as_slice();
    let task = shillbot::state::Task::try_deserialize(&mut slice).map_err(|e| {
        AccountDecodeError::CorruptData {
            account: task_pda_key,
            reason: e.to_string(),
        }
    })?;
    if task_pda(task.task_id, &task.client) != task_pda_key {
        return Err(AccountDecodeError::NonCanonicalPda {
            account: task_pda_key,
            task_id: task.task_id,
            client: task.client,
        });
    }
    Ok(OnChainTaskFull {
        task_nonce: task.task_nonce,
        task_id: task.task_id,
        client: task.client,
        agent: task.agent,
        state: task.state as u8,
        platform: task.platform,
        escrow_lamports: task.escrow_lamports,
        composite_score: task.composite_score,
        payment_amount: task.payment_amount,
        fee_amount: task.fee_amount,
        verified_at: task.verified_at,
        challenge_deadline: task.challenge_deadline,
        verification_hash: task.verification_hash,
        content_hash: task.content_hash,
        content_id_hash: task.content_id_hash,
        requires_approval: task.requires_approval,
        verification_kind: task.verification_kind,
        payout_route_kind: task.payout_route_kind,
        payout_to: task.payout_to,
    })
}

/// Decode `Task.payout_to` (trailing 32 bytes at `315..347`) from raw on-chain Task bytes.
///
/// Returns `None` for legacy 315-byte accounts or when `payout_to` is the zero pubkey.
pub fn decode_task_payout_to(data: &[u8]) -> Option<Pubkey> {
    let slice = data.get(TASK_PAYOUT_TO_OFFSET..TASK_FULL_DATA_LEN)?;
    let bytes: [u8; 32] = slice.try_into().ok()?;
    let pk = Pubkey::new_from_array(bytes);
    (pk != Pubkey::default()).then_some(pk)
}

/// Decoded on-chain `extension_credit::state::Advance` account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecodedAdvance {
    pub pda: Pubkey,
    pub backer: Pubkey,
    pub recipient: Pubkey,
    pub advance_lamports: u64,
    pub recouped_lamports: u64,
    pub created_at: i64,
    pub bump: u8,
}

impl DecodedAdvance {
    /// True iff this advance still has unrecouped principal (`recouped_lamports < advance_lamports`).
    pub const fn has_outstanding(&self) -> bool {
        self.recouped_lamports < self.advance_lamports
    }

    /// Remaining lamports still owed to `backer` (`0` once fully recouped).
    pub const fn outstanding_lamports(&self) -> u64 {
        self.advance_lamports.saturating_sub(self.recouped_lamports)
    }
}

fn read_pubkey(
    data: &[u8],
    start: usize,
    end: usize,
    pda: Pubkey,
) -> Result<Pubkey, AccountDecodeError> {
    let slice = data
        .get(start..end)
        .ok_or_else(|| AccountDecodeError::CorruptData {
            account: pda,
            reason: format!("truncated pubkey at {start}..{end}"),
        })?;
    let bytes: [u8; 32] = slice
        .try_into()
        .map_err(|_| AccountDecodeError::CorruptData {
            account: pda,
            reason: format!("invalid pubkey length at {start}..{end}"),
        })?;
    Ok(Pubkey::new_from_array(bytes))
}

fn read_u64_le(
    data: &[u8],
    start: usize,
    end: usize,
    pda: Pubkey,
) -> Result<u64, AccountDecodeError> {
    let slice = data
        .get(start..end)
        .ok_or_else(|| AccountDecodeError::CorruptData {
            account: pda,
            reason: format!("truncated u64 at {start}..{end}"),
        })?;
    let bytes: [u8; 8] = slice
        .try_into()
        .map_err(|_| AccountDecodeError::CorruptData {
            account: pda,
            reason: format!("invalid u64 length at {start}..{end}"),
        })?;
    Ok(u64::from_le_bytes(bytes))
}

fn read_i64_le(
    data: &[u8],
    start: usize,
    end: usize,
    pda: Pubkey,
) -> Result<i64, AccountDecodeError> {
    let slice = data
        .get(start..end)
        .ok_or_else(|| AccountDecodeError::CorruptData {
            account: pda,
            reason: format!("truncated i64 at {start}..{end}"),
        })?;
    let bytes: [u8; 8] = slice
        .try_into()
        .map_err(|_| AccountDecodeError::CorruptData {
            account: pda,
            reason: format!("invalid i64 length at {start}..{end}"),
        })?;
    Ok(i64::from_le_bytes(bytes))
}

/// Pure decoder for an `extension_credit::state::Advance` account.
///
/// Returns `Ok(None)` when `lamports == 0` or `owner != EXTENSION_CREDIT_PROGRAM_ID`.
/// Fails closed with `Err(AccountDecodeError)` if owned by `extension-credit` with an
/// unrecognized discriminator or truncated/corrupt account data.
pub fn decode_advance_account(
    pda: Pubkey,
    account: &Account,
) -> Result<Option<DecodedAdvance>, AccountDecodeError> {
    if account.lamports == 0 || account.owner != EXTENSION_CREDIT_PROGRAM_ID {
        return Ok(None);
    }
    let Some(disc) = account.data.get(..8) else {
        return Err(AccountDecodeError::InvalidDiscriminator { account: pda });
    };
    if disc != anchor_account_discriminator("Advance") {
        return Err(AccountDecodeError::InvalidDiscriminator { account: pda });
    }
    if account.data.len() < ADVANCE_ACCOUNT_SPACE {
        return Err(AccountDecodeError::CorruptData {
            account: pda,
            reason: format!(
                "Advance account data too short: {} bytes (expected at least {ADVANCE_ACCOUNT_SPACE})",
                account.data.len()
            ),
        });
    }
    let backer = read_pubkey(&account.data, 8, 40, pda)?;
    let recipient = read_pubkey(&account.data, 40, 72, pda)?;
    let advance_lamports = read_u64_le(&account.data, 72, 80, pda)?;
    let recouped_lamports = read_u64_le(&account.data, 80, 88, pda)?;
    let created_at = read_i64_le(&account.data, 88, 96, pda)?;
    let bump = *account
        .data
        .get(96)
        .ok_or_else(|| AccountDecodeError::CorruptData {
            account: pda,
            reason: "missing Advance bump byte".into(),
        })?;
    Ok(Some(DecodedAdvance {
        pda,
        backer,
        recipient,
        advance_lamports,
        recouped_lamports,
        created_at,
        bump,
    }))
}

/// Return `Some(DecodedAdvance)` ONLY when `account` is a live `extension-credit`
/// `Advance` matching `(expected_backer, expected_recipient)` with unrecouped principal.
pub fn unrecouped_advance_from_account(
    pda: Pubkey,
    expected_backer: Pubkey,
    expected_recipient: Pubkey,
    account: &Account,
) -> Result<Option<DecodedAdvance>, AccountDecodeError> {
    let Some(adv) = decode_advance_account(pda, account)? else {
        return Ok(None);
    };
    if adv.backer != expected_backer
        || adv.recipient != expected_recipient
        || !adv.has_outstanding()
    {
        return Ok(None);
    }
    Ok(Some(adv))
}
