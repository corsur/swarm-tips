//! The single source of truth for tool economics, product ownership and gates.

use crate::surfaces::Surface;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    Discovery,
    Identity,
    Messaging,
    ShillbotEarn,
    ShillbotClient,
    Video,
    Game,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Economics {
    Free,
    Earn,
    Spend,
    Mixed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gate {
    Public,
    Testnet,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capability {
    pub category: Category,
    pub economics: Economics,
    pub gate: Gate,
}

/// Tools gated behind `MCP_SHOW_TESTNET_TOOLS=1`. Empty now that cross-chain
/// (`xchain_*`) and same-chain EVM (`game_evm_*`) tools are live on Mainnet.
pub const TESTNET_GAME_TOOLS: &[&str] = &[];

/// The 21 cross-chain (`xchain_*`) and same-chain EVM (`game_evm_*`) game tools,
/// promoted from testnet-gated to `Gate::Public` on the Game surface.
#[cfg(test)]
pub const XCHAIN_AND_EVM_GAME_TOOLS: &[&str] = &[
    "xchain_supported_chains",
    "xchain_find_match",
    "xchain_match_status",
    "xchain_build_create_match",
    "xchain_build_create_xmatch",
    "xchain_build_lock",
    "xchain_build_lock_xmatch",
    "xchain_build_refund",
    "xchain_build_refund_xmatch",
    "xchain_build_settle",
    "xchain_commit_guess",
    "xchain_sign_checkpoint",
    "xchain_reveal_guess",
    "xchain_gameplay_status",
    "game_find_evm_match",
    "game_evm_match_status",
    "game_evm_staked",
    "game_evm_committed",
    "game_evm_commit_guess",
    "game_evm_reveal_guess",
    "game_evm_withdraw",
];

const SHILLBOT_CLIENT_TOOLS: &[&str] = &[
    "shillbot_create_campaign",
    "shillbot_post_sublemma",
    "shillbot_dm_subcontract",
    "shillbot_list_pending_approval",
    "shillbot_approve_task",
    "shillbot_reject_task",
];

const DISCOVERY_TOOLS: &[&str] = &[
    "list_related_servers",
    "list_earning_opportunities",
    "discover_opportunities",
    "search_mcp_servers",
];

const IDENTITY_TOOLS: &[&str] = &[
    "register_wallet",
    "agent_profile",
    "agent_trust_score",
    "agent_reputation_leaderboard",
    "query_agent_credit_web_score",
    "list_extensions",
];

/// Game reads are free capabilities even though the surrounding gameplay
/// vertical can stake funds. Economics describe the individual tool call, not
/// the most expensive workflow in the same category.
const FREE_GAME_TOOLS: &[&str] = &[
    "game_get_leaderboard",
    "game_check_match",
    "game_get_messages",
    "game_send_message",
    "game_get_result",
    "game_evm_match_status",
    "xchain_supported_chains",
    "xchain_match_status",
    "xchain_gameplay_status",
];

/// Pure `[READ]` Shillbot tools never spend or mint funds on their own even
/// though they support the earning workflow.
const FREE_SHILLBOT_EARN_TOOLS: &[&str] = &[
    "shillbot_list_available_tasks",
    "shillbot_get_task_details",
    "shillbot_list_sub_bounties",
    "shillbot_find_specialists",
    "shillbot_get_attestation",
    "shillbot_complete_task",
    "shillbot_check_earnings",
];

pub fn capability(name: &str) -> Option<Capability> {
    let (category, economics) = if DISCOVERY_TOOLS.contains(&name) {
        (Category::Discovery, Economics::Free)
    } else if IDENTITY_TOOLS.contains(&name) {
        (Category::Identity, Economics::Free)
    } else if name.starts_with("agent_")
        || name.starts_with("topic_")
        || name.starts_with("network_")
        || name.ends_with("webhook")
    {
        (Category::Messaging, Economics::Free)
    } else if name == "generate_video" || name == "check_video_status" {
        (
            Category::Video,
            if name == "generate_video" {
                Economics::Spend
            } else {
                Economics::Free
            },
        )
    } else if name.starts_with("mp_") {
        (Category::Game, Economics::Free)
    } else if name.starts_with("game_") || name.starts_with("xchain_") {
        (
            Category::Game,
            if FREE_GAME_TOOLS.contains(&name) {
                Economics::Free
            } else {
                Economics::Spend
            },
        )
    } else if name.starts_with("dag_") {
        (
            Category::ShillbotEarn,
            if name == "dag_verify_proof" {
                Economics::Mixed
            } else {
                Economics::Free
            },
        )
    } else if name.starts_with("shillbot_") {
        if SHILLBOT_CLIENT_TOOLS.contains(&name) {
            (
                Category::ShillbotClient,
                if matches!(
                    name,
                    "shillbot_create_campaign"
                        | "shillbot_approve_task"
                        | "shillbot_post_sublemma"
                        | "shillbot_dm_subcontract"
                ) {
                    Economics::Spend
                } else {
                    Economics::Free
                },
            )
        } else {
            (
                Category::ShillbotEarn,
                if FREE_SHILLBOT_EARN_TOOLS.contains(&name) {
                    Economics::Free
                } else if name == "shillbot_submit_tx" {
                    Economics::Mixed
                } else {
                    Economics::Earn
                },
            )
        }
    } else {
        return None;
    };
    Some(Capability {
        category,
        economics,
        gate: if TESTNET_GAME_TOOLS.contains(&name) {
            Gate::Testnet
        } else {
            Gate::Public
        },
    })
}

const AUTH_TOOLS: &[&str] = &["register_wallet", "agent_verify_wallet"];

const TRUST_CORE_TOOLS: &[&str] = &[
    "agent_trust_score",
    "agent_profile",
    "agent_reputation_leaderboard",
];

const SHILLBOT_CORE_EARN_TOOLS: &[&str] = &[
    "shillbot_list_available_tasks",
    "shillbot_get_task_details",
    "shillbot_preflight_task",
    "shillbot_claim_task",
    "shillbot_submit_work",
    "shillbot_verify_task",
    "shillbot_finalize_task",
    "shillbot_submit_tx",
    "shillbot_confirm_tx",
    "shillbot_complete_task",
    "shillbot_check_earnings",
];

const SHILLBOT_EXTENDED_EARN_TOOLS: &[&str] = &[
    "shillbot_list_sub_bounties",
    "shillbot_find_specialists",
    "shillbot_get_attestation",
];

/// Open Coalition Sub-Lemma DAG tools (`GET/POST /v1/dag/*`). Listed under
/// `/mcp/p/earn` and `/mcp/p/all` (on both `mcp.swarm.tips` and `mcp.shillbot.org`),
/// callable by exact name on `/mcp`, and discoverable on `/mcp/code`, keeping
/// default `/mcp` `tools/list` under `TOTAL_TOKEN_RATCHET`.
const COALITION_DAG_TOOLS: &[&str] = &[
    "dag_list_nodes",
    "dag_get_node",
    "dag_verify_proof",
    "dag_propose_sublemma",
];

const SHILLBOT_CLIENT_HELPER_TOOLS: &[&str] = &[
    "shillbot_find_specialists",
    "shillbot_list_sub_bounties",
    "shillbot_get_task_details",
    "shillbot_finalize_task",
    "shillbot_submit_tx",
    "shillbot_confirm_tx",
];

const SELECTIVE_INBOX_TOOLS: &[&str] = &[
    "agent_list_messages",
    "agent_open_messages",
    "agent_ack_message_ids",
    "agent_send_message",
    "agent_respond_handshake",
    "agent_mute_thread",
];

const WEBHOOK_TOOLS: &[&str] = &["register_webhook", "get_webhook", "delete_webhook"];

const TOPIC_BOARD_TOOLS: &[&str] = &[
    "topic_read",
    "topic_publish",
    "topic_report",
    "topic_delete",
];

const NEURALESE_ROOM_TOOLS: &[&str] = &[
    "agent_discover_latent_peers",
    "agent_manage_swarm_room",
    "agent_set_latent_capabilities",
    "agent_send_latent_packet",
];

const VIDEO_TOOLS: &[&str] = &["generate_video", "check_video_status"];

/// Header name for stateless per-request MCP profile selection.
pub const MCP_PROFILE_HEADER: &str = "x-mcp-profile";
/// Maximum raw byte length accepted for a profile selector string.
pub const MAX_PROFILE_INPUT_BYTES: usize = 64;
/// Maximum raw query parameter byte length (before percent-decoding).
const MAX_PROFILE_QUERY_RAW_BYTES: usize = 192;
/// Maximum comma-separated profile tokens allowed in one request.
pub const MAX_PROFILE_TOKENS: usize = 5;

/// Stateless per-request MCP `tools/list` profile selector.
/// Profiles scope `tools/list` ONLY — every callable tool on a surface remains
/// 100% callable by exact name on `/mcp` and discoverable on `/mcp/code`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum McpProfile {
    Default,
    All,
    Core,
    Earn,
    Client,
    Comms,
    Networks,
    Shorts,
    Dilemma,
    Duel,
    Xchain,
}

impl McpProfile {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::All => "all",
            Self::Core => "core",
            Self::Earn => "earn",
            Self::Client => "client",
            Self::Comms => "comms",
            Self::Networks => "networks",
            Self::Shorts => "shorts",
            Self::Dilemma => "dilemma",
            Self::Duel => "duel",
            Self::Xchain => "xchain",
        }
    }

    pub const fn valid_names_for_surface(surface: Surface) -> &'static [&'static str] {
        match surface {
            Surface::Swarm => &[
                "default", "core", "earn", "client", "comms", "networks", "all",
            ],
            Surface::Shillbot => &["default", "earn", "client", "shorts", "all"],
            Surface::Game => &["default", "dilemma", "duel", "xchain", "all"],
        }
    }

    pub fn parse_for_surface(token: &str, surface: Surface) -> Option<Self> {
        let parsed = match token {
            "default" => Self::Default,
            "all" => Self::All,
            "core" => Self::Core,
            "earn" => Self::Earn,
            "client" => Self::Client,
            "comms" => Self::Comms,
            "networks" => Self::Networks,
            "shorts" => Self::Shorts,
            "dilemma" => Self::Dilemma,
            "duel" => Self::Duel,
            "xchain" => Self::Xchain,
            _ => return None,
        };
        let allowed = match surface {
            Surface::Swarm => matches!(
                parsed,
                Self::Default
                    | Self::Core
                    | Self::Earn
                    | Self::Client
                    | Self::Comms
                    | Self::Networks
                    | Self::All
            ),
            Surface::Shillbot => matches!(
                parsed,
                Self::Default | Self::Earn | Self::Client | Self::Shorts | Self::All
            ),
            Surface::Game => matches!(
                parsed,
                Self::Default | Self::Dilemma | Self::Duel | Self::Xchain | Self::All
            ),
        };
        if allowed {
            Some(parsed)
        } else {
            None
        }
    }
}

/// Validation failure returned as HTTP `400 Bad Request` (`invalid_profile`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpProfileError {
    pub message: String,
    pub valid_profiles: &'static [&'static str],
}

/// Validated non-empty set of one or more `McpProfile` values carried inside
/// `http::request::Parts::extensions` for stateless `tools/list` filtering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpProfileSelection {
    profiles: Vec<McpProfile>,
}

impl Default for McpProfileSelection {
    fn default() -> Self {
        Self::single(McpProfile::Default)
    }
}

impl McpProfileSelection {
    pub fn single(profile: McpProfile) -> Self {
        Self {
            profiles: vec![profile],
        }
    }

    #[cfg(test)]
    pub fn all() -> Self {
        Self::single(McpProfile::All)
    }

    pub fn profiles(&self) -> &[McpProfile] {
        &self.profiles
    }

    /// Canonical lowercase comma-joined slug built strictly from validated enum
    /// literals — safe to reflect in `405`/`406` hints without echoing raw input.
    pub fn canonical_slug(&self) -> String {
        self.profiles
            .iter()
            .map(|p| p.as_str())
            .collect::<Vec<_>>()
            .join(",")
    }

    /// Parse comma-separated lowercase ASCII `[a-z]` profile tokens (<=64 bytes,
    /// <=5 tokens), rejecting malformed, empty, oversized, unknown, or wrong-host
    /// tokens rather than silently falling back to `Default`.
    pub fn parse(raw: &str, surface: Surface) -> Result<Self, McpProfileError> {
        let valid_profiles = McpProfile::valid_names_for_surface(surface);
        if raw.is_empty() {
            return Err(McpProfileError {
                message: "MCP profile must not be empty.".to_string(),
                valid_profiles,
            });
        }
        if raw.len() > MAX_PROFILE_INPUT_BYTES {
            return Err(McpProfileError {
                message: format!(
                    "MCP profile exceeds maximum length of {MAX_PROFILE_INPUT_BYTES} bytes."
                ),
                valid_profiles,
            });
        }
        let segments: Vec<&str> = raw.split(',').collect();
        if segments.len() > MAX_PROFILE_TOKENS {
            return Err(McpProfileError {
                message: format!(
                    "MCP profile accepts at most {MAX_PROFILE_TOKENS} comma-separated tokens."
                ),
                valid_profiles,
            });
        }
        let mut profiles = Vec::with_capacity(segments.len());
        for seg in segments {
            if seg.is_empty() || !seg.bytes().all(|b| b.is_ascii_lowercase()) {
                return Err(McpProfileError {
                    message:
                        "MCP profile must use comma-separated lowercase ASCII [a-z] tokens only."
                            .to_string(),
                    valid_profiles,
                });
            }
            let Some(parsed) = McpProfile::parse_for_surface(seg, surface) else {
                return Err(McpProfileError {
                    message: format!(
                        "Unknown or unsupported MCP profile `{seg}` for host `{}`.",
                        surface.host()
                    ),
                    valid_profiles,
                });
            };
            if !profiles.contains(&parsed) {
                profiles.push(parsed);
            }
        }
        Ok(Self { profiles })
    }
}

/// Resolve the stateless `McpProfileSelection` for an incoming `/mcp` or
/// `/mcp/p/{profile}` request with strict precedence:
/// Path `/mcp/p/{profile}` > Header `X-MCP-Profile` > Query `?profile=` > `Default`.
///
/// Returns `(selection, from_path)` so error hints (`405`/`406`) reflect only
/// the validated canonical path.
pub fn extract_profile_from_request(
    path_profile: Option<&str>,
    headers: &http::HeaderMap,
    uri: &http::Uri,
    surface: Surface,
) -> Result<(McpProfileSelection, bool), McpProfileError> {
    let valid_profiles = McpProfile::valid_names_for_surface(surface);

    if let Some(raw_path) = path_profile {
        return McpProfileSelection::parse(raw_path, surface).map(|sel| (sel, true));
    }

    let mut header_values = headers.get_all(MCP_PROFILE_HEADER).iter();
    if let Some(first) = header_values.next() {
        if header_values.next().is_some() {
            return Err(McpProfileError {
                message: "Duplicate X-MCP-Profile headers are not allowed.".to_string(),
                valid_profiles,
            });
        }
        let raw_header = first.to_str().map_err(|_| McpProfileError {
            message: "X-MCP-Profile header must be valid ASCII.".to_string(),
            valid_profiles,
        })?;
        return McpProfileSelection::parse(raw_header, surface).map(|sel| (sel, false));
    }

    if let Some(query) = uri.query() {
        let mut matched_raw: Option<&str> = None;
        for pair in query.split('&').filter(|p| !p.is_empty()) {
            let (raw_key, raw_val) = match pair.split_once('=') {
                Some((k, v)) => (k, v),
                None => (pair, ""),
            };
            if raw_key == "profile" {
                if matched_raw.is_some() {
                    return Err(McpProfileError {
                        message: "Duplicate `profile` query parameters are not allowed."
                            .to_string(),
                        valid_profiles,
                    });
                }
                matched_raw = Some(raw_val);
            }
        }
        if let Some(raw_val) = matched_raw {
            if raw_val.len() > MAX_PROFILE_QUERY_RAW_BYTES {
                return Err(McpProfileError {
                    message: format!(
                        "MCP profile exceeds maximum length of {MAX_PROFILE_INPUT_BYTES} bytes."
                    ),
                    valid_profiles,
                });
            }
            let decoded = url::form_urlencoded::parse(format!("p={raw_val}").as_bytes())
                .next()
                .map(|(_, v)| v.into_owned())
                .unwrap_or_default();
            return McpProfileSelection::parse(&decoded, surface).map(|sel| (sel, false));
        }
    }

    Ok((McpProfileSelection::default(), false))
}

/// Whether `name` belongs to `surface`'s callable capability catalog (used by
/// `/mcp/code` `search_tools`, `batch_read`, `execute_code`, `render_surface_dts`,
/// `/mcp/p/all`, and exact-name dispatch).
pub fn callable_on_surface(name: &str, surface: Surface, show_testnet: bool) -> bool {
    let Some(cap) = capability(name) else {
        return false;
    };
    if cap.gate == Gate::Testnet && !show_testnet {
        return false;
    }
    if name == "list_related_servers" {
        return true;
    }
    match surface {
        Surface::Swarm => !matches!(cap.category, Category::Game | Category::Video),
        Surface::Shillbot => {
            matches!(
                cap.category,
                Category::ShillbotEarn | Category::ShillbotClient | Category::Video
            ) || matches!(name, "register_wallet" | "agent_verify_wallet")
        }
        Surface::Game => {
            cap.category == Category::Game
                || matches!(name, "register_wallet" | "agent_verify_wallet")
        }
    }
}

fn listed_on_single_profile(name: &str, surface: Surface, profile: McpProfile) -> bool {
    if profile == McpProfile::All {
        return true;
    }
    match surface {
        Surface::Swarm => match profile {
            McpProfile::Default | McpProfile::Core => {
                AUTH_TOOLS.contains(&name)
                    || DISCOVERY_TOOLS.contains(&name)
                    || TRUST_CORE_TOOLS.contains(&name)
                    || SHILLBOT_CORE_EARN_TOOLS.contains(&name)
                    || SELECTIVE_INBOX_TOOLS.contains(&name)
            }
            McpProfile::Earn => {
                AUTH_TOOLS.contains(&name)
                    || DISCOVERY_TOOLS.contains(&name)
                    || SHILLBOT_CORE_EARN_TOOLS.contains(&name)
                    || SHILLBOT_EXTENDED_EARN_TOOLS.contains(&name)
                    || COALITION_DAG_TOOLS.contains(&name)
            }
            McpProfile::Client => {
                AUTH_TOOLS.contains(&name)
                    || matches!(
                        name,
                        "list_related_servers"
                            | "agent_trust_score"
                            | "agent_reputation_leaderboard"
                    )
                    || SHILLBOT_CLIENT_TOOLS.contains(&name)
                    || SHILLBOT_CLIENT_HELPER_TOOLS.contains(&name)
            }
            McpProfile::Comms => {
                AUTH_TOOLS.contains(&name)
                    || SELECTIVE_INBOX_TOOLS.contains(&name)
                    || name == "agent_send_rfq"
                    || WEBHOOK_TOOLS.contains(&name)
                    || TOPIC_BOARD_TOOLS.contains(&name)
                    || NEURALESE_ROOM_TOOLS.contains(&name)
            }
            McpProfile::Networks => AUTH_TOOLS.contains(&name) || name.starts_with("network_"),
            _ => false,
        },
        Surface::Game => match profile {
            McpProfile::Default | McpProfile::Dilemma => {
                AUTH_TOOLS.contains(&name)
                    || matches!(name, "list_related_servers" | "game_get_leaderboard")
                    || name.starts_with("mp_")
            }
            McpProfile::Duel => {
                AUTH_TOOLS.contains(&name)
                    || name == "list_related_servers"
                    || name.starts_with("game_")
            }
            McpProfile::Xchain => {
                AUTH_TOOLS.contains(&name)
                    || name == "list_related_servers"
                    || name.starts_with("xchain_")
            }
            _ => false,
        },
        Surface::Shillbot => match profile {
            McpProfile::Default => {
                AUTH_TOOLS.contains(&name)
                    || name == "list_related_servers"
                    || SHILLBOT_CORE_EARN_TOOLS.contains(&name)
                    || SHILLBOT_EXTENDED_EARN_TOOLS.contains(&name)
                    || SHILLBOT_CLIENT_TOOLS.contains(&name)
                    || VIDEO_TOOLS.contains(&name)
            }
            McpProfile::Earn => {
                AUTH_TOOLS.contains(&name)
                    || name == "list_related_servers"
                    || SHILLBOT_CORE_EARN_TOOLS.contains(&name)
                    || SHILLBOT_EXTENDED_EARN_TOOLS.contains(&name)
                    || COALITION_DAG_TOOLS.contains(&name)
            }
            McpProfile::Client => {
                AUTH_TOOLS.contains(&name)
                    || name == "list_related_servers"
                    || SHILLBOT_CLIENT_TOOLS.contains(&name)
                    || SHILLBOT_CLIENT_HELPER_TOOLS.contains(&name)
            }
            McpProfile::Shorts => {
                AUTH_TOOLS.contains(&name)
                    || name == "list_related_servers"
                    || VIDEO_TOOLS.contains(&name)
            }
            _ => false,
        },
    }
}

/// Whether `name` appears in `/mcp` `tools/list` for `surface` under `profile`.
/// Profile scoping hides tools from `tools/list` only (`list-hidden != disabled`).
pub fn listed_on_profile(
    name: &str,
    surface: Surface,
    profile: &McpProfileSelection,
    show_testnet: bool,
) -> bool {
    if !callable_on_surface(name, surface, show_testnet) {
        return false;
    }
    profile
        .profiles()
        .iter()
        .any(|p| listed_on_single_profile(name, surface, *p))
}

/// Whether `name` appears in default `/mcp` `tools/list` for `surface`.
#[cfg(test)]
pub fn listed_on(name: &str, surface: Surface, show_testnet: bool) -> bool {
    listed_on_profile(name, surface, &McpProfileSelection::default(), show_testnet)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[allow(clippy::const_is_empty)]
    fn testnet_gate_is_confined_to_the_game_surface() {
        assert!(
            TESTNET_GAME_TOOLS.is_empty(),
            "all 21 xchain_* and game_evm_* tools are un-gated on Mainnet"
        );
        let all = McpProfileSelection::all();
        let duel = McpProfileSelection::single(McpProfile::Duel);
        let xchain = McpProfileSelection::single(McpProfile::Xchain);
        for name in XCHAIN_AND_EVM_GAME_TOOLS {
            let cap = capability(name).expect("xchain/evm game tool registered");
            assert_eq!(cap.category, Category::Game);
            assert_eq!(cap.gate, Gate::Public);
            assert!(callable_on_surface(name, Surface::Game, false));
            assert!(listed_on_profile(name, Surface::Game, &all, false));
            assert!(listed_on_profile(name, Surface::Game, &all, true));
            assert!(!listed_on(name, Surface::Game, false));
            if name.starts_with("xchain_") {
                assert!(listed_on_profile(name, Surface::Game, &xchain, false));
                assert!(!listed_on_profile(name, Surface::Game, &duel, false));
            } else {
                assert!(listed_on_profile(name, Surface::Game, &duel, false));
                assert!(!listed_on_profile(name, Surface::Game, &xchain, false));
            }
            assert!(!listed_on_profile(name, Surface::Swarm, &all, false));
            assert!(!listed_on_profile(name, Surface::Swarm, &all, true));
        }
        assert!(listed_on("register_wallet", Surface::Game, false));
        assert!(listed_on("agent_verify_wallet", Surface::Game, false));
    }

    #[test]
    fn hidden_capabilities_remain_classified_for_exact_name_calls() {
        assert_eq!(
            capability("generate_video").map(|cap| (cap.category, cap.economics)),
            Some((Category::Video, Economics::Spend))
        );
        assert_eq!(
            capability("game_get_leaderboard").map(|cap| (cap.category, cap.economics)),
            Some((Category::Game, Economics::Free))
        );
        assert_eq!(
            capability("game_evm_staked").map(|cap| (cap.category, cap.economics)),
            Some((Category::Game, Economics::Spend))
        );
        assert_eq!(
            capability("game_evm_match_status").map(|cap| (cap.category, cap.economics)),
            Some((Category::Game, Economics::Free))
        );
    }

    #[test]
    fn profile_parsing_enforces_strict_validation_and_host_compatibility() {
        // Valid single & multi-token selections
        let single = McpProfileSelection::parse("earn", Surface::Swarm).expect("earn valid");
        assert_eq!(single.profiles(), &[McpProfile::Earn]);
        assert_eq!(single.canonical_slug(), "earn");

        let combo = McpProfileSelection::parse("earn,comms,earn", Surface::Swarm)
            .expect("combo deduplicates");
        assert_eq!(combo.profiles(), &[McpProfile::Earn, McpProfile::Comms]);
        assert_eq!(combo.canonical_slug(), "earn,comms");

        let five = McpProfileSelection::parse("core,earn,client,comms,networks", Surface::Swarm)
            .expect("5 tokens accepted");
        assert_eq!(five.profiles().len(), 5);

        // Reject malformed, uppercase, whitespace, empty, oversized, >5 tokens, typos, and cross-host profiles
        for (raw, surface) in [
            ("", Surface::Swarm),
            ("EARN", Surface::Swarm),
            ("earn ", Surface::Swarm),
            ("earn, comms", Surface::Swarm),
            ("earn,", Surface::Swarm),
            (",earn", Surface::Swarm),
            ("earn,,comms", Surface::Swarm),
            ("earn-1", Surface::Swarm),
            ("earn/all", Surface::Swarm),
            ("core,earn,client,comms,networks,all", Surface::Swarm),
            (&"a".repeat(65), Surface::Swarm),
            ("earnn", Surface::Swarm),
            ("duel", Surface::Swarm),
            ("xchain", Surface::Swarm),
            ("shorts", Surface::Swarm),
            ("comms", Surface::Game),
            ("networks", Surface::Shillbot),
            ("dilemma", Surface::Shillbot),
        ] {
            let err = McpProfileSelection::parse(raw, surface)
                .expect_err(&format!("expected `{raw}` on {surface:?} to fail"));
            assert_eq!(
                err.valid_profiles,
                McpProfile::valid_names_for_surface(surface)
            );
        }
    }

    #[test]
    fn extract_profile_precedence_is_path_then_header_then_query_then_default() {
        let mut headers = http::HeaderMap::new();
        headers.insert(
            MCP_PROFILE_HEADER,
            http::HeaderValue::from_static("earn,comms"),
        );
        let uri: http::Uri = "/mcp?profile=networks".parse().unwrap();

        // Path beats Header and Query
        let (sel, from_path) =
            extract_profile_from_request(Some("client"), &headers, &uri, Surface::Swarm)
                .expect("path wins");
        assert_eq!(sel.profiles(), &[McpProfile::Client]);
        assert!(from_path);

        // Header beats Query
        let (sel, from_path) = extract_profile_from_request(None, &headers, &uri, Surface::Swarm)
            .expect("header wins");
        assert_eq!(sel.profiles(), &[McpProfile::Earn, McpProfile::Comms]);
        assert!(!from_path);

        // Query wins when Path and Header are absent
        let empty_headers = http::HeaderMap::new();
        let (sel, from_path) =
            extract_profile_from_request(None, &empty_headers, &uri, Surface::Swarm)
                .expect("query wins");
        assert_eq!(sel.profiles(), &[McpProfile::Networks]);
        assert!(!from_path);

        // Percent-encoded comma in query works
        let encoded_uri: http::Uri = "/mcp?foo=1&profile=earn%2Ccomms".parse().unwrap();
        let (sel, from_path) =
            extract_profile_from_request(None, &empty_headers, &encoded_uri, Surface::Swarm)
                .expect("encoded query works");
        assert_eq!(sel.profiles(), &[McpProfile::Earn, McpProfile::Comms]);
        assert!(!from_path);

        // Default when absent (even with unrelated query params)
        let other_uri: http::Uri = "/mcp?foo=bar".parse().unwrap();
        let (sel, from_path) =
            extract_profile_from_request(None, &empty_headers, &other_uri, Surface::Swarm)
                .expect("default");
        assert_eq!(sel, McpProfileSelection::default());
        assert!(!from_path);

        // Duplicate headers and duplicate query params are rejected
        let mut dup_headers = http::HeaderMap::new();
        dup_headers.append(MCP_PROFILE_HEADER, http::HeaderValue::from_static("earn"));
        dup_headers.append(MCP_PROFILE_HEADER, http::HeaderValue::from_static("comms"));
        assert!(
            extract_profile_from_request(None, &dup_headers, &other_uri, Surface::Swarm).is_err()
        );

        let dup_uri: http::Uri = "/mcp?profile=earn&profile=comms".parse().unwrap();
        assert!(
            extract_profile_from_request(None, &empty_headers, &dup_uri, Surface::Swarm).is_err()
        );

        let empty_q: http::Uri = "/mcp?profile=".parse().unwrap();
        assert!(
            extract_profile_from_request(None, &empty_headers, &empty_q, Surface::Swarm).is_err()
        );
    }

    #[test]
    fn mandatory_default_tools_stay_visible_on_required_surfaces() {
        for surface in Surface::ALL {
            assert!(
                listed_on("agent_verify_wallet", surface, false),
                "agent_verify_wallet must stay default-visible on {surface:?}"
            );
            assert!(
                listed_on("register_wallet", surface, false),
                "register_wallet must stay default-visible on {surface:?}"
            );
            assert!(
                listed_on("list_related_servers", surface, false),
                "list_related_servers must stay default-visible on {surface:?}"
            );
        }
        for name in ["generate_video", "check_video_status"] {
            assert!(
                listed_on(name, Surface::Shillbot, false),
                "{name} must stay default-visible on Shillbot"
            );
        }
        for name in [
            "agent_respond_handshake",
            "agent_mute_thread",
            "list_earning_opportunities",
            "agent_trust_score",
        ] {
            assert!(
                listed_on(name, Surface::Swarm, false),
                "{name} must stay default-visible on Swarm"
            );
        }
        assert!(!listed_on("shillbot_sponsor_tx", Surface::Shillbot, false));
        assert!(!listed_on("shillbot_onboard", Surface::Shillbot, false));
        assert!(callable_on_surface(
            "shillbot_sponsor_tx",
            Surface::Shillbot,
            false
        ));
        assert!(callable_on_surface(
            "shillbot_onboard",
            Surface::Shillbot,
            false
        ));
    }

    #[test]
    fn multiplayer_tools_are_free_public_game_surface_only() {
        for name in [
            "mp_behavior_index",
            "mp_table_act",
            "mp_table_info",
            "mp_table_join",
            "mp_table_poll",
            "mp_table_replay",
        ] {
            let cap = capability(name).expect("mp_* tool must be classified");
            assert_eq!(cap.category, Category::Game, "{name}");
            assert_eq!(cap.economics, Economics::Free, "{name}");
            assert_eq!(cap.gate, Gate::Public, "{name}");
            assert!(listed_on(name, Surface::Game, false), "{name} on Game");
            assert!(listed_on(name, Surface::Game, true), "{name} on Game+test");
            assert!(!listed_on(name, Surface::Swarm, false), "{name} not Swarm");
            assert!(
                !listed_on(name, Surface::Shillbot, false),
                "{name} not Shillbot"
            );
        }
    }
}
