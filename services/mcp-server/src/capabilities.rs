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

/// Tools hidden from default `/mcp` `tools/list` to keep initial agent context
/// lean while remaining 100% callable by exact name on `/mcp`, discoverable &
/// callable via `/mcp/code` (`search_tools` / `batch_read` / `execute_code`),
/// and covered 1:1 by `REST_PARITY_MANIFEST`.
pub const DEFAULT_LIST_HIDDEN_TOOLS: &[&str] = &[
    "shillbot_onboard",
    "agent_get_messages",
    "agent_ack_messages",
    "agent_set_latent_capabilities",
    "agent_send_latent_packet",
    "topic_delete",
    "network_list",
    "network_channel_read",
    "network_kv_get",
    "network_create",
    "network_join",
    "network_admin",
    "network_channel_post",
    "network_kv_set",
];

/// Whether `name` belongs to `surface`'s callable capability catalog (used by
/// `/mcp/code` `search_tools`, `batch_read`, `execute_code`, `render_surface_dts`,
/// and exact-name dispatch). Includes `DEFAULT_LIST_HIDDEN_TOOLS`.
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

/// Whether `name` appears in default `/mcp` `tools/list` for `surface`.
/// Omits `DEFAULT_LIST_HIDDEN_TOOLS` (`list-hidden != disabled`).
pub fn listed_on(name: &str, surface: Surface, show_testnet: bool) -> bool {
    !DEFAULT_LIST_HIDDEN_TOOLS.contains(&name) && callable_on_surface(name, surface, show_testnet)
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
        for name in XCHAIN_AND_EVM_GAME_TOOLS {
            let cap = capability(name).expect("xchain/evm game tool registered");
            assert_eq!(cap.category, Category::Game);
            assert_eq!(cap.gate, Gate::Public);
            assert!(listed_on(name, Surface::Game, false));
            assert!(listed_on(name, Surface::Game, true));
            assert!(!listed_on(name, Surface::Swarm, false));
            assert!(!listed_on(name, Surface::Swarm, true));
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
    fn default_list_hidden_tools_are_omitted_from_listed_on_but_callable_on_surface() {
        for &name in DEFAULT_LIST_HIDDEN_TOOLS {
            assert!(
                capability(name).is_some(),
                "{name} must remain registered in capability()"
            );
            for surface in Surface::ALL {
                assert!(
                    !listed_on(name, surface, false),
                    "{name} must be hidden from default tools/list on {surface:?}"
                );
            }
            assert!(
                callable_on_surface(name, Surface::Swarm, false),
                "{name} must remain callable_on_surface on Swarm"
            );
        }
        assert!(callable_on_surface(
            "shillbot_onboard",
            Surface::Shillbot,
            false
        ));
        assert!(!callable_on_surface(
            "agent_get_messages",
            Surface::Game,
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
