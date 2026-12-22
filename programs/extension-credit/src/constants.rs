//! Program constants.

/// Minimum advance, in lamports (0.001 SOL). Keeps advances small + fast to
/// recoup (the mitigation for the earnings-leakage limit). SOL for the MVP.
pub const MIN_ADVANCE_LAMPORTS: u64 = extension_credit_core::MIN_ADVANCE_LAMPORTS;

/// Minimum maturity window before `mark_default` may be called (24h, P2-03).
pub const MIN_DEFAULT_MATURITY_SECS: i64 = extension_credit_core::MIN_DEFAULT_MATURITY_SECS;
