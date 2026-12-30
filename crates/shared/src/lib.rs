#![deny(warnings)]
#![deny(clippy::all)]
#![deny(clippy::arithmetic_side_effects)]

pub mod constants;
pub mod platform;
pub mod reserved_accounts;
pub mod scoring;

pub use constants::*;
pub use platform::{EngagementMetrics, PlatformProof, PlatformType, ScoringStyle};
pub use reserved_accounts::{
    is_agave_reserved_account_bytes, AGAVE_RESERVED_ACCOUNT_KEY_B58,
    AGAVE_RESERVED_ACCOUNT_KEY_BYTES,
};
pub use scoring::{CompositeScore, ScoringWeights};
