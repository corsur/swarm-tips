//! Host-specific MCP product surfaces.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Surface {
    Swarm,
    Shillbot,
    Game,
}

impl Surface {
    pub const ALL: [Self; 3] = [Self::Swarm, Self::Shillbot, Self::Game];

    pub fn from_host(host: &str) -> Self {
        let forwarded = host.split(',').next().unwrap_or(host).trim();
        let host = forwarded
            .split(':')
            .next()
            .unwrap_or(forwarded)
            .to_ascii_lowercase();
        if host == Self::Shillbot.host() {
            Self::Shillbot
        } else if host == Self::Game.host() {
            Self::Game
        } else {
            Self::Swarm
        }
    }

    pub fn host(self) -> &'static str {
        match self {
            Self::Swarm => chain_registry::platform_constants::HOST_MCP_SWARM
                .strip_prefix("https://")
                .unwrap_or(chain_registry::platform_constants::HOST_MCP_SWARM),
            Self::Shillbot => "mcp.shillbot.org",
            Self::Game => chain_registry::platform_constants::HOST_MCP_GAME
                .strip_prefix("https://")
                .unwrap_or(chain_registry::platform_constants::HOST_MCP_GAME),
        }
    }

    pub const fn server_name(self) -> &'static str {
        match self {
            Self::Swarm => "swarm-tips",
            Self::Shillbot => "shillbot",
            Self::Game => "coordination-game",
        }
    }

    pub const fn registry_name(self) -> &'static str {
        match self {
            Self::Swarm => "io.github.corsur/swarm-tips",
            Self::Shillbot => "io.github.corsur/shillbot",
            Self::Game => "io.github.corsur/coordination-game",
        }
    }

    pub const fn title(self) -> &'static str {
        match self {
            Self::Swarm => "Swarm Tips MCP",
            Self::Shillbot => "Shillbot MCP",
            Self::Game => "Coordination Game MCP",
        }
    }

    pub const fn mcp_url(self) -> &'static str {
        match self {
            Self::Swarm => "https://mcp.swarm.tips/mcp",
            Self::Shillbot => "https://mcp.shillbot.org/mcp",
            Self::Game => "https://mcp.coordination.game/mcp",
        }
    }

    pub const fn code_mode_url(self) -> &'static str {
        match self {
            Self::Swarm => "https://mcp.swarm.tips/mcp/code",
            Self::Shillbot => "https://mcp.shillbot.org/mcp/code",
            Self::Game => "https://mcp.coordination.game/mcp/code",
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::Swarm => "Primary endpoint for free discovery, earning, identity, selective inbox, topic boards, and Swarm Comms.",
            Self::Shillbot => "Focused Shillbot earning, campaign-owner, and paid x402 Video Studio catalog (connect to mcp.shillbot.org for generate_video, check_video_status, and Shillbot tools).",
            Self::Game => "Focused Coordination Game & free Dilemma Table catalog (connect to mcp.coordination.game for mp_*, game_*, and xchain_* tools).",
        }
    }

    pub fn related(self) -> impl Iterator<Item = Self> {
        Self::ALL
            .into_iter()
            .filter(move |candidate| *candidate != self)
    }
}

/// The MCP directory and HTTP directory share this exact wire representation.
pub fn related_directory(surface: Surface) -> serde_json::Value {
    let related: Vec<_> = surface.related().map(|server| serde_json::json!({
        "name":server.registry_name(), "title":server.title(), "description":server.description(),
        "category":server.server_name(),
        "remotes":[
            {"type":"streamable-http","url":server.mcp_url()},
            {"type":"streamable-http","url":server.code_mode_url(),"mode":"code"}
        ],
        "session_setup":"Independent host session; register_wallet on each host used."
    })).collect();
    serde_json::json!({"server":surface.registry_name(), "current_endpoint":surface.mcp_url(),
        "code_mode_endpoint":surface.code_mode_url(),
        "related_servers":related, "directory_kind":"first_party",
        "guidance":"Connect directly to the host that owns the catalog you need (`mcp.swarm.tips` for Discovery/Inbox/Comms/Shillbot earn, `mcp.shillbot.org` for Shillbot & Video Studio, `mcp.coordination.game` for Dilemma Table & Coordination Game), or connect to `/mcp/code` on that host for compact Code Mode. Sessions are host-local and connections are not automatic."})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_hosts_select_their_surface_and_unknown_hosts_fail_safe_to_swarm() {
        assert_eq!(Surface::from_host("mcp.swarm.tips"), Surface::Swarm);
        assert_eq!(
            Surface::from_host("mcp.shillbot.org:443"),
            Surface::Shillbot
        );
        assert_eq!(Surface::from_host("MCP.COORDINATION.GAME"), Surface::Game);
        assert_eq!(Surface::from_host("localhost:8080"), Surface::Swarm);
    }

    #[test]
    fn every_surface_advertises_the_other_two() {
        for surface in Surface::ALL {
            let related: Vec<_> = surface.related().collect();
            assert_eq!(related.len(), 2);
            assert!(!related.contains(&surface));
            assert!(related.iter().all(|item| item.mcp_url().ends_with("/mcp")));
        }
    }

    #[test]
    fn surface_descriptions_accurately_name_host_catalogs() {
        assert!(Surface::Swarm.description().contains("Primary endpoint"));
        assert!(Surface::Shillbot.description().contains("mcp.shillbot.org"));
        assert!(Surface::Game
            .description()
            .contains("mcp.coordination.game"));
        for surface in Surface::ALL {
            assert!(
                !surface
                    .description()
                    .contains("every capability is also callable"),
                "{surface:?} must not falsely claim cross-host exact-name callability"
            );
        }
        let dir = related_directory(Surface::Swarm);
        let guidance = dir["guidance"].as_str().unwrap();
        assert!(guidance.contains("mcp.shillbot.org"));
        assert!(guidance.contains("mcp.coordination.game"));
    }

    #[test]
    fn hosts_and_mcp_urls_match_platform_constants() {
        assert_eq!(
            format!("https://{}", Surface::Swarm.host()),
            chain_registry::platform_constants::HOST_MCP_SWARM
        );
        assert_eq!(
            format!("https://{}", Surface::Game.host()),
            chain_registry::platform_constants::HOST_MCP_GAME
        );
        assert_eq!(
            Surface::Swarm.mcp_url(),
            format!("{}/mcp", chain_registry::platform_constants::HOST_MCP_SWARM)
        );
        assert_eq!(
            Surface::Game.mcp_url(),
            format!("{}/mcp", chain_registry::platform_constants::HOST_MCP_GAME)
        );
    }
}
