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

/// True when `wallet` is one of the 15 reconciled org-owned Solana wallets.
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
            15,
            "OUR_WALLETS_SOL must contain all 15 reconciled org wallets"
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
}
