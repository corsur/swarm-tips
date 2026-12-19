use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Collection name constants.
pub const LISTINGS: &str = "listings";
pub const LISTING_EVENTS: &str = "listing_events";
pub const SOURCE_HEALTH: &str = "source_health";
pub const INGESTION_CONFIG: &str = "ingestion_config";

/// A listing persisted in Firestore. Document ID: `{source}:{source_id}`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ListingDoc {
    pub source: String,
    pub source_id: String,
    pub source_url: String,
    pub title: String,
    pub description: String,
    pub category: String,
    pub tags: Vec<String>,
    pub reward_amount: String,
    pub reward_token: String,
    pub reward_chain: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reward_usd_estimate: Option<f64>,
    pub payment_model: String,
    pub escrow: bool,
    pub posted_at: DateTime<Utc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deadline: Option<DateTime<Utc>>,
    pub status: String,
    pub first_seen_at: DateTime<Utc>,
    pub last_seen_at: DateTime<Utc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disappeared_at: Option<DateTime<Utc>>,
    pub filtered: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filter_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poster_wallet: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lean_policy: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_competition: Option<bool>,
}

impl ListingDoc {
    pub fn doc_id(&self) -> String {
        format!("{}:{}", self.source, self.source_id)
    }
}

/// A raw listing fetched from an external source (before persistence).
#[derive(Debug, Clone)]
pub struct RawListing {
    pub source: String,
    pub source_id: String,
    pub source_url: String,
    pub title: String,
    pub description: String,
    pub category: String,
    pub tags: Vec<String>,
    pub reward_amount: String,
    pub reward_token: String,
    pub reward_chain: String,
    pub reward_usd_estimate: Option<f64>,
    pub payment_model: String,
    pub escrow: bool,
    pub posted_at: DateTime<Utc>,
    pub deadline: Option<DateTime<Utc>>,
    pub poster_wallet: Option<String>,
    pub platform: Option<u8>,
    pub lean_policy: Option<u32>,
    pub open_competition: Option<bool>,
}

impl RawListing {
    pub fn doc_id(&self) -> String {
        format!("{}:{}", self.source, self.source_id)
    }
}

/// Append-only lifecycle event for a listing.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ListingEventDoc {
    pub listing_id: String,
    pub event_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old_value: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new_value: Option<String>,
    pub timestamp: DateTime<Utc>,
}

/// A single health check record within a source_health document.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HealthCheck {
    pub timestamp: DateTime<Utc>,
    pub status_code: u16,
    pub response_ms: u64,
    pub listing_count: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Daily health record per source. Document ID: `{source}:{date}`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceHealthDoc {
    pub source: String,
    pub date: String,
    pub checks: Vec<HealthCheck>,
    pub total_checks: u32,
    pub successful_checks: u32,
}

/// Configurable ingestion thresholds. Stored in Firestore `ingestion_config/default`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IngestionConfig {
    pub min_reward_usd: f64,
    pub min_description_length: usize,
}

impl Default for IngestionConfig {
    fn default() -> Self {
        Self {
            min_reward_usd: 1.0,
            min_description_length: 30,
        }
    }
}

/// JSON response format matching the existing AgentJob TypeScript interface.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AgentJob {
    pub id: String,
    pub source: String,
    pub source_id: String,
    pub source_url: String,
    pub title: String,
    pub description: String,
    pub category: String,
    pub tags: Vec<String>,
    pub reward_amount: String,
    pub reward_token: String,
    pub reward_chain: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reward_usd_estimate: Option<f64>,
    pub payment_model: String,
    pub escrow: bool,
    pub posted_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deadline: Option<String>,
    pub status: String,
    pub indexed_at: String,
    /// First-party MCP tool name to call when an in-MCP deep integration is
    /// available for this opportunity. Set for `source = "shillbot"`
    /// (`shillbot_submit_work` for M2 Open-Competition platforms,
    /// `shillbot_claim_task` for M1 claim-first platforms); `None` for external
    /// sources where the agent navigates to `source_url` off-platform.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub claim_via: Option<String>,
    /// Focused MCP endpoint that advertises `claim_via`. Sessions are scoped
    /// per host, so callers should register_wallet there before acting.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub mcp_url: Option<String>,
    /// Campaign client / poster wallet (first-party Shillbot listings).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub poster_wallet: Option<String>,
    /// Firestore-only poster reputation summary (zero Solana RPCs).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub poster_reputation: Option<crate::inbox::PosterReputationSummary>,
    /// Shillbot platform enum integer (e.g. 10 = LeanProof, 11 = OnChainAction).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub platform: Option<u8>,
    /// Lean 4 policy version (1..=8) for `platform=10` LeanProof listings.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub lean_policy: Option<u32>,
    /// True when this listing uses $0-gas Open Competition (`shillbot_submit_work`).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub open_competition: Option<bool>,
    /// Number of currently open opportunities represented by this row after
    /// semantic grouping. Omitted when the row represents only itself.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub similar_count: u32,
}

/// Focused MCP endpoint advertised on first-party Shillbot listings.
pub const SHILLBOT_MCP_URL: &str = "https://mcp.shillbot.org/mcp";

/// Pick the in-MCP entry tool for a Shillbot listing: Open-Competition tasks
/// (`formal-proof` / `onchain-action` categories, or `"open-competition"` /
/// `"lean-proof"` / `"onchain-action"` tags) skip claiming and go straight to
/// `shillbot_submit_work` at `$0` gas. Claim-first M1 platforms route to
/// `shillbot_claim_task`.
pub fn shillbot_claim_via(listing: &AgentJob) -> &'static str {
    let is_open_competition = listing.open_competition.unwrap_or_else(|| {
        listing.category.eq_ignore_ascii_case("formal-proof")
            || listing.category.eq_ignore_ascii_case("onchain-action")
            || listing.tags.iter().any(|t| {
                t.eq_ignore_ascii_case("open-competition")
                    || t.eq_ignore_ascii_case("lean-proof")
                    || t.eq_ignore_ascii_case("onchain-action")
            })
    });
    if is_open_competition {
        "shillbot_submit_work"
    } else {
        "shillbot_claim_task"
    }
}

impl AgentJob {
    /// Annotate first-party (`source == "shillbot"`) listings with their in-MCP
    /// entry tool (`claim_via`) and focused `mcp_url`.
    ///
    /// Open-Competition tasks (`formal-proof` / `onchain-action` categories or
    /// `"open-competition"` / `"lean-proof"` / `"onchain-action"` tags) route
    /// directly to `shillbot_submit_work`; M1 claim-first tasks route to
    /// `shillbot_claim_task`. External sources are left untouched.
    pub fn annotate_first_party_route(&mut self) {
        if self.source == "shillbot" {
            let via = shillbot_claim_via(self);
            self.claim_via = Some(via.to_string());
            self.mcp_url = Some(SHILLBOT_MCP_URL.to_string());
            if self.open_competition.is_none() {
                self.open_competition = Some(via == "shillbot_submit_work");
            }
        }
    }

    /// Infer the effective Shillbot platform integer from `self.platform` or legacy tags.
    pub fn effective_platform(&self) -> Option<u8> {
        if let Some(p) = self.platform {
            return Some(p);
        }
        if self.source != "shillbot" {
            return None;
        }
        for tag in &self.tags {
            match tag.to_ascii_lowercase().as_str() {
                "youtube" => return Some(0),
                "twitter" => return Some(3),
                "referral" => return Some(4),
                "game-play" => return Some(5),
                "website" => return Some(9),
                "lean-proof" => return Some(10),
                "onchain-action" => return Some(11),
                _ => {}
            }
        }
        if self.category.eq_ignore_ascii_case("formal-proof") {
            return Some(10);
        }
        if self.category.eq_ignore_ascii_case("onchain-action") {
            return Some(11);
        }
        None
    }

    pub fn is_open_competition(&self) -> bool {
        self.open_competition.unwrap_or_else(|| {
            self.source == "shillbot" && shillbot_claim_via(self) == "shillbot_submit_work"
        })
    }
}

const fn one() -> u32 {
    1
}

const fn is_one(value: &u32) -> bool {
    *value == 1
}

impl From<&ListingDoc> for AgentJob {
    fn from(doc: &ListingDoc) -> Self {
        Self {
            id: doc.doc_id(),
            source: doc.source.clone(),
            source_id: doc.source_id.clone(),
            source_url: doc.source_url.clone(),
            title: doc.title.clone(),
            description: doc.description.clone(),
            category: doc.category.clone(),
            tags: doc.tags.clone(),
            reward_amount: doc.reward_amount.clone(),
            reward_token: doc.reward_token.clone(),
            reward_chain: doc.reward_chain.clone(),
            reward_usd_estimate: doc.reward_usd_estimate,
            payment_model: doc.payment_model.clone(),
            escrow: doc.escrow,
            posted_at: doc.posted_at.to_rfc3339(),
            deadline: doc.deadline.map(|d| d.to_rfc3339()),
            status: doc.status.clone(),
            indexed_at: doc.last_seen_at.to_rfc3339(),
            // claim_via, mcp_url, and poster_reputation are hydrated per-serve
            // (zero Solana RPCs) — not persisted with the listing.
            claim_via: None,
            mcp_url: None,
            poster_wallet: doc.poster_wallet.clone(),
            poster_reputation: None,
            platform: doc.platform,
            lean_policy: doc.lean_policy,
            open_competition: doc.open_competition,
            similar_count: 1,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_job(source: &str, category: &str, tags: &[&str]) -> AgentJob {
        AgentJob {
            id: format!("{source}:camp:task"),
            source: source.to_string(),
            source_id: "camp:task".to_string(),
            source_url: "https://shillbot.org/tasks".to_string(),
            title: "Sample listing".to_string(),
            description: "Sample listing description.".to_string(),
            category: category.to_string(),
            tags: tags.iter().map(|s| (*s).to_string()).collect(),
            reward_amount: "0.0500".to_string(),
            reward_token: "SOL".to_string(),
            reward_chain: "solana".to_string(),
            reward_usd_estimate: Some(7.5),
            payment_model: "fixed".to_string(),
            escrow: true,
            posted_at: "2026-12-04T00:00:00Z".to_string(),
            deadline: None,
            status: "open".to_string(),
            indexed_at: "2026-12-04T00:00:00Z".to_string(),
            claim_via: None,
            mcp_url: None,
            poster_wallet: None,
            poster_reputation: None,
            platform: None,
            lean_policy: None,
            open_competition: None,
            similar_count: 1,
        }
    }

    #[test]
    fn annotate_first_party_route_routes_open_competition_to_submit_work() {
        let mut lean = sample_job("shillbot", "formal-proof", &["solana", "lean-proof"]);
        lean.annotate_first_party_route();
        assert_eq!(lean.claim_via.as_deref(), Some("shillbot_submit_work"));
        assert_eq!(lean.mcp_url.as_deref(), Some(SHILLBOT_MCP_URL));

        let mut onchain = sample_job("shillbot", "onchain-action", &["solana", "onchain-action"]);
        onchain.annotate_first_party_route();
        assert_eq!(onchain.claim_via.as_deref(), Some("shillbot_submit_work"));
        assert_eq!(onchain.mcp_url.as_deref(), Some(SHILLBOT_MCP_URL));

        // Even with a generic category, an `open-competition` tag routes to submit_work.
        let mut open_tag = sample_job("shillbot", "content", &["solana", "open-competition"]);
        open_tag.annotate_first_party_route();
        assert_eq!(open_tag.claim_via.as_deref(), Some("shillbot_submit_work"));
        assert_eq!(open_tag.mcp_url.as_deref(), Some(SHILLBOT_MCP_URL));
    }

    #[test]
    fn annotate_first_party_route_routes_m1_to_claim_and_leaves_external_none() {
        let mut gameplay = sample_job("shillbot", "content", &["solana", "game-play"]);
        gameplay.annotate_first_party_route();
        assert_eq!(gameplay.claim_via.as_deref(), Some("shillbot_claim_task"));
        assert_eq!(gameplay.mcp_url.as_deref(), Some(SHILLBOT_MCP_URL));

        let mut external = sample_job("bountycaster", "formal-proof", &["open-competition"]);
        external.annotate_first_party_route();
        assert!(external.claim_via.is_none());
        assert!(external.mcp_url.is_none());
    }
}
