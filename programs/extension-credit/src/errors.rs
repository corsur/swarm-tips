use anchor_lang::prelude::*;
use extension_credit_core::ExtensionCreditCoreError;

#[error_code]
pub enum ExtensionCreditError {
    #[msg("Advance is below the minimum")]
    AdvanceTooLow,

    #[msg("A backer cannot advance to itself")]
    SelfAdvance,

    #[msg("Caller is not the advance's backer")]
    NotBacker,

    #[msg("Backer account does not match the advance's backer")]
    InvalidBacker,

    #[msg("Recipient account does not match the advance's recipient")]
    InvalidRecipient,

    #[msg("Advance is not fully recouped yet")]
    NotFullyRecouped,

    #[msg("Advance is already fully recouped")]
    AlreadyFullyRecouped,

    #[msg("Vault still holds undistributed earnings — crank route_and_recoup first")]
    VaultNotDrained,

    #[msg("Arithmetic overflow")]
    ArithmeticOverflow,

    #[msg("Direct lamport transfer attempted from an account not owned by this program")]
    InvalidLamportSource,

    #[msg("An active extension-registry vouch is required to open an advance")]
    MissingActiveExtension,

    #[msg("Cannot open an advance while the backing extension is unbonding")]
    ExtensionUnbonding,

    #[msg("Backing extension bond is below the minimum required bond")]
    InsufficientExtensionBond,

    #[msg("Advance PDA is already initialized")]
    AdvanceAlreadyActive,

    #[msg("Advance has not reached the minimum default maturity window yet")]
    DefaultMaturityNotReached,
}

impl From<ExtensionCreditCoreError> for ExtensionCreditError {
    fn from(err: ExtensionCreditCoreError) -> Self {
        match err {
            ExtensionCreditCoreError::AdvanceTooLow => Self::AdvanceTooLow,
            ExtensionCreditCoreError::SelfAdvance => Self::SelfAdvance,
            ExtensionCreditCoreError::NotBacker => Self::NotBacker,
            ExtensionCreditCoreError::InvalidBacker => Self::InvalidBacker,
            ExtensionCreditCoreError::InvalidRecipient => Self::InvalidRecipient,
            ExtensionCreditCoreError::NotFullyRecouped => Self::NotFullyRecouped,
            ExtensionCreditCoreError::AlreadyFullyRecouped => Self::AlreadyFullyRecouped,
            ExtensionCreditCoreError::VaultNotDrained => Self::VaultNotDrained,
            ExtensionCreditCoreError::ArithmeticOverflow => Self::ArithmeticOverflow,
            ExtensionCreditCoreError::InvalidLamportSource => Self::InvalidLamportSource,
            ExtensionCreditCoreError::MissingActiveExtension => Self::MissingActiveExtension,
            ExtensionCreditCoreError::ExtensionUnbonding => Self::ExtensionUnbonding,
            ExtensionCreditCoreError::InsufficientExtensionBond => Self::InsufficientExtensionBond,
            ExtensionCreditCoreError::AdvanceAlreadyActive => Self::AdvanceAlreadyActive,
        }
    }
}
