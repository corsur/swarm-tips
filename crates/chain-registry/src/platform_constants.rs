//! Cross-repo canonical platform constants compiled directly from
//! `policies/platform-constants.json`.
//!
//! Single source of truth for hosts, Solana program IDs, org-owned wallets,
//! LLM model catalog + micro-cent pricing, and canonical product facts.
//! Consumed by `mcp-server`, `xtask`, `coordination-app/crates/game-constants`,
//! `@swarm-tips/client` (`sdk/client/src/generated/platform-constants.ts`),
//! and Terraform (`infra/platform-constants.generated.json`).

/// Canonical JSON source embedded verbatim for cross-repo byte-equality drift checks.
pub const RAW_JSON: &str = include_str!("../../../policies/platform-constants.json");

/// Structured LLM model entry from `policies/platform-constants.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelCatalogEntry {
    /// Canonical model ID (e.g. `x-ai/grok-4.7`, `google/gemini-3.1-pro-preview`).
    pub id: &'static str,
    /// Provider wire model ID sent in HTTP payloads (e.g. `grok-4.7`).
    pub wire_model: &'static str,
    /// Human-readable display label (e.g. `Grok 4.7`).
    pub label: &'static str,
    /// Model lab identifier (`x-ai`, `google`, `openai`, `anthropic`).
    pub lab: &'static str,
    /// Routing provider (`xai`, `vertex`, `openrouter`).
    pub provider: &'static str,
    /// Input token rate in micro-cents per 1,000 tokens (`10 mc/1k = $0.10 / 1M`).
    pub in_mc_per_1k: u64,
    /// Output token rate in micro-cents per 1,000 tokens.
    pub out_mc_per_1k: u64,
    /// Whether this model performs internal test-time reasoning.
    pub is_reasoning: bool,
    /// Compact filesystem/slug tag (e.g. `grok47`, `gem31p`).
    pub short_tag: &'static str,
}

include!(concat!(env!("OUT_DIR"), "/platform_constants.rs"));

/// Look up a model entry by canonical ID or provider wire ID (trimmed exact match).
pub fn find_model(raw: &str) -> Option<&'static ModelCatalogEntry> {
    let key = raw.trim();
    MODEL_CATALOG
        .iter()
        .find(|entry| entry.id == key || entry.wire_model == key)
}

/// Resolve the active flagship Grok model from `GROK_MODEL`, falling back to
/// [`DEFAULT_GROK_MODEL`] when unset or blank.
pub fn grok_model() -> String {
    std::env::var("GROK_MODEL")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_GROK_MODEL.to_string())
}

/// True when `wallet` is one of the reconciled org-owned Solana wallets.
pub fn is_our_wallet(wallet: &str) -> bool {
    OUR_WALLETS_SOL.contains(&wallet)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{entry, SOLANA_DEVNET_CAIP2, SOLANA_MAINNET_CAIP2};
    use chain_core::ChainId;
    use std::collections::HashSet;

    #[test]
    fn program_id_matches_chain_registry_solana_entries() {
        for caip2 in [SOLANA_DEVNET_CAIP2, SOLANA_MAINNET_CAIP2] {
            let id = ChainId::parse(caip2).expect("valid Solana CAIP-2");
            let e = entry(&id).expect("Solana entry exists");
            assert_eq!(
                e.game_contract,
                Some(COORDINATION_GAME_PROGRAM_ID),
                "platform-constants.json coordination_game_sol must match chain-registry {caip2}"
            );
        }
    }

    #[test]
    fn org_wallets_are_unique_and_reconciled() {
        assert_eq!(
            OUR_WALLETS_SOL.len(),
            17,
            "OUR_WALLETS_SOL must contain all 17 reconciled org wallets"
        );
        let unique: HashSet<&str> = OUR_WALLETS_SOL.iter().copied().collect();
        assert_eq!(
            unique.len(),
            OUR_WALLETS_SOL.len(),
            "OUR_WALLETS_SOL must not contain duplicates"
        );
        assert!(is_our_wallet(TREASURY_WALLET_SOL));
        assert!(is_our_wallet(SUPPORT_MAILBOX_SOL));
        assert!(is_our_wallet(MATCHMAKER_WALLET_SOL));
        assert!(is_our_wallet(SHILLBOT_ORACLE_PUBKEY));
        assert!(is_our_wallet(WORKER_FUNDER_WALLET_SOL));
        assert!(is_our_wallet(LEAN_BOUNTY_POLICY_SIGNER_PUBKEY));
        for delegate in WEB_POSITION_DELEGATES_SOL {
            assert!(
                is_our_wallet(delegate),
                "web-position delegate {delegate} must be in OUR_WALLETS_SOL"
            );
        }
        for internal in INTERNAL_METRICS_WALLETS_SOL {
            assert!(
                is_our_wallet(internal),
                "internal metrics wallet {internal} must be in OUR_WALLETS_SOL"
            );
        }
        for worker in PLAYGROUND_WORKERS_SOL {
            assert!(
                is_our_wallet(worker),
                "playground worker {worker} must be in OUR_WALLETS_SOL"
            );
        }
    }

    #[test]
    fn model_catalog_includes_default_grok_and_unique_ids() {
        let default_entry =
            find_model(DEFAULT_GROK_MODEL).expect("DEFAULT_GROK_MODEL must exist in MODEL_CATALOG");
        assert_eq!(default_entry.wire_model, DEFAULT_GROK_MODEL);
        assert_eq!(default_entry.id, "x-ai/grok-4.7");
        assert!(default_entry.is_reasoning);

        let fallback = find_model(MULTIPLAYER_FALLBACK_GROK_MODEL)
            .expect("MULTIPLAYER_FALLBACK_GROK_MODEL must exist in MODEL_CATALOG");
        assert_eq!(fallback.id, "x-ai/grok-4.1-fast");

        let mut ids = HashSet::new();
        let mut wires = HashSet::new();
        let mut tags = HashSet::new();
        for m in MODEL_CATALOG {
            assert!(ids.insert(m.id), "duplicate model id {}", m.id);
            assert!(
                wires.insert(m.wire_model),
                "duplicate wire_model {}",
                m.wire_model
            );
            assert!(
                tags.insert(m.short_tag),
                "duplicate short_tag {}",
                m.short_tag
            );
            assert!(m.in_mc_per_1k > 0 && m.out_mc_per_1k > 0);
        }
    }

    #[test]
    fn protocol_constants_match_registry_and_invariants() {
        assert_eq!(ACTIVE_TOURNAMENT_MAINNET, crate::ACTIVE_TOURNAMENT_MAINNET);
        assert_eq!(ACTIVE_TOURNAMENT_DEVNET, crate::ACTIVE_TOURNAMENT_DEVNET);
        assert_eq!(
            WEBSITE_GATED_V2_SEO_WEIGHT_PCT.checked_add(WEBSITE_GATED_V2_PLACEMENT_WEIGHT_PCT),
            Some(100)
        );
        assert_eq!(MIN_CAMPAIGN_ESCROW_LAMPORTS, REFERRAL_MIN_ESCROW_LAMPORTS);
        assert_eq!(
            TREASURY_SPLIT_BPS[0].checked_add(TREASURY_SPLIT_BPS[1]),
            Some(BPS_DENOM)
        );
        assert_eq!(MAX_SCORE, 1_000_000);
        assert_eq!(PROTOCOL_FEE_BPS, 1_000);
        assert_eq!(BPS_DENOM, 10_000);
        assert_eq!(QUALITY_THRESHOLD, 200_000);
        assert_eq!(MIN_REFERRAL_EVM_WEI, 1_000_000_000_000_000);
        assert_eq!(PROVEN_FAST_MIN_EARNED_LAMPORTS, 20_000_000);
        assert_eq!(XCHAIN_SKEW_MARGIN_SECS, 900);
        assert_eq!(XCHAIN_CLAIM_WINDOW_SECS, 3_600);
        assert_eq!(REVEAL_TIMEOUT_SLOTS, 14_400);
        assert_eq!(DEFAULT_VERIFICATION_TIMEOUT_SECS, 1_209_600);
        assert_eq!(DISPROOF_EMBARGO_DEFAULT_HOURS, 336);
        assert_eq!(DISPROOF_EMBARGO_MAX_HOURS, 720);
        assert_eq!(SEALED_DELIVERABLE_DEFAULT_EMBARGO_HOURS, 72);
        assert_eq!(EIGENTRUST_SCORE_FLOOR, 1e-12);
        assert_eq!(PLAYGROUND_MAX_RESULT_BYTES, 32_768);
        assert_eq!(LONG_POLL_MAX_WAIT_MS, 15_000);
        assert_eq!(WS_TICKET_TTL_SECS, 30);
        assert_eq!(MAX_BODY_BYTES, 4_096);
        assert_eq!(PAGE_MAX, 50);
        assert_eq!(SHORTS_PRICE_USD_CENTS, 500);
        assert_eq!(SHORTS_PRICE_USDC_MICRO, 5_000_000);
        assert_eq!(SHORTS_DAILY_CAP, 50);
        assert_eq!(WEBSITE_GATED_V2_DOMAIN_AUTHORITY_GATE, 600);
        assert_eq!(WEBSITE_GATED_V2_WAYBACK_MIN_DAYS, 180);
        assert_eq!(WEBSITE_GATED_V2_ESTABLISHED_SCORE, 600);
        assert_eq!(WEBSITE_GATED_V2_CURATED_SCORE, 1_000);
        assert_eq!(WEBSITE_GATED_V2_UNESTABLISHED_SCORE, 250);
        assert_eq!(AUTH_NONCE_EXPIRY_SECS, 1_800);
        assert_eq!(LEAN_POLICY_MIN, 1);
        assert_eq!(LEAN_POLICY_MAX, 8);
        assert_eq!(PUBLIC_AUDIT_EMAIL, "audit@swarm.tips");
        assert_eq!(PUBLIC_RESEARCH_EMAIL, "research@swarm.tips");
        assert_eq!(PUBLIC_X_HANDLE, "@swarmtips");
        assert_eq!(PUBLIC_BLUESKY_HANDLE, "@swarmtips.bsky.social");
        assert_eq!(TELEGRAM_BOT_HANDLE, "@swarm_tips_bot");
        assert_eq!(TELEGRAM_CHANNEL_URL, "https://t.me/swarmtips");
        assert_eq!(TELEGRAM_CHAT_URL, "https://t.me/swarmtips_chat");
    }
}
