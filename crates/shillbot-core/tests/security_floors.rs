//! Property-based security floor invariants for `shillbot-core`.
//!
//! **LOCKED SECURITY INVARIANT:**
//! Timing floors (`MIN_STANDARD_*`, `MIN_ONCHAIN_ACTION_*`,
//! `MIN_VERIFICATION_TIMEOUT_OVERRIDE_SECONDS`) MUST NEVER be weakened by a
//! mutable runtime flag such as `GlobalState.devnet_enabled`. Any future
//! devnet-only relaxation may ONLY be gated behind a compile-time Cargo feature
//! (`#[cfg(feature = "devnet")]`), never a runtime account field that could
//! accidentally be flipped on Mainnet.

use proptest::prelude::*;
use shillbot_core::{
    validate_timing_overrides, CoreError, CoreGlobalParams, MAX_ATTESTATION_DELAY_OVERRIDE_SECONDS,
    MAX_CHALLENGE_WINDOW_OVERRIDE_SECONDS, MAX_VERIFICATION_TIMEOUT_OVERRIDE_SECONDS,
    MIN_ONCHAIN_ACTION_ATTESTATION_DELAY_SECONDS, MIN_ONCHAIN_ACTION_CHALLENGE_WINDOW_SECONDS,
    MIN_STANDARD_ATTESTATION_DELAY_SECONDS, MIN_STANDARD_CHALLENGE_WINDOW_SECONDS,
    MIN_VERIFICATION_TIMEOUT_OVERRIDE_SECONDS, PLATFORM_ONCHAIN_ACTION,
};

fn global_params(
    devnet_enabled: bool,
    attestation_delay_seconds: i64,
    challenge_window_seconds: i64,
    verification_timeout_seconds: i64,
    staleness_window_seconds: i64,
) -> CoreGlobalParams {
    CoreGlobalParams {
        protocol_fee_bps: 100,
        quality_threshold: 200_000,
        challenge_window_seconds,
        verification_timeout_seconds,
        attestation_delay_seconds,
        staleness_window_seconds,
        max_concurrent_claims: 5,
        challenge_bond_multiplier_bps: 2,
        bond_slash_treasury_bps: 5_000,
        paused: false,
        paused_platforms: 0,
        rate_limit_window_seconds: 3_600,
        max_tasks_per_rate_window: 100,
        dispute_resolution_window_seconds: 86_400,
        devnet_enabled,
    }
}

fn override_strategy() -> impl Strategy<Value = u32> {
    prop_oneof![
        Just(0u32),
        1u32..=120u32,
        850u32..=950u32,
        3_550u32..=3_650u32,
        86_350u32..=86_450u32,
        any::<u32>(),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(4096))]

    /// `validate_timing_overrides` MUST return the exact same result whether
    /// `global.devnet_enabled` is `false` or `true` across every platform and
    /// every override tuple. Floors may only be relaxed via compile-time
    /// `#[cfg(feature = "devnet")]`, never via the runtime `devnet_enabled` flag.
    #[test]
    fn timing_override_floors_are_strictly_invariant_to_runtime_devnet_flag(
        platform in any::<u8>(),
        att_delay in override_strategy(),
        chal_window in override_strategy(),
        ver_timeout in override_strategy(),
        global_att_delay in prop_oneof![0i64..=120i64, 3_600i64..=86_400i64],
    ) {
        let g_mainnet = global_params(false, global_att_delay, 86_400, 1_209_600, 86_400);
        let g_devnet = global_params(true, global_att_delay, 86_400, 1_209_600, 86_400);

        let res_mainnet = validate_timing_overrides(
            g_mainnet,
            platform,
            att_delay,
            chal_window,
            ver_timeout,
        );
        let res_devnet = validate_timing_overrides(
            g_devnet,
            platform,
            att_delay,
            chal_window,
            ver_timeout,
        );
        prop_assert_eq!(res_mainnet, res_devnet);

        let expected_min_att = if platform == PLATFORM_ONCHAIN_ACTION {
            MIN_ONCHAIN_ACTION_ATTESTATION_DELAY_SECONDS
        } else {
            MIN_STANDARD_ATTESTATION_DELAY_SECONDS
        };
        let expected_min_chal = if platform == PLATFORM_ONCHAIN_ACTION {
            MIN_ONCHAIN_ACTION_CHALLENGE_WINDOW_SECONDS
        } else {
            MIN_STANDARD_CHALLENGE_WINDOW_SECONDS
        };

        let att_below_floor = att_delay != 0
            && !(expected_min_att..=MAX_ATTESTATION_DELAY_OVERRIDE_SECONDS).contains(&att_delay);
        let chal_below_floor = chal_window != 0
            && !(expected_min_chal..=MAX_CHALLENGE_WINDOW_OVERRIDE_SECONDS).contains(&chal_window);
        let ver_below_floor = ver_timeout != 0
            && !(MIN_VERIFICATION_TIMEOUT_OVERRIDE_SECONDS
                ..=MAX_VERIFICATION_TIMEOUT_OVERRIDE_SECONDS)
                .contains(&ver_timeout);
        let onchain_global_att_too_low = platform == PLATFORM_ONCHAIN_ACTION
            && att_delay == 0
            && global_att_delay < i64::from(MIN_ONCHAIN_ACTION_ATTESTATION_DELAY_SECONDS);

        if att_below_floor || chal_below_floor || ver_below_floor || onchain_global_att_too_low {
            prop_assert_eq!(res_mainnet, Err(CoreError::TimingOverrideOutOfBounds));
            prop_assert_eq!(res_devnet, Err(CoreError::TimingOverrideOutOfBounds));
        }
    }
}
