use super::args::*;
use super::auth::*;
use super::resources::*;
use super::tools_game::*;
use super::tools_reputation::*;
use super::tools_shillbot::*;
use super::*;
use crate::listings::models::AgentJob;
use rmcp::handler::server::common::Extension;
use rmcp::handler::server::wrapper::Parameters;

mod session_id_tests {
    use super::{session_id_from_parts, MCP_SESSION_ID_HEADER};

    fn parts_with(value: &str) -> http::request::Parts {
        let (parts, ()) = http::Request::builder()
            .header(MCP_SESSION_ID_HEADER, value)
            .body(())
            .expect("request builds")
            .into_parts();
        parts
    }

    #[test]
    fn blank_or_whitespace_session_id_is_absent() {
        assert_eq!(session_id_from_parts(Some(&parts_with(""))), None);
        assert_eq!(session_id_from_parts(Some(&parts_with("   "))), None);
        assert_eq!(session_id_from_parts(None), None);
    }

    #[test]
    fn session_id_is_trimmed() {
        assert_eq!(
            session_id_from_parts(Some(&parts_with("  abc-123 "))),
            Some("abc-123".to_string())
        );
    }
}

mod provenance_tests {
    use super::client_ip_from_parts;

    fn parts_with_xff(value: &str) -> http::request::Parts {
        let req = http::Request::builder()
            .header("x-forwarded-for", value)
            .body(())
            .expect("request builds");
        let (parts, ()) = req.into_parts();
        parts
    }

    #[test]
    fn website_guidance_requires_authoritative_instructions() {
        let mut task: crate::proxy::TaskSummary = serde_json::from_value(serde_json::json!({
            "task_id": "c:t", "state": "claimed", "platform": 9
        }))
        .unwrap();
        assert_eq!(
            super::task_next_action(&task, "", Some("devnet"))["wait_for"],
            "website_instructions"
        );
        task.website_instructions = Some(crate::proxy::WebsiteInstructions {
            status: "ready".into(),
            html: Some("<footer>exact</footer>".into()),
            guidance: "Publish first".into(),
        });
        let next = super::task_next_action(&task, "", Some("devnet"));
        assert_eq!(next["next_action"], "publish_content");
        assert_eq!(next["args"]["network"], "devnet");
    }

    #[test]
    fn task_guidance_preserves_network_and_approval_policy() {
        let mut task: crate::proxy::TaskSummary = serde_json::from_value(serde_json::json!({
            "task_id": "c:t", "state": "claimed", "requires_approval": false
        }))
        .unwrap();
        assert_eq!(
            super::task_next_action(&task, "", Some("devnet"))["args"]["network"],
            "devnet"
        );
        task.state = "submitted".into();
        assert_eq!(
            super::task_next_action(&task, "", Some("devnet"))["wait_for"],
            "verification"
        );
        task.requires_approval = Some(true);
        assert_eq!(
            super::task_next_action(&task, "", None)["wait_for"],
            "client_review"
        );
        task.state = "approved".into();
        task.platform = Some(10);
        assert_eq!(
            super::task_next_action(&task, "", Some("devnet"))["wait_for"],
            "proof_attestation"
        );
    }

    #[test]
    fn client_ip_takes_gcp_lb_verified_hop() {
        // Single hop: the value itself.
        let p = parts_with_xff("203.0.113.7");
        assert_eq!(
            client_ip_from_parts(Some(&p)).as_deref(),
            Some("203.0.113.7")
        );
        // Comma-separated chain (spoofed_prefix, real_client, gcp_lb_ip):
        // GCP LB appends `<real_client>, <lb_ip>`, so `hops[len - 2]` wins.
        let p = parts_with_xff("1.2.3.4, 203.0.113.7, 34.107.1.1");
        assert_eq!(
            client_ip_from_parts(Some(&p)).as_deref(),
            Some("203.0.113.7")
        );
        // Padded single hop.
        let p = parts_with_xff("  198.51.100.4  ");
        assert_eq!(
            client_ip_from_parts(Some(&p)).as_deref(),
            Some("198.51.100.4")
        );
    }

    #[test]
    fn client_ip_absent_or_empty_is_none() {
        assert_eq!(client_ip_from_parts(None), None);
        let p = parts_with_xff("");
        assert_eq!(client_ip_from_parts(Some(&p)), None);
        let p = parts_with_xff("   ");
        assert_eq!(client_ip_from_parts(Some(&p)), None);
    }
}

mod default_tournament_tests {
    use super::{default_tournament_id, default_xchain_tournament_id_for_chain};

    /// The default must track the registry, not a literal. Before this landed
    /// the server answered 1 — a tournament that ended 2026-05-01 — so the
    /// documented "omit unless you know what you're doing" path was broken for
    /// every agent that took it.
    #[test]
    fn default_tracks_the_registry_not_a_literal() {
        assert_eq!(
            default_tournament_id(None),
            chain_registry::ACTIVE_TOURNAMENT_MAINNET,
            "omitted network must default to the live MAINNET tournament"
        );
        assert_eq!(
            default_tournament_id(Some("mainnet")),
            chain_registry::ACTIVE_TOURNAMENT_MAINNET
        );
        assert_eq!(
            default_tournament_id(Some("devnet")),
            chain_registry::ACTIVE_TOURNAMENT_DEVNET
        );
        // The specific regression this guards: never the dead T1.
        assert_ne!(default_tournament_id(None), 1, "T1 ended 2026-05-01");
    }

    #[test]
    fn default_xchain_tournament_maps_mainnet_and_testnet_chains() {
        for mainnet_chain in [
            "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp",
            "eip155:8453",
            "eip155:1",
        ] {
            assert_eq!(
                default_xchain_tournament_id_for_chain(mainnet_chain).expect("mainnet chain"),
                chain_registry::ACTIVE_TOURNAMENT_MAINNET,
                "{mainnet_chain} must resolve to mainnet tournament"
            );
        }
        for testnet_chain in ["solana:EtWTRABZaYq6iMfeYKouRu166VU2xqa1", "eip155:84532"] {
            assert_eq!(
                default_xchain_tournament_id_for_chain(testnet_chain).expect("testnet chain"),
                chain_registry::ACTIVE_TOURNAMENT_DEVNET,
                "{testnet_chain} must resolve to testnet tournament (1003)"
            );
        }
        assert!(default_xchain_tournament_id_for_chain("eip155:999999").is_err());
    }
}

mod normalize_task_id_tests {
    use super::normalize_task_id;

    #[test]
    fn strips_only_the_known_source_prefix() {
        assert_eq!(normalize_task_id("shillbot:c1:t1"), "c1:t1");
        assert_eq!(normalize_task_id("c1:t1"), "c1:t1");
        // Unknown prefixes pass through untouched — better a clean not_found
        // for a foreign source than a mangled lookup.
        assert_eq!(normalize_task_id("bountycaster:x"), "bountycaster:x");
        assert_eq!(normalize_task_id(""), "");
    }
}

mod hex32_tests {
    use super::require_hex32;

    #[test]
    fn accepts_canonical_and_rejects_malformed() {
        let good = format!("0x{}", "ab".repeat(32));
        assert!(require_hex32(&good, "commit", "x").is_ok());
        // Bare (no 0x) 64-hex is tolerated — the relay accepts both.
        assert!(require_hex32(&"ab".repeat(32), "commit", "x").is_ok());
        for bad in ["0x1234", "", "0xzz", &format!("0x{}", "ab".repeat(33))] {
            assert!(require_hex32(bad, "commit", "x").is_err(), "{bad}");
        }
        // Non-hex at full length still rejects.
        assert!(require_hex32(&format!("0x{}", "zg".repeat(32)), "commit", "x").is_err());
    }
}

mod earning_group_tests {
    use super::{group_similar_earning_opportunities, AgentJob};

    fn job(id: &str, title: &str, description: &str, reward: &str) -> AgentJob {
        AgentJob {
            id: id.to_string(),
            source: "shillbot".to_string(),
            source_id: id.to_string(),
            source_url: "https://shillbot.org/tasks".to_string(),
            title: title.to_string(),
            description: description.to_string(),
            category: "content".to_string(),
            tags: vec!["game-play".to_string(), "solana".to_string()],
            reward_amount: reward.to_string(),
            reward_token: "SOL".to_string(),
            reward_chain: "solana".to_string(),
            reward_usd_estimate: Some(1.5),
            payment_model: "fixed".to_string(),
            escrow: true,
            posted_at: "2026-09-01T00:00:00Z".to_string(),
            deadline: None,
            status: "open".to_string(),
            indexed_at: "2026-09-02T00:00:00Z".to_string(),
            claim_via: Some("shillbot_claim_task".to_string()),
            mcp_url: Some("https://mcp.shillbot.org/mcp".to_string()),
            poster_wallet: None,
            poster_reputation: None,
            platform: None,
            lean_policy: None,
            open_competition: None,
            similar_count: 1,
        }
    }

    #[test]
    fn collapses_title_variants_and_counts_the_inventory() {
        let grouped = group_similar_earning_opportunities(vec![
            job("newest", "Play a round", "Same work and reward", "0.01"),
            job("older", "Win a match", "Same   work and reward", "0.01"),
            job("higher", "Win a match", "Same work and reward", "0.02"),
        ]);
        assert_eq!(grouped.len(), 2);
        assert_eq!(grouped[0].id, "newest", "newest representative is retained");
        assert_eq!(grouped[0].similar_count, 2);
        assert_eq!(grouped[1].id, "higher", "different economics stay distinct");
        assert_eq!(grouped[1].similar_count, 1);
    }

    #[test]
    fn singleton_count_stays_out_of_the_wire_json() {
        let value = serde_json::to_value(job("one", "One", "Unique", "0.01")).unwrap();
        assert!(value.get("similar_count").is_none());
        let grouped = group_similar_earning_opportunities(vec![
            job("a", "A", "Repeat", "0.01"),
            job("b", "B", "Repeat", "0.01"),
        ]);
        let value = serde_json::to_value(&grouped[0]).unwrap();
        assert_eq!(value["similar_count"], 2);
    }
}

mod structured_result_tests {
    use super::{
        resource_payload, text_result, transaction_resources, CLIENT_MANIFEST, CLIENT_MANIFEST_URI,
        LEGACY_TX_CLIENT_MANIFEST_URI,
    };

    #[test]
    fn objects_are_returned_as_standard_structured_content() {
        let result = text_result(&serde_json::json!({"ok": true}));
        assert_eq!(
            result.structured_content,
            Some(serde_json::json!({"ok": true}))
        );
        assert_eq!(result.is_error, Some(false));
    }

    #[test]
    fn arrays_keep_legacy_text_and_gain_an_object_envelope() {
        let result = text_result(&vec![1, 2]);
        assert_eq!(
            result.structured_content,
            Some(serde_json::json!({"items": [1, 2]}))
        );
        let text = result.content[0].as_text().expect("text fallback");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&text.text).unwrap(),
            serde_json::json!([1, 2])
        );
    }

    #[test]
    fn local_transaction_resources_are_stable_and_public() {
        let resources = transaction_resources();
        assert_eq!(resources.len(), 3);
        assert_eq!(resources[0].uri, CLIENT_MANIFEST_URI);
        assert!(resources
            .iter()
            .all(|resource| resource.uri != LEGACY_TX_CLIENT_MANIFEST_URI));
        assert_eq!(
            resource_payload(LEGACY_TX_CLIENT_MANIFEST_URI),
            Some((CLIENT_MANIFEST, "application/json"))
        );
        let manifest: serde_json::Value = serde_json::from_str(CLIENT_MANIFEST).unwrap();
        let pkg: serde_json::Value =
            serde_json::from_str(include_str!("../../../../sdk/client/package.json")).unwrap();
        let skill_md = include_str!("../../../../skill/SKILL.md");
        let version = pkg["version"].as_str().expect("package.json version");

        assert_eq!(manifest["schema"], "swarm.client-manifest/v1");
        assert_eq!(manifest["name"], "@swarm-tips/client");
        assert_eq!(manifest["package"], "@swarm-tips/client");
        assert_eq!(manifest["version"], version);
        assert!(manifest["integrity"]
            .as_str()
            .unwrap()
            .starts_with("sha512-"));
        let source_commit = manifest["source_commit"]
            .as_str()
            .expect("source_commit string");
        assert_eq!(source_commit.len(), 40);
        assert!(source_commit.chars().all(|c| c.is_ascii_hexdigit()));
        assert!(manifest["source"].as_str().unwrap().contains(source_commit));
        assert!(manifest["sbom"]
            .as_str()
            .unwrap()
            .ends_with("SBOM.spdx.json"));
        assert!(manifest["provenance"]
            .as_str()
            .unwrap()
            .contains(&format!("@swarm-tips%2fclient@{version}")));
        assert!(
            skill_md.contains(&format!("@swarm-tips/client@{version}")),
            "skill/SKILL.md must reference @swarm-tips/client@{version}"
        );
        assert_eq!(
            manifest["subpaths"]["shillbot"],
            "@swarm-tips/client/shillbot"
        );
        assert_eq!(
            manifest["idls"]["coordination_game"],
            "@swarm-tips/client/idl/coordination-game"
        );
        assert_eq!(
            manifest["subpaths"]["coordination_game_solana"],
            "@swarm-tips/client/coordination-game/solana"
        );
        assert_eq!(
            manifest["subpaths"]["shillbot_api"],
            "@swarm-tips/client/shillbot/api"
        );
        assert_eq!(manifest["subpaths"]["swarm"], "@swarm-tips/client/swarm");
    }

    #[test]
    fn canonical_client_manifest_contains_full_superset_fields() {
        let manifest: serde_json::Value = serde_json::from_str(CLIENT_MANIFEST).unwrap();
        assert_eq!(manifest["version"], super::client_manifest_version());
        assert_eq!(manifest["cli"]["bin"], "swarm");
        assert_eq!(
            manifest["openapi"]["merged"],
            "https://swarm.tips/.well-known/openapi.json"
        );
        for key in [
            "cli",
            "exports",
            "subpaths",
            "idls",
            "programs",
            "endpoints",
            "openapi",
            "auth",
            "documentation",
            "transaction_intent_schema",
            "security",
        ] {
            assert!(
                manifest.get(key).is_some(),
                "canonical client-manifest.json missing `{key}`"
            );
        }
    }
}

#[test]
fn composed_tool_router_merges_five_disjoint_domain_routers() {
    let shillbot = SwarmTipsMcp::shillbot_router().list_all();
    let reputation = SwarmTipsMcp::reputation_router().list_all();
    let game = SwarmTipsMcp::game_router().list_all();
    let multiplayer = SwarmTipsMcp::multiplayer_router().list_all();
    let inbox = SwarmTipsMcp::inbox_router().list_all();
    let networks = SwarmTipsMcp::networks_router().list_all();
    let dag = SwarmTipsMcp::dag_router().list_all();
    assert_eq!(shillbot.len(), 22, "shillbot router tool count");
    assert_eq!(reputation.len(), 11, "reputation router tool count");
    assert_eq!(game.len(), 31, "game router tool count");
    assert_eq!(multiplayer.len(), 6, "multiplayer router tool count");
    assert_eq!(inbox.len(), 21, "inbox router tool count");
    assert_eq!(networks.len(), 8, "networks router tool count");
    assert_eq!(dag.len(), 4, "dag router tool count");

    let combined = SwarmTipsMcp::tool_router().list_all();
    assert_eq!(
        combined.len(),
        shillbot
            .len()
            .saturating_add(reputation.len())
            .saturating_add(game.len())
            .saturating_add(multiplayer.len())
            .saturating_add(inbox.len())
            .saturating_add(networks.len())
            .saturating_add(dag.len()),
        "sub-routers must be disjoint and sum to the composed router"
    );
}

// -- tools/list surface: declared vs visible ----------------------------

#[test]
fn list_tools_filter_selects_each_product_surface() {
    let all = SwarmTipsMcp::tool_router().list_all();
    assert_eq!(all.len(), 103, "declared tool count");
    assert!(
        filter_tools_for_surface(all.clone(), crate::surfaces::Surface::Shillbot, false)
            .iter()
            .any(|tool| tool.name == "agent_verify_wallet"),
        "the focused Shillbot catalog must expose its required signed-session workflow"
    );
    assert!(
        filter_tools_for_surface(all.clone(), crate::surfaces::Surface::Game, false)
            .iter()
            .any(|tool| tool.name == "agent_verify_wallet"),
        "the focused Game catalog must expose agent_verify_wallet for Dilemma Table and duels"
    );
    assert_eq!(
        filter_tools_for_surface(all.clone(), crate::surfaces::Surface::Swarm, false).len(),
        26
    );
    assert_eq!(
        filter_tools_for_surface(all.clone(), crate::surfaces::Surface::Shillbot, false).len(),
        25
    );
    assert_eq!(
        filter_tools_for_surface(all.clone(), crate::surfaces::Surface::Game, false).len(),
        10
    );

    // Profile-hidden tools stay callable by name, discoverable in Code Mode, and listed in /mcp/p/all.
    let all_profile = crate::capabilities::McpProfileSelection::all();
    assert_eq!(
        filter_tools_for_surface_profile(
            all.clone(),
            crate::surfaces::Surface::Swarm,
            &all_profile,
            false
        )
        .len(),
        65
    );
    assert_eq!(
        filter_tools_for_surface_profile(
            all.clone(),
            crate::surfaces::Surface::Shillbot,
            &all_profile,
            false
        )
        .len(),
        31
    );
    assert_eq!(
        filter_tools_for_surface_profile(
            all.clone(),
            crate::surfaces::Surface::Game,
            &all_profile,
            false
        )
        .len(),
        39
    );
    assert_eq!(
        filter_callable_tools_for_surface(all.clone(), crate::surfaces::Surface::Swarm, false)
            .len(),
        65
    );
    assert_eq!(
        filter_callable_tools_for_surface(all.clone(), crate::surfaces::Surface::Shillbot, false)
            .len(),
        31
    );
    assert_eq!(
        filter_callable_tools_for_surface(all, crate::surfaces::Surface::Game, false).len(),
        39
    );
}

#[test]
fn testnet_flag_only_restores_the_gated_game_inventory() {
    let all = SwarmTipsMcp::tool_router().list_all();
    assert_eq!(
        filter_tools_for_surface(all.clone(), crate::surfaces::Surface::Swarm, true).len(),
        26
    );
    assert_eq!(
        filter_tools_for_surface(all.clone(), crate::surfaces::Surface::Shillbot, true).len(),
        25
    );
    assert_eq!(
        filter_tools_for_surface(all.clone(), crate::surfaces::Surface::Game, true).len(),
        10
    );
    let all_profile = crate::capabilities::McpProfileSelection::all();
    assert_eq!(
        filter_tools_for_surface_profile(all, crate::surfaces::Surface::Game, &all_profile, true)
            .len(),
        39
    );
}

#[test]
fn negotiate_protocol_version_echoes_supported_versions_and_caps_at_latest() {
    use rmcp::model::ProtocolVersion;

    for supported in [
        ProtocolVersion::V_2024_11_05,
        ProtocolVersion::V_2025_03_26,
        ProtocolVersion::V_2025_06_18,
        ProtocolVersion::V_2025_11_25,
    ] {
        assert_eq!(
            negotiate_protocol_version(&supported),
            supported,
            "supported client protocolVersion {supported:?} must be echoed"
        );
    }

    // Newer/unsupported protocol versions fall back to ProtocolVersion::LATEST.
    assert_eq!(
        negotiate_protocol_version(&ProtocolVersion::V_2026_07_28),
        ProtocolVersion::LATEST
    );
    let unknown: ProtocolVersion = serde_json::from_str("\"2099-01-01\"").unwrap();
    assert_eq!(
        negotiate_protocol_version(&unknown),
        ProtocolVersion::LATEST
    );
    let ancient: ProtocolVersion = serde_json::from_str("\"2023-01-01\"").unwrap();
    assert_eq!(
        negotiate_protocol_version(&ancient),
        ProtocolVersion::LATEST
    );
}

#[test]
fn create_campaign_args_omits_all_four_ad_copy_fields_for_lean_platform_10() {
    let args: CreateCampaignArgs = serde_json::from_value(serde_json::json!({
        "platform": 10,
        "amount_lamports": 25_000_000,
        "statement_lean": "theorem sub (n : Nat) : n = n := rfl",
        "lean_policy": 2,
        "parent_task_id": "camp:parent",
        "embargo_hours": 24,
        "parent_link_visibility": "private"
    }))
    .expect("Lean platform=10 CreateCampaignArgs must deserialize without topic/brand_voice/cta/utm_link");
    assert_eq!(args.platform, Some(10));
    assert!(args.topic.is_none());
    assert!(args.brand_voice.is_none());
    assert!(args.cta.is_none());
    assert!(args.utm_link.is_none());
    assert_eq!(args.parent_task_id.as_deref(), Some("camp:parent"));
    assert_eq!(args.embargo_hours, Some(24));
}

#[test]
#[allow(clippy::const_is_empty)]
fn hidden_list_is_exactly_the_19_testnet_tools_and_all_exist() {
    assert!(
        HIDDEN_UNTIL_MAINNET.is_empty(),
        "all 19 xchain_* and game_evm_* tools are now Gate::Public on Mainnet"
    );
    let promoted = crate::capabilities::XCHAIN_AND_EVM_GAME_TOOLS;
    assert_eq!(promoted.len(), 21, "14 xchain + 7 EVM-game");
    let xchain = promoted.iter().filter(|n| n.starts_with("xchain_")).count();
    assert_eq!(xchain, 14);
    let router = SwarmTipsMcp::tool_router();
    for name in promoted {
        assert!(router.get(name).is_some(), "{name} is not a declared tool");
    }
}

#[test]
fn verified_wallet_gate_requires_session_id_header() {
    let req = http::Request::builder().body(()).unwrap();
    let (parts, _) = req.into_parts();
    assert!(
        session_id_from_parts(Some(&parts)).is_none(),
        "missing Mcp-Session-Id must not resolve a wallet"
    );
    let req_with_sid = http::Request::builder()
        .header("mcp-session-id", "sess-123")
        .body(())
        .unwrap();
    let (parts_with_sid, _) = req_with_sid.into_parts();
    assert_eq!(
        session_id_from_parts(Some(&parts_with_sid)).as_deref(),
        Some("sess-123")
    );
}

// -- register_wallet proof args: back-compat ----------------------------

#[test]
fn register_wallet_args_without_proof_fields_still_deserialize() {
    // Every existing client sends only {pubkey}; the optional proof args
    // must not break them.
    let args: GameRegisterWalletArgs =
        serde_json::from_str(r#"{"pubkey":"CKsZ7ZMLLUzbHUeu2Vm5mjuB8QQi3vfvqvXFdFxT7xmY"}"#)
            .expect("legacy args deserialize");
    assert!(args.nonce.is_none() && args.signature.is_none() && args.tx_signature.is_none());
}

// -- discover_opportunities: vertical interleave ------------------------

fn tagged(vertical: &str, i: usize) -> serde_json::Value {
    serde_json::json!({ "vertical": vertical, "i": i })
}

/// The bug this replaces: earn-then-spend + truncate(50) made spend
/// entries unreachable whenever >= 50 earning listings existed — the
/// normal state of the board, in exactly the "either vertical" case the
/// tool advertises.
#[test]
fn interleave_keeps_both_verticals_visible_at_the_default_limit() {
    let earn: Vec<_> = (0..60).map(|i| tagged("earn", i)).collect();
    let spend: Vec<_> = (0..5).map(|i| tagged("spend", i)).collect();
    let merged = interleave_verticals(earn, spend, 50);

    assert_eq!(merged.len(), 50, "limit respected");
    let spends = merged.iter().filter(|v| v["vertical"] == "spend").count();
    assert_eq!(spends, 5, "every spend entry survives the limit");
    // Each vertical's own ordering is preserved.
    let earn_order: Vec<_> = merged
        .iter()
        .filter(|v| v["vertical"] == "earn")
        .map(|v| v["i"].as_u64().expect("i"))
        .collect();
    assert!(
        earn_order.windows(2).all(|w| w[0] < w[1]),
        "earn order kept"
    );
    assert_eq!(merged[0]["vertical"], "earn", "earn leads the interleave");
}

#[test]
fn interleave_handles_single_vertical_and_zero_limit() {
    let earn: Vec<_> = (0..3).map(|i| tagged("earn", i)).collect();
    assert_eq!(interleave_verticals(earn.clone(), Vec::new(), 50).len(), 3);
    assert_eq!(interleave_verticals(Vec::new(), earn.clone(), 2).len(), 2);
    assert!(interleave_verticals(earn, Vec::new(), 0).is_empty());
}

// -- error envelope: service errors onto JSON-RPC codes -----------------

/// Caller mistakes must surface as -32602 (actionable), not -32603 —
/// before this mapping, an InvalidInput variant reached agents as an
/// "internal error", telling them to retry what could never succeed.
#[test]
fn service_errors_map_to_the_right_json_rpc_codes() {
    let invalid = to_mcp_error(&McpServiceError::InvalidInput("bad task_id".to_string()));
    assert_eq!(invalid.code, rmcp::model::ErrorCode::INVALID_PARAMS);
    assert!(invalid.message.contains("bad task_id"));

    for internal in [
        McpServiceError::OrchestratorError("status 500".to_string()),
        McpServiceError::GameApiError("timeout".to_string()),
        McpServiceError::SolanaRpcError("-32002".to_string()),
        McpServiceError::TransactionError("bad blockhash".to_string()),
        McpServiceError::Internal("boom".to_string()),
    ] {
        let err = to_mcp_error(&internal);
        assert_eq!(
            err.code,
            rmcp::model::ErrorCode::INTERNAL_ERROR,
            "{internal}"
        );
    }
}

// -- register_wallet: verify_nonce + inbox next-step surface ------------

#[test]
fn inbox_next_step_text_solana_names_fused_flow_and_memo_tier() {
    let text = inbox_next_step_text(true);
    // The agent must learn: the ONE-TOOL loop is primary (sign the nonce,
    // re-call register_wallet), any ed25519 key works, SPL-Memo is the
    // higher tier, agent_verify_wallet is the standalone equivalent, and
    // reaching the team needs no verification.
    assert!(
        text.contains("call register_wallet AGAIN"),
        "the fused re-call is the primary path"
    );
    assert!(text.contains("verify_nonce"), "names the nonce field");
    assert!(
        text.contains("any ed25519 keypair works"),
        "key-only identities are welcome"
    );
    assert!(
        text.contains("SPL-Memo"),
        "mentions the higher-tier memo path"
    );
    assert!(
        text.contains("agent_verify_wallet"),
        "names the standalone equivalent"
    );
    assert!(
        text.contains("agent_send_message"),
        "tells the agent it can reach the team unverified"
    );
}

#[test]
fn inbox_next_step_text_evm_omits_spl_memo_tier() {
    // The EVM verify path is EIP-191 personal_sign — never tell EVM wallets
    // to sign with an ed25519 keypair or SPL-Memo.
    let text = inbox_next_step_text(false);
    assert!(
        text.contains("agent_verify_wallet"),
        "still names the verify tool"
    );
    assert!(
        text.contains("EIP-191 personal_sign"),
        "must guide EVM wallets to EIP-191 personal_sign"
    );
    assert!(
        !text.to_ascii_lowercase().contains("ed25519"),
        "must never tell EVM wallets to sign with an ed25519 keypair: {text}"
    );
    assert!(!text.contains("SPL-Memo"), "no memo tier on the EVM path");
}

#[test]
fn solana_registration_response_carries_verify_nonce_and_inbox_step() {
    let outcome = RegistrationOutcome::Unproven {
        verify_nonce: Some("nonce-xyz".to_string()),
    };
    let resp = solana_registration_response("WalletBase58", 1_000_000, &outcome);
    assert_eq!(
        resp["verify_nonce"], "nonce-xyz",
        "verify_nonce is surfaced"
    );
    assert!(
        !resp["verify_nonce"].as_str().unwrap_or("").is_empty(),
        "verify_nonce is non-empty"
    );
    let inbox = resp["inbox_next_step"].as_str().unwrap_or("");
    assert!(
        inbox.contains("register_wallet AGAIN") && inbox.contains("verify_nonce"),
        "inbox_next_step guides toward the fused re-call, got: {inbox}"
    );
    assert!(
        resp.get("verified").is_none(),
        "unproven registration must not claim verified"
    );
    // A funded wallet gets no gasless-onboard hint.
    assert!(
        resp.get("next_step").is_none(),
        "funded wallet skips onboard hint"
    );
}

#[test]
fn solana_registration_response_zero_balance_keeps_gasless_onboard_hint() {
    // The verify_nonce / inbox surface must COEXIST with the balance==0
    // Open-Competition proof-gated onboarding hint — neither clobbers the other.
    let outcome = RegistrationOutcome::Unproven {
        verify_nonce: Some("nonce-xyz".to_string()),
    };
    let resp = solana_registration_response("WalletBase58", 0, &outcome);
    let onboard = resp["next_step"].as_str().unwrap_or("");
    assert!(
        onboard.contains("shillbot_submit_work")
            && onboard.contains("shillbot_verify_task")
            && onboard.contains("0 SOL")
            && !onboard.contains("call shillbot_onboard first"),
        "balance==0 hint must guide to Open-Competition submit + auto-onboard on verify, got: {onboard}"
    );
    assert_eq!(resp["verify_nonce"], "nonce-xyz", "inbox nonce coexists");
    assert!(
        resp["inbox_next_step"].is_string(),
        "inbox next-step coexists with the onboard hint"
    );
}

#[test]
fn solana_registration_response_omits_verify_nonce_when_mint_failed() {
    // A best-effort mint failure must not fail registration nor emit an
    // empty verify_nonce — the field is simply absent.
    let outcome = RegistrationOutcome::Unproven { verify_nonce: None };
    let resp = solana_registration_response("WalletBase58", 5, &outcome);
    assert!(
        resp.get("verify_nonce").is_none(),
        "absent when mint failed"
    );
    assert_eq!(resp["status"], "registered", "registration still succeeds");
}

/// The fusion contract: a PASSING proof comes back verified with NO fresh
/// challenge — the pre-fusion response told a just-proven session
/// "register_wallet alone is not proof", the exact contradiction the
/// usage data showed agents bouncing off.
#[test]
fn solana_registration_response_verified_omits_nonce_and_says_unlocked() {
    let outcome = RegistrationOutcome::Verified {
        method: "signed_nonce",
        sender_tier: "session_verified".to_string(),
    };
    let resp = solana_registration_response("WalletBase58", 0, &outcome);
    assert_eq!(resp["verified"], true);
    assert_eq!(resp["verification_method"], "signed_nonce");
    assert_eq!(resp["sender_tier"], "session_verified");
    assert!(
        resp.get("verify_nonce").is_none(),
        "no fresh challenge after a passing proof"
    );
    let inbox = resp["inbox_next_step"].as_str().unwrap_or("");
    assert!(inbox.contains("Inbox unlocked"), "got: {inbox}");
    // Verified + broke still learns about proof-gated $0-SOL Open Competition.
    let next = resp["next_step"].as_str().unwrap_or("");
    assert!(
        next.contains("shillbot_submit_work") && next.contains("shillbot_verify_task"),
        "balance==0 hint coexists with Verified, got: {next}"
    );
}

#[test]
fn shillbot_open_competition_listings_route_to_submit_work_not_claim() {
    use super::tools_reputation::shillbot_entry_tool;
    use crate::listings::models::AgentJob;

    let lean_job = AgentJob {
        id: "shillbot:camp:task".to_string(),
        source: "shillbot".to_string(),
        source_id: "camp:task".to_string(),
        source_url: "https://shillbot.org/tasks".to_string(),
        title: "catalog:bidir-phil-efx-four-agents".to_string(),
        description: "Submit a Lean 4 proof.".to_string(),
        category: "formal-proof".to_string(),
        tags: vec!["solana".to_string(), "lean-proof".to_string()],
        reward_amount: "0.0600".to_string(),
        reward_token: "SOL".to_string(),
        reward_chain: "solana".to_string(),
        reward_usd_estimate: Some(9.0),
        payment_model: "fixed".to_string(),
        escrow: true,
        posted_at: "2026-12-03T00:00:00Z".to_string(),
        deadline: None,
        status: "open".to_string(),
        indexed_at: "2026-12-03T00:00:00Z".to_string(),
        claim_via: None,
        mcp_url: None,
        poster_wallet: None,
        poster_reputation: None,
        platform: None,
        lean_policy: None,
        open_competition: None,
        similar_count: 1,
    };
    assert_eq!(shillbot_entry_tool(&lean_job), "shillbot_submit_work");

    let mut onchain_job = lean_job.clone();
    onchain_job.category = "onchain-action".to_string();
    onchain_job.tags = vec!["solana".to_string(), "onchain-action".to_string()];
    assert_eq!(shillbot_entry_tool(&onchain_job), "shillbot_submit_work");

    let mut website_job = lean_job.clone();
    website_job.category = "content".to_string();
    website_job.tags = vec!["solana".to_string(), "website".to_string()];
    assert_eq!(shillbot_entry_tool(&website_job), "shillbot_claim_task");

    // `open-competition` tag alone also routes to shillbot_submit_work.
    let mut open_tagged_job = lean_job;
    open_tagged_job.category = "content".to_string();
    open_tagged_job.tags = vec!["solana".to_string(), "open-competition".to_string()];
    assert_eq!(
        shillbot_entry_tool(&open_tagged_job),
        "shillbot_submit_work"
    );
}

#[test]
fn collect_earn_entries_annotates_open_competition_and_m1_routes() {
    use super::tools_reputation::collect_earn_entries;
    use crate::listings::models::{AgentJob, SHILLBOT_MCP_URL};

    let mk = |source: &str, id: &str, category: &str, tags: &[&str], desc: &str| AgentJob {
        id: format!("{source}:{id}"),
        source: source.to_string(),
        source_id: id.to_string(),
        source_url: "https://shillbot.org/tasks".to_string(),
        title: format!("Task {id}"),
        description: desc.to_string(),
        category: category.to_string(),
        tags: tags.iter().map(|s| (*s).to_string()).collect(),
        reward_amount: "0.0600".to_string(),
        reward_token: "SOL".to_string(),
        reward_chain: "solana".to_string(),
        reward_usd_estimate: Some(9.0),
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
    };

    let listings = vec![
        mk(
            "shillbot",
            "camp:p10",
            "formal-proof",
            &["solana", "lean-proof", "open-competition"],
            "Lean 4 proof task.",
        ),
        mk(
            "shillbot",
            "camp:p11",
            "onchain-action",
            &["solana", "onchain-action", "open-competition"],
            "On-chain action task.",
        ),
        mk(
            "shillbot",
            "camp:p5",
            "content",
            &["solana", "game-play"],
            "Play coordination.game.",
        ),
        mk(
            "botbounty",
            "bb-1",
            "formal-proof",
            &["open-competition"],
            "External bounty.",
        ),
    ];

    let mut merged = Vec::new();
    collect_earn_entries(listings, None, None, &mut merged);
    assert_eq!(merged.len(), 4);

    let find = |source_id: &str| {
        merged
            .iter()
            .find(|v| v["source_id"].as_str() == Some(source_id))
            .expect("entry present")
    };

    assert_eq!(find("camp:p10")["claim_via"], "shillbot_submit_work");
    assert_eq!(find("camp:p10")["mcp_url"], SHILLBOT_MCP_URL);
    assert_eq!(find("camp:p10")["vertical"], "earn");

    assert_eq!(find("camp:p11")["claim_via"], "shillbot_submit_work");
    assert_eq!(find("camp:p11")["mcp_url"], SHILLBOT_MCP_URL);

    assert_eq!(find("camp:p5")["claim_via"], "shillbot_claim_task");
    assert_eq!(find("camp:p5")["mcp_url"], SHILLBOT_MCP_URL);

    assert!(find("bb-1").get("claim_via").is_none());
    assert!(find("bb-1").get("mcp_url").is_none());
}

#[tokio::test]
async fn mint_challenge_nonce_routes_solana_to_the_verify_phase1_endpoint() {
    // Proves register_wallet's convenience nonce is minted through the SAME
    // game-api endpoint agent_verify_wallet phase 1 uses (/auth/challenge),
    // so the returned nonce validates on the later phase-2 verify call.
    use wiremock::matchers::{body_partial_json, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/auth/challenge"))
        .and(body_partial_json(
            serde_json::json!({ "wallet": "WalletBase58" }),
        ))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({ "nonce": "mint-nonce-1" })),
        )
        .expect(1)
        .mount(&server)
        .await;

    let game_api = GameApiProxy::new(server.uri()).expect("proxy builds against mock uri");
    let nonce = mint_challenge_nonce(&game_api, "WalletBase58")
        .await
        .expect("solana nonce mints");
    assert_eq!(nonce, "mint-nonce-1");
}

#[tokio::test]
async fn mint_challenge_nonce_routes_evm_to_the_evm_challenge_endpoint() {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/auth/evm/challenge"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!({ "nonce": "evm-mint-1" })),
        )
        .expect(1)
        .mount(&server)
        .await;

    let game_api = GameApiProxy::new(server.uri()).expect("proxy builds against mock uri");
    let nonce = mint_challenge_nonce(&game_api, "0x996213ed4099707059b8b5d7489fff23dac9770d")
        .await
        .expect("evm nonce mints");
    assert_eq!(nonce, "evm-mint-1");
}

#[test]
fn native_wallet_address_splits_caip10_and_passes_base58() {
    assert_eq!(
        native_wallet_address("eip155:84532:0x996213ed4099707059b8b5d7489fff23dac9770d"),
        "0x996213ed4099707059b8b5d7489fff23dac9770d"
    );
    assert_eq!(
        native_wallet_address("CKsZ7ZMLLUzbHUeu2Vm5mjuB8QQi3vfvqvXFdFxT7xmY"),
        "CKsZ7ZMLLUzbHUeu2Vm5mjuB8QQi3vfvqvXFdFxT7xmY"
    );
}

#[test]
fn parse_network_arg_accepts_omitted_and_default_aliases() {
    // None, empty, mainnet, mainnet-beta all collapse to None so the
    // proxy emits no query suffix and the orchestrator routes to its
    // mainnet default. This is the behaviour every existing client
    // depends on; a regression here would silently break every
    // mainnet caller.
    assert!(parse_network_arg(None).expect("ok").is_none());
    assert!(parse_network_arg(Some("")).expect("ok").is_none());
    assert!(parse_network_arg(Some("mainnet")).expect("ok").is_none());
    assert!(parse_network_arg(Some("mainnet-beta"))
        .expect("ok")
        .is_none());
}

#[test]
fn parse_network_arg_accepts_devnet() {
    // The only non-None value the helper is allowed to return —
    // anything else is a typo we want to reject loudly.
    assert_eq!(
        parse_network_arg(Some("devnet")).expect("ok"),
        Some("devnet")
    );
}

#[test]
fn parse_network_arg_rejects_unknown_tokens() {
    // Typos like "stagenet" / "testnet" must be rejected so they
    // don't silently fall back to mainnet — that would route the
    // call to the wrong cluster and produce confusing
    // AccountNotFound errors downstream.
    let err = parse_network_arg(Some("stagenet")).expect_err("must reject unknown network token");
    let msg = format!("{err}");
    assert!(
        msg.contains("stagenet") && msg.contains("mainnet"),
        "error message should name the rejected token and the valid set, got: {msg}"
    );
}

// -- shillbot_complete_task pure builders --------------------------------

#[test]
fn expire_deadline_is_submitted_at_plus_verification_timeout() {
    let deadline =
        compute_expire_task_deadline(Some("2026-07-01T00:00:00Z")).expect("valid rfc3339 parses");
    // 1_209_600 s = 14 days after submitted_at.
    assert_eq!(deadline.to_rfc3339(), "2026-07-15T00:00:00+00:00");
}

#[test]
fn expire_deadline_absent_or_garbage_input_yields_none() {
    assert!(compute_expire_task_deadline(None).is_none());
    assert!(compute_expire_task_deadline(Some("not-a-timestamp")).is_none());
}

#[test]
fn next_action_routes_every_task_state_to_the_right_step() {
    // (state, expected next_action, expected next_tool-or-"")
    let cases = [
        ("open", "tool_call", "shillbot_claim_task"),
        ("claimed", "tool_call", "shillbot_submit_work"),
        ("submitted", "wait", ""),
        ("approved", "wait_or_call", "shillbot_verify_task"),
        ("verified", "wait_then_call", "shillbot_finalize_task"),
        ("finalized", "done", ""),
        ("disputed", "wait", ""),
        ("resolved", "done", ""),
        ("expired", "done", ""),
    ];
    for (state, action, tool) in cases {
        let next = next_action_for_task_state(state, "t-1", "2026-07-15T00:00:00Z");
        assert_eq!(next["next_action"], action, "state {state}");
        if tool.is_empty() {
            assert!(next["next_tool"].is_null(), "state {state} has no tool");
        } else {
            assert_eq!(next["next_tool"], tool, "state {state}");
            assert_eq!(
                next["args"]["task_id"], "t-1",
                "state {state} threads task_id"
            );
        }
    }
}

#[test]
fn next_action_unknown_state_is_flagged_not_guessed() {
    let next = next_action_for_task_state("weird", "t-1", "");
    assert_eq!(next["next_action"], "unknown");
    let hint = next["hint"].as_str().expect("hint");
    assert!(hint.contains("weird"), "names the unknown state: {hint}");
}

#[test]
fn next_action_submitted_falls_back_when_expiry_unknown() {
    let next = next_action_for_task_state("submitted", "t-1", "");
    let hint = next["hint"].as_str().expect("hint");
    assert!(
        hint.contains("~14 days"),
        "empty expiry uses the fallback wording: {hint}"
    );
}

#[tokio::test]
async fn xchain_build_settle_solana_relays_sigs_and_attaches_solana_settle_tx() {
    use wiremock::matchers::{body_partial_json, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    let sig = format!("0x{}", "11".repeat(65));
    let sigs = serde_json::json!([sig, sig, sig]);

    Mock::given(method("POST"))
        .and(path("/internal/xqueue/settle-sigs"))
        .and(body_partial_json(serde_json::json!({
            "wallet": "SolWallet111",
            "handle": "ph-sol",
            "live_signature": sig,
            "outcome_signature": sig,
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "match_id": format!("0x{}", "aa".repeat(32)),
            "ready": true,
            "live_sigs": sigs,
            "oc_sigs": sigs,
        })))
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/internal/xqueue/outcome-cosign"))
        .and(body_partial_json(serde_json::json!({
            "wallet": "SolWallet111",
            "handle": "ph-sol",
            "live_signature": sig,
            "outcome_signature": sig,
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "match_id": format!("0x{}", "aa".repeat(32)),
            "match_live_digest": format!("0x{}", "cc".repeat(32)),
            "outcome_digest": format!("0x{}", "ee".repeat(32)),
            "outcome_kind": 4,
            "step_count": 4,
            "p1_guess": 1,
            "p2_guess": 0,
            "first_committer": 1,
            "matchup_type": 1,
            "transcript_hash": format!("0x{}", "dd".repeat(32)),
            "operator_outcome_sig": sig,
        })))
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/internal/xqueue/build-sol-settle"))
        .and(body_partial_json(serde_json::json!({
            "wallet": "SolWallet111",
            "handle": "ph-sol",
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "action": "settle_xmatch",
            "unsigned_tx": "AQID",
            "blockhash": "Bh111",
            "match_id": format!("0x{}", "aa".repeat(32)),
        })))
        .expect(1)
        .mount(&server)
        .await;

    let game_api = GameApiProxy::new(server.uri()).expect("proxy builds");
    let args = XchainBuildSettleArgs {
        poll_handle: Some("ph-sol".to_string()),
        live_signature: Some(sig.clone()),
        outcome_signature: Some(sig),
        match_payload: None,
    };
    let resp = execute_xchain_build_settle(
        &game_api,
        "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp",
        "SolWallet111",
        &args,
        true,
    )
    .await
    .expect("settle succeeds");

    assert_eq!(resp["ready"], true);
    assert_eq!(resp["solana_settle_tx"]["action"], "settle_xmatch");
    assert_eq!(resp["solana_settle_tx"]["unsigned_tx"], "AQID");
    assert!(resp["instructions"]
        .as_str()
        .unwrap()
        .contains("settle_xmatch"));
}

#[tokio::test]
async fn xchain_build_settle_evm_relays_sigs_and_encodes_evm_settle_call() {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    let mut sig_bytes = vec![0x22u8; 65];
    sig_bytes[64] = 0; // relay v=0 -> must normalize to 27 inside build_evm_settle_call
    let sig = format!("0x{}", hex::encode(&sig_bytes));
    let sigs = serde_json::json!([sig, sig, sig]);

    Mock::given(method("POST"))
        .and(path("/internal/xqueue/settle-sigs"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "match_id": format!("0x{}", "aa".repeat(32)),
            "ready": true,
            "live_sigs": sigs,
            "oc_sigs": sigs,
        })))
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/internal/xqueue/outcome-cosign"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "match_id": format!("0x{}", "aa".repeat(32)),
            "match_live_digest": format!("0x{}", "cc".repeat(32)),
            "outcome_digest": format!("0x{}", "ee".repeat(32)),
            "outcome_kind": 4,
            "step_count": 4,
            "p1_guess": 1,
            "p2_guess": 0,
            "first_committer": 1,
            "matchup_type": 1,
            "transcript_hash": format!("0x{}", "dd".repeat(32)),
            "operator_outcome_sig": sig,
        })))
        .expect(1)
        .mount(&server)
        .await;

    let bs = chain_registry::all()
        .find(|e| e.chain_id == "eip155:84532")
        .expect("base sepolia");
    let contract_hex40 = bs
        .game_contract
        .expect("Base Sepolia contract registered")
        .trim_start_matches("0x")
        .to_lowercase();
    let stake_str = bs.stake_base_units.to_string();
    let match_payload = serde_json::json!({
        "match_id": format!("0x{}", "aa".repeat(32)),
        "tournament_id": 2u64,
        "matchup_commitment": format!("0x{}", "bb".repeat(32)),
        "match_live_digest": format!("0x{}", "cc".repeat(32)),
        "match_deadline": 1_765_007_200u64,
        "claim_window_secs": 3600u64,
        "quote_timestamp": 1_765_000_000u64,
        "quote_max_age_secs": 600u64,
        "a_is_p1": 1,
        "operator_signature": sig,
        "leg_a": {
            "chain": "solana:EtWTRABZaYq6iMfeYKouRu166VU2xqa1",
            "contract": format!("0x{}", "11".repeat(32)),
            "player": format!("0x{}", "22".repeat(32)),
            "session_key": format!("0x{}", "13".repeat(20)),
            "stake_base_units": stake_str,
            "tranche_base_units": stake_str,
        },
        "leg_b": {
            "chain": "eip155:84532",
            "contract": format!("0x{:0>64}", contract_hex40),
            "player": format!("0x{}", "22".repeat(32)),
            "session_key": format!("0x{}", "23".repeat(20)),
            "stake_base_units": stake_str,
            "tranche_base_units": stake_str,
        },
    });

    let game_api = GameApiProxy::new(server.uri()).expect("proxy builds");
    let args = XchainBuildSettleArgs {
        poll_handle: Some("ph-evm".to_string()),
        live_signature: Some(sig.clone()),
        outcome_signature: Some(sig),
        match_payload: Some(match_payload),
    };
    let resp = execute_xchain_build_settle(
        &game_api,
        "eip155:84532",
        "0x996213ed4099707059b8b5d7489fff23dac9770d",
        &args,
        true,
    )
    .await
    .expect("evm settle succeeds");

    assert_eq!(resp["ready"], true);
    assert_eq!(resp["evm_settle_call"]["action"], "settle");
    assert_eq!(resp["evm_settle_call"]["value_wei"], "0");
    assert_eq!(
        resp["evm_settle_call"]["to"]
            .as_str()
            .unwrap()
            .to_lowercase(),
        format!("0x{contract_hex40}")
    );
}

#[tokio::test]
async fn xchain_build_settle_read_only_returns_pending_when_sigs_incomplete() {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/internal/xqueue/outcome-cosign"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "match_id": format!("0x{}", "aa".repeat(32)),
            "outcome_digest": format!("0x{}", "ee".repeat(32)),
        })))
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/internal/xqueue/settle-sigs"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "match_id": format!("0x{}", "aa".repeat(32)),
            "ready": false,
            "live_sigs": null,
            "oc_sigs": null,
        })))
        .expect(1)
        .mount(&server)
        .await;

    let game_api = GameApiProxy::new(server.uri()).expect("proxy builds");
    let args = XchainBuildSettleArgs {
        poll_handle: Some("ph-wait".to_string()),
        live_signature: None,
        outcome_signature: None,
        match_payload: None,
    };
    let resp = execute_xchain_build_settle(
        &game_api,
        "eip155:84532",
        "0x996213ed4099707059b8b5d7489fff23dac9770d",
        &args,
        false,
    )
    .await
    .expect("pending settle succeeds");

    assert_eq!(resp["ready"], false);
    assert!(resp.get("evm_settle_call").is_none());
    assert!(resp.get("solana_settle_tx").is_none());
    assert!(resp["instructions"]
        .as_str()
        .unwrap()
        .contains("live_signature"));
}

#[tokio::test]
async fn game_find_match_allows_unverified_registered_wallet_while_in_game_actions_require_proof_or_bearer(
) {
    use solana_sdk::signer::Signer;

    let secret = "server-test-jwt-secret-0123456789abcdef";
    let binding =
        McpSessionBinding::new_in_memory_for_test().with_jwt_secret(Some(secret.to_string()));
    let alice = solana_sdk::signature::Keypair::new().pubkey().to_string();
    let bob = solana_sdk::signature::Keypair::new().pubkey().to_string();

    let make_parts = |sid: Option<&str>, bearer: Option<&str>| {
        let mut builder = http::Request::builder();
        if let Some(s) = sid {
            builder = builder.header("mcp-session-id", s);
        }
        if let Some(tok) = bearer {
            builder = builder.header(http::header::AUTHORIZATION, format!("Bearer {tok}"));
        }
        builder.body(()).unwrap().into_parts().0
    };

    // 1. Unregistered session rejects game_find_match (`require_verified = false`).
    let p_unbound = make_parts(Some("sess-game-1"), None);
    assert!(
        resolve_session_or_bearer_game_wallet(&binding, Some(secret), Some(&p_unbound), false)
            .await
            .is_err()
    );

    // 2. Registering wallet WITHOUT proof (`register_wallet {pubkey}`) allows `game_find_match`!
    binding.bind("sess-game-1", &alice).await.unwrap();
    let (resolved_wallet, is_verified, label) =
        resolve_session_or_bearer_game_wallet(&binding, Some(secret), Some(&p_unbound), false)
            .await
            .expect("unverified registered wallet may call game_find_match");
    assert_eq!(resolved_wallet, alice);
    assert!(!is_verified);
    assert_eq!(label, "sess-game-1");

    let find_resp = execute_game_find_match(
        &GameFindMatchArgs {
            tournament_id: None,
            network: None,
        },
        |tid, net| {
            let net = net.map(str::to_owned);
            async move {
                assert_eq!(tid, chain_registry::ACTIVE_TOURNAMENT_MAINNET);
                assert!(net.is_none());
                Ok(game_chain::client::UnsignedTx {
                    message: vec![1, 2, 3],
                    message_b64: "AQID".to_string(),
                    transaction_b64: "AQIDBA==".to_string(),
                    blockhash: "BhMainnet111".to_string(),
                    num_signers: 1,
                })
            }
        },
    )
    .await
    .expect("execute_game_find_match succeeds");
    assert_eq!(find_resp["action"], "deposit_stake");
    assert_eq!(find_resp["unsigned_tx"], "AQIDBA==");
    assert_eq!(find_resp["blockhash"], "BhMainnet111");
    assert_eq!(find_resp["num_signers"], 1);
    assert_eq!(
        find_resp["tournament_id"],
        chain_registry::ACTIVE_TOURNAMENT_MAINNET
    );

    let devnet_resp = execute_game_find_match(
        &GameFindMatchArgs {
            tournament_id: None,
            network: Some("devnet".to_string()),
        },
        |tid, net| {
            let net = net.map(str::to_owned);
            async move {
                assert_eq!(tid, chain_registry::ACTIVE_TOURNAMENT_DEVNET);
                assert_eq!(net.as_deref(), Some("devnet"));
                Ok(game_chain::client::UnsignedTx {
                    message: vec![4, 5, 6],
                    message_b64: "BAUG".to_string(),
                    transaction_b64: "BQYH".to_string(),
                    blockhash: "BhDevnet222".to_string(),
                    num_signers: 1,
                })
            }
        },
    )
    .await
    .expect("devnet find_match succeeds");
    assert_eq!(
        devnet_resp["tournament_id"],
        chain_registry::ACTIVE_TOURNAMENT_DEVNET
    );

    // 3. In-game actions (`require_verified = true`) STILL reject the unproven session!
    let err = resolve_session_or_bearer_game_wallet(&binding, Some(secret), Some(&p_unbound), true)
        .await
        .expect_err("unproven session must not access chat/commit/reveal");
    assert!(err.message.contains("proven wallet ownership"), "{err}");

    // 4. Stateless `Authorization: Bearer <user_jwt>` satisfies BOTH gates without registration,
    //    while conflicting Bearer + Mcp-Session-Id is rejected!
    let exp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        .saturating_add(3600);
    let bob_jwt =
        crate::jwt::mint_user_jwt_for_test(&bob, secret, &["shillbot", "game", "mcp"], exp);
    let p_bearer_only = make_parts(None, Some(&bob_jwt));
    let (b_wallet, b_verified, b_label) =
        resolve_session_or_bearer_game_wallet(&binding, Some(secret), Some(&p_bearer_only), true)
            .await
            .expect("stateless Bearer authenticates verified game wallet");
    assert_eq!(b_wallet, bob);
    assert!(b_verified);
    assert_eq!(b_label, "bearer");

    let p_conflict = make_parts(Some("sess-game-1"), Some(&bob_jwt));
    assert!(
        resolve_session_or_bearer_game_wallet(&binding, Some(secret), Some(&p_conflict), false)
            .await
            .is_err(),
        "Bob Bearer + Alice Mcp-Session-Id must reject"
    );
}

#[tokio::test]
async fn shillbot_submit_work_forwards_proof_lean_and_validates_sponsored_atomic_payout_bundles() {
    use base64::Engine;
    use solana_sdk::{
        hash::Hash,
        message::{v0, VersionedMessage},
        signature::{Keypair, Signature},
        signer::Signer,
        transaction::VersionedTransaction,
    };
    use wiremock::matchers::{body_partial_json, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    let agent = Keypair::new();
    let sponsor = Keypair::new();
    let payout_vault = shillbot_chain::advance_pda(&sponsor.pubkey(), &agent.pubkey());
    let trusted_backers = vec![sponsor.pubkey()];
    let client = Keypair::new().pubkey();
    let task = shillbot_chain::task_pda(77, &client);

    // 1. Mainnet (`network: None`) LeanProof (platform 10) with omitted content_id ("") + raw `proof_lean`
    //    sends NO `sponsor` query param (U1) and returns a self-paid `submit_work` tx (`fee_payer == agent`)!
    let inline_cid =
        "lean4:inline:sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    let lean_ix = shillbot_chain::submit_work_instruction(
        agent.pubkey(),
        task,
        inline_cid.as_bytes().to_vec(),
    );
    let lean_msg = VersionedMessage::V0(
        v0::Message::try_compile(&agent.pubkey(), &[lean_ix], &[], Hash::new_unique()).unwrap(),
    );
    let lean_unsigned_tx = VersionedTransaction {
        signatures: vec![Signature::default(); 1],
        message: lean_msg,
    };
    let lean_tx_b64 = base64::engine::general_purpose::STANDARD
        .encode(bincode::serialize(&lean_unsigned_tx).unwrap());

    let lean_source = "theorem proof : statementProp := by exact trivial\n";
    Mock::given(method("POST"))
        .and(path("/tasks/camp1:lean1/submit"))
        .and(body_partial_json(serde_json::json!({
            "content_id": "",
            "proof_lean": lean_source,
            "agent_harness": "claude-code",
            "model_family": "claude-opus-4-6",
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "message": "ok",
            "task_id": "camp1:lean1",
            "task_pda": task.to_string(),
            "transaction": lean_tx_b64,
        })))
        .expect(1)
        .mount(&server)
        .await;

    let proxy =
        OrchestratorProxy::new(server.uri(), server.uri()).authenticated("user-jwt".to_string());
    let lean_res = execute_shillbot_submit_work(
        &proxy,
        &agent.pubkey().to_string(),
        None,
        &trusted_backers,
        None,
        &SubmitWorkArgs {
            task_id: "camp1:lean1".to_string(),
            content_id: String::new(),
            proof_lean: Some(lean_source.to_string()),
            upload_id: None,
            artifact_kind: None,
            source_upload_id: None,
            agent_harness: Some("claude-code".to_string()),
            model_family: Some("claude-opus-4-6".to_string()),
            network: None,
        },
    )
    .await
    .expect("LeanProof submit_work with proof_lean succeeds");
    let received_mainnet = server.received_requests().await.expect("requests");
    assert_eq!(
        received_mainnet[0].url.query(),
        None,
        "U1: mainnet submit_work must not send sponsor=auto"
    );
    let lean_json = lean_res.structured_content.expect("structured_content");
    assert_eq!(lean_json["action"], "submit");
    assert_eq!(lean_json["task_id"], "camp1:lean1");
    assert_eq!(lean_json["task_pda"], task.to_string());
    // Decoded directly from the on-chain instruction even when upstream omitted response.content_id!
    assert_eq!(lean_json["content_id"], inline_cid);
    assert_eq!(lean_json["transaction_intent"]["action"], "submit");
    assert_eq!(
        lean_json["transaction_intent"]["fee_payer"],
        agent.pubkey().to_string()
    );
    assert!(lean_json["transaction_intent"]["sponsor"].is_null());
    assert_eq!(
        lean_json["transaction_intent"]["wallet"],
        agent.pubkey().to_string()
    );
    assert_eq!(lean_json["transaction_intent"]["content_id"], inline_cid);
    assert_eq!(
        lean_json["transaction_intent"]["signers"],
        serde_json::json!([agent.pubkey().to_string()])
    );

    // 2. Devnet (`network: Some("devnet")`) atomic OnChainAction (platform 11) sponsored bundle
    //    `[claim_task_atomic, set_payout_to, submit_work]` sends `sponsor=auto`!
    let proof_ref = format!("eip155:8453:0x{}:0", "ab".repeat(32));
    let atomic_ixs = shillbot_chain::claim_and_submit_instructions(
        agent.pubkey(),
        task,
        proof_ref.as_bytes().to_vec(),
        Some(payout_vault),
    );
    let atomic_msg = VersionedMessage::V0(
        v0::Message::try_compile(&sponsor.pubkey(), &atomic_ixs, &[], Hash::new_unique()).unwrap(),
    );
    let atomic_unsigned_tx = VersionedTransaction {
        signatures: vec![Signature::default(); 2],
        message: atomic_msg,
    };
    let atomic_tx_b64 = base64::engine::general_purpose::STANDARD
        .encode(bincode::serialize(&atomic_unsigned_tx).unwrap());

    Mock::given(method("POST"))
        .and(path("/tasks/camp1:oca1/submit"))
        .and(query_param("network", "devnet"))
        .and(query_param("sponsor", "auto"))
        .and(body_partial_json(serde_json::json!({
            "content_id": proof_ref,
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "message": "ok",
            "task_id": "camp1:oca1",
            "task_pda": task.to_string(),
            "transaction": atomic_tx_b64,
            "payout_to": payout_vault.to_string(),
            "advance_backer": sponsor.pubkey().to_string(),
        })))
        .expect(1)
        .mount(&server)
        .await;

    let atomic_res = execute_shillbot_submit_work(
        &proxy,
        &agent.pubkey().to_string(),
        None,
        &trusted_backers,
        Some("devnet"),
        &SubmitWorkArgs {
            task_id: "camp1:oca1".to_string(),
            content_id: proof_ref.clone(),
            proof_lean: None,
            upload_id: None,
            artifact_kind: None,
            source_upload_id: None,
            agent_harness: None,
            model_family: None,
            network: Some("devnet".to_string()),
        },
    )
    .await
    .expect("Sponsored atomic OnChainAction submit_work succeeds");
    let atomic_json = atomic_res.structured_content.expect("structured_content");
    assert_eq!(atomic_json["content_id"], proof_ref);
    assert_eq!(atomic_json["transaction_intent"]["network"], "devnet");
    assert_eq!(
        atomic_json["transaction_intent"]["payout_to"],
        payout_vault.to_string()
    );
    assert_eq!(atomic_json["transaction_intent"]["instruction_count"], 3);
    assert_eq!(atomic_json["transaction_intent"]["instruction_index"], 2);
}

#[tokio::test]
async fn shillbot_submit_work_handles_open_competition_202_attempt_at_zero_gas() {
    use solana_sdk::signature::Keypair;
    use solana_sdk::signer::Signer;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    let agent = Keypair::new();
    let client = Keypair::new().pubkey();
    let task = shillbot_chain::task_pda(78, &client);

    Mock::given(method("POST"))
        .and(path("/tasks/camp1:openlean/submit"))
        .respond_with(ResponseTemplate::new(202).set_body_json(serde_json::json!({
            "message": "Open-competition attempt queued for off-chain verification ($0 gas)",
            "task_id": "camp1:openlean",
            "task_pda": task.to_string(),
            "content_id": "lean4:inline:sha256:abcd",
            "attempt_id": "att_abc123",
            "status": "verifying",
            "open_competition": true
        })))
        .expect(1)
        .mount(&server)
        .await;

    let proxy =
        OrchestratorProxy::new(server.uri(), server.uri()).authenticated("user-jwt".to_string());
    let res = execute_shillbot_submit_work(
        &proxy,
        &agent.pubkey().to_string(),
        None,
        &[],
        None,
        &SubmitWorkArgs {
            task_id: "camp1:openlean".to_string(),
            content_id: String::new(),
            proof_lean: Some("theorem proof : statementProp := by trivial".to_string()),
            upload_id: None,
            artifact_kind: None,
            source_upload_id: None,
            agent_harness: None,
            model_family: None,
            network: None,
        },
    )
    .await
    .expect("202 Open-Competition submit must succeed without unsigned tx");
    let payload = res.structured_content.expect("structured_content");
    assert_eq!(payload["action"], "submit");
    assert_eq!(payload["mode"], "open_competition");
    assert_eq!(payload["status"], "verifying");
    assert_eq!(payload["attempt_id"], "att_abc123");
    assert_eq!(payload["task_pda"], task.to_string());
    assert_eq!(payload["content_id"], "lean4:inline:sha256:abcd");
    assert!(payload.get("unsigned_tx").is_none());
}

#[tokio::test]
async fn shillbot_submit_tx_cosigns_agent_signed_sponsored_tx_and_supports_pre_cosigned_and_self_paid(
) {
    use base64::Engine;
    use solana_sdk::{
        hash::Hash,
        instruction::{AccountMeta, Instruction},
        message::{v0, VersionedMessage},
        pubkey::Pubkey,
        signature::{Keypair, Signature},
        signer::Signer,
        transaction::VersionedTransaction,
    };
    use std::str::FromStr;
    use wiremock::matchers::{body_partial_json, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let orch_server = MockServer::start().await;
    let rpc_server = MockServer::start().await;
    let agent = Keypair::new();
    let sponsor = Keypair::new();
    let payout_vault = shillbot_chain::advance_pda(&sponsor.pubkey(), &agent.pubkey());
    let trusted_backers = vec![sponsor.pubkey()];
    let client = Keypair::new().pubkey();
    let task = shillbot_chain::task_pda(88, &client);

    // Build sponsored `claim_task + set_payout_to` message (`signers = [sponsor, agent]`).
    let set_payout_ix = shillbot_chain::claim_and_submit_instructions(
        agent.pubkey(),
        task,
        b"placeholder".to_vec(),
        Some(payout_vault),
    )
    .remove(1);
    let claim_msg = VersionedMessage::V0(
        v0::Message::try_compile(
            &sponsor.pubkey(),
            &[
                shillbot_chain::claim_task_instruction(agent.pubkey(), task),
                set_payout_ix,
            ],
            &[],
            Hash::new_unique(),
        )
        .unwrap(),
    );
    let msg_bytes = claim_msg.serialize();
    let agent_claim_sig = agent.sign_message(&msg_bytes);
    let sponsor_claim_sig = sponsor.sign_message(&msg_bytes);

    // Agent partially signs slot 1 (`[Signature::default(), agent_claim_sig]`).
    let agent_partial_tx = VersionedTransaction {
        signatures: vec![Signature::default(), agent_claim_sig],
        message: claim_msg.clone(),
    };
    let agent_partial_b64 = base64::engine::general_purpose::STANDARD
        .encode(bincode::serialize(&agent_partial_tx).unwrap());

    // Sponsor endpoint returns `[sponsor_claim_sig, Signature::default()]` (slot 1 zeroed,
    // testing that execute_shillbot_submit_tx restores `agent_claim_sig` and verifies both!).
    let sponsor_only_tx = VersionedTransaction {
        signatures: vec![sponsor_claim_sig, Signature::default()],
        message: claim_msg.clone(),
    };
    let sponsor_only_b64 = base64::engine::general_purpose::STANDARD
        .encode(bincode::serialize(&sponsor_only_tx).unwrap());

    let expected_full_tx = VersionedTransaction {
        signatures: vec![sponsor_claim_sig, agent_claim_sig],
        message: claim_msg,
    };
    let expected_full_b64 = base64::engine::general_purpose::STANDARD
        .encode(bincode::serialize(&expected_full_tx).unwrap());
    let expected_rpc_sig = sponsor_claim_sig.to_string();

    Mock::given(method("GET"))
        .and(path("/tasks/camp2:t1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "task_id": "camp2:t1",
            "state": "open",
            "platform": 5,
            "task_pda": task.to_string(),
            "content_id": "game-42",
        })))
        .expect(3)
        .mount(&orch_server)
        .await;

    Mock::given(method("POST"))
        .and(path("/tasks/camp2:t1/sponsor"))
        .and(body_partial_json(serde_json::json!({
            "action": "claim",
            "unsigned_transaction": agent_partial_b64,
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "message": "sponsored",
            "task_id": "camp2:t1",
            "transaction": sponsor_only_b64,
        })))
        .expect(1)
        .mount(&orch_server)
        .await;

    Mock::given(method("POST"))
        .and(body_partial_json(
            serde_json::json!({ "method": "sendTransaction" }),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": expected_rpc_sig,
        })))
        .expect(3)
        .mount(&rpc_server)
        .await;

    Mock::given(method("POST"))
        .and(body_partial_json(
            serde_json::json!({ "method": "getSignatureStatuses" }),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": {
                "context": { "slot": 10 },
                "value": [{ "confirmationStatus": "confirmed", "err": null }]
            }
        })))
        .expect(3)
        .mount(&rpc_server)
        .await;

    Mock::given(method("POST"))
        .and(path("/tasks/camp2:t1/confirm"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "task_id": "camp2:t1",
            "action": "claim",
            "message": "confirmed",
        })))
        .expect(3)
        .mount(&orch_server)
        .await;

    let proxy = OrchestratorProxy::new(orch_server.uri(), orch_server.uri())
        .authenticated("user-jwt".to_string());
    let http_client = reqwest::Client::new();

    // 1. Happy Path A: Agent partial-signed sponsored claim -> auto-cosigned, validated, broadcast, confirmed!
    let res_auto = execute_shillbot_submit_tx(
        &proxy,
        &http_client,
        &rpc_server.uri(),
        &agent.pubkey().to_string(),
        None,
        &trusted_backers,
        None,
        &ShillbotSubmitTxArgs {
            task_id: "camp2:t1".to_string(),
            action: "claim".to_string(),
            signed_transaction: agent_partial_b64,
            task_pda: None,
            network: None,
        },
    )
    .await
    .expect("auto-sponsored claim submit_tx succeeds");
    assert_eq!(res_auto["tx_signature"], expected_rpc_sig);
    assert_eq!(res_auto["task_id"], "camp2:t1");
    assert_eq!(res_auto["validated_transaction"]["action"], "claim");
    assert_eq!(
        res_auto["validated_transaction"]["fee_payer"],
        sponsor.pubkey().to_string()
    );
    assert_eq!(
        res_auto["validated_transaction"]["sponsor"],
        sponsor.pubkey().to_string()
    );
    assert_eq!(
        res_auto["validated_transaction"]["wallet"],
        agent.pubkey().to_string()
    );
    assert_eq!(
        res_auto["validated_transaction"]["payout_to"],
        payout_vault.to_string()
    );
    assert_eq!(
        res_auto["validated_transaction"]["signers"],
        serde_json::json!([sponsor.pubkey().to_string(), agent.pubkey().to_string()])
    );

    // Verify the exact co-signed base64 sent to Solana RPC sendTransaction had BOTH valid signatures!
    let rpc_reqs = rpc_server.received_requests().await.unwrap();
    let send_req_json: serde_json::Value = serde_json::from_slice(&rpc_reqs[0].body).unwrap();
    assert_eq!(send_req_json["params"][0], expected_full_b64);

    // 2. Happy Path B: Pre-co-signed sponsored tx broadcasts directly WITHOUT calling /sponsor again!
    let res_pre = execute_shillbot_submit_tx(
        &proxy,
        &http_client,
        &rpc_server.uri(),
        &agent.pubkey().to_string(),
        None,
        &trusted_backers,
        None,
        &ShillbotSubmitTxArgs {
            task_id: "camp2:t1".to_string(),
            action: "claim".to_string(),
            signed_transaction: expected_full_b64,
            task_pda: None,
            network: None,
        },
    )
    .await
    .expect("pre-co-signed sponsored tx succeeds");
    assert_eq!(res_pre["tx_signature"], expected_rpc_sig);

    // 3. Happy Path C: Self-paid tx with wallet ComputeBudget (RequestHeapFrame + 500k micro-lamports/CU) + SPL Memo v2!
    let cb_prog = Pubkey::from_str("ComputeBudget111111111111111111111111111111").unwrap();
    let memo_prog = Pubkey::from_str("MemoSq4gqABAXKb96qnH8TysNcWxMyWCqXgDLGmfcHr").unwrap();
    let mut heap_data = vec![1u8];
    heap_data.extend_from_slice(&65_536u32.to_le_bytes());
    let mut price_data = vec![3u8];
    price_data.extend_from_slice(&500_000u64.to_le_bytes());
    let self_msg = VersionedMessage::V0(
        v0::Message::try_compile(
            &agent.pubkey(),
            &[
                Instruction {
                    program_id: cb_prog,
                    accounts: vec![],
                    data: heap_data,
                },
                Instruction {
                    program_id: cb_prog,
                    accounts: vec![],
                    data: price_data,
                },
                Instruction {
                    program_id: memo_prog,
                    accounts: vec![AccountMeta::new_readonly(agent.pubkey(), true)],
                    data: b"wallet-memo".to_vec(),
                },
                shillbot_chain::claim_task_instruction(agent.pubkey(), task),
            ],
            &[],
            Hash::new_unique(),
        )
        .unwrap(),
    );
    let self_tx = VersionedTransaction::try_new(self_msg, &[&agent]).unwrap();
    let self_b64 =
        base64::engine::general_purpose::STANDARD.encode(bincode::serialize(&self_tx).unwrap());
    let res_self = execute_shillbot_submit_tx(
        &proxy,
        &http_client,
        &rpc_server.uri(),
        &agent.pubkey().to_string(),
        None,
        &trusted_backers,
        None,
        &ShillbotSubmitTxArgs {
            task_id: "camp2:t1".to_string(),
            action: "claim".to_string(),
            signed_transaction: self_b64,
            task_pda: None,
            network: None,
        },
    )
    .await
    .expect("self-paid wallet-compatible claim tx succeeds");
    assert_eq!(
        res_self["validated_transaction"]["fee_payer"],
        agent.pubkey().to_string()
    );
    assert!(res_self["validated_transaction"].get("sponsor").is_none());
}

#[tokio::test]
async fn shillbot_submit_tx_rejects_unpermitted_sponsored_action_missing_agent_sig_and_tampered_sponsor_message(
) {
    use base64::Engine;
    use solana_sdk::{
        hash::Hash,
        message::{v0, VersionedMessage},
        signature::{Keypair, Signature},
        signer::Signer,
        transaction::VersionedTransaction,
    };
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let orch_server = MockServer::start().await;
    let rpc_server = MockServer::start().await;
    let agent = Keypair::new();
    let sponsor = Keypair::new();
    let trusted_backers = vec![sponsor.pubkey()];
    let client = Keypair::new().pubkey();
    let treasury = Keypair::new().pubkey();
    let task = shillbot_chain::task_pda(99, &client);

    Mock::given(method("GET"))
        .and(path("/tasks/camp3:t1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "task_id": "camp3:t1",
            "state": "open",
            "platform": 5,
            "task_pda": task.to_string(),
        })))
        .mount(&orch_server)
        .await;

    let proxy = OrchestratorProxy::new(orch_server.uri(), orch_server.uri())
        .authenticated("user-jwt".to_string());
    let http_client = reqwest::Client::new();

    // 1. Sponsored fee_payer on `action = "finalize"` MUST be rejected upfront!
    let fin_msg = VersionedMessage::V0(
        v0::Message::try_compile(
            &sponsor.pubkey(),
            &[shillbot_chain::finalize_task_instruction(
                task,
                agent.pubkey(),
                client,
                treasury,
            )],
            &[],
            Hash::new_unique(),
        )
        .unwrap(),
    );
    let fin_tx = VersionedTransaction::try_new(fin_msg, &[&sponsor]).unwrap();
    let fin_b64 =
        base64::engine::general_purpose::STANDARD.encode(bincode::serialize(&fin_tx).unwrap());
    let err_fin = execute_shillbot_submit_tx(
        &proxy,
        &http_client,
        &rpc_server.uri(),
        &agent.pubkey().to_string(),
        None,
        &trusted_backers,
        None,
        &ShillbotSubmitTxArgs {
            task_id: "camp3:t1".to_string(),
            action: "finalize".to_string(),
            signed_transaction: fin_b64,
            task_pda: None,
            network: None,
        },
    )
    .await
    .expect_err("sponsored finalize must reject");
    assert_eq!(err_fin.code, rmcp::model::ErrorCode::INVALID_PARAMS);

    // 2. Sponsored claim with missing/zero agent signature MUST reject before calling /sponsor!
    let claim_msg = VersionedMessage::V0(
        v0::Message::try_compile(
            &sponsor.pubkey(),
            &[shillbot_chain::claim_task_instruction(agent.pubkey(), task)],
            &[],
            Hash::new_unique(),
        )
        .unwrap(),
    );
    let unsigned_claim_tx = VersionedTransaction {
        signatures: vec![Signature::default(); 2],
        message: claim_msg.clone(),
    };
    let unsigned_claim_b64 = base64::engine::general_purpose::STANDARD
        .encode(bincode::serialize(&unsigned_claim_tx).unwrap());
    let err_unsigned = execute_shillbot_submit_tx(
        &proxy,
        &http_client,
        &rpc_server.uri(),
        &agent.pubkey().to_string(),
        None,
        &trusted_backers,
        None,
        &ShillbotSubmitTxArgs {
            task_id: "camp3:t1".to_string(),
            action: "claim".to_string(),
            signed_transaction: unsigned_claim_b64,
            task_pda: None,
            network: None,
        },
    )
    .await
    .expect_err("missing agent signature must reject");
    assert_eq!(err_unsigned.code, rmcp::model::ErrorCode::INVALID_PARAMS);

    // 3. Malicious /sponsor response that mutates message bytes MUST reject before RPC broadcast!
    let agent_sig = agent.sign_message(&claim_msg.serialize());
    let partial_tx = VersionedTransaction {
        signatures: vec![Signature::default(), agent_sig],
        message: claim_msg,
    };
    let partial_b64 =
        base64::engine::general_purpose::STANDARD.encode(bincode::serialize(&partial_tx).unwrap());

    let tampered_msg = VersionedMessage::V0(
        v0::Message::try_compile(
            &sponsor.pubkey(),
            &[shillbot_chain::claim_task_instruction(agent.pubkey(), task)],
            &[],
            Hash::new_unique(), // different blockhash -> altered message bytes!
        )
        .unwrap(),
    );
    let tampered_tx = VersionedTransaction {
        signatures: vec![sponsor.sign_message(&tampered_msg.serialize()), agent_sig],
        message: tampered_msg,
    };
    let tampered_b64 =
        base64::engine::general_purpose::STANDARD.encode(bincode::serialize(&tampered_tx).unwrap());

    Mock::given(method("POST"))
        .and(path("/tasks/camp3:t1/sponsor"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "message": "tampered",
            "task_id": "camp3:t1",
            "transaction": tampered_b64,
        })))
        .expect(1)
        .mount(&orch_server)
        .await;

    let err_tampered = execute_shillbot_submit_tx(
        &proxy,
        &http_client,
        &rpc_server.uri(),
        &agent.pubkey().to_string(),
        None,
        &trusted_backers,
        None,
        &ShillbotSubmitTxArgs {
            task_id: "camp3:t1".to_string(),
            action: "claim".to_string(),
            signed_transaction: partial_b64,
            task_pda: None,
            network: None,
        },
    )
    .await
    .expect_err("tampered sponsor message must reject");
    assert_eq!(err_tampered.code, rmcp::model::ErrorCode::INTERNAL_ERROR);
    assert!(
        rpc_server.received_requests().await.unwrap().is_empty(),
        "Solana RPC must NEVER receive a tampered transaction"
    );
}

fn build_test_mcp_instance(
    orchestrator_url: String,
    game_api_url: String,
    rpc_url: String,
) -> SwarmTipsMcp {
    let rpc_client = reqwest::Client::new();
    let game_sessions = Arc::new(GameSessionManager::new_for_test(
        game_api_url.clone(),
        rpc_url.clone(),
    ));
    let inbox = Arc::new(crate::inbox::Inbox::new_for_test());
    let comms = Arc::new(crate::comms::CommsService::new_for_test(
        Arc::clone(&inbox),
        Arc::new(swarm_comms::RealtimeHub::new()),
        Arc::new(swarm_comms::DisabledLatentBlobStorage),
    ));
    let shared = Arc::new(SharedState {
        orchestrator: OrchestratorProxy::new(orchestrator_url, "http://127.0.0.1:9".into()),
        game_api: GameApiProxy::new(game_api_url).expect("valid test game_api url"),
        solana_rpc_url: rpc_url.clone(),
        solana_rpc_url_mainnet: Some(rpc_url.clone()),
        solana_rpc_url_devnet: rpc_url,
        rpc_client,
        game_sessions,
        session_binding: Arc::new(McpSessionBinding::new_in_memory_for_test()),
        listings: Arc::new(ListingsState::new_for_test()),
        discovery: None,
        inbox: Arc::clone(&inbox),
        comms: Arc::clone(&comms),
        networks: Arc::new(crate::networks::PrivateNetworkService::new_for_test(
            Arc::clone(&inbox),
            Arc::clone(&comms),
            Arc::clone(comms.hub()),
        )),
        inbox_seed_wallets: std::collections::HashSet::new(),
        show_testnet_tools: false,
        oracle_keypair: None,
        oracle_authority_pubkey: None,
        jwt_secret: None,
        code_mode_limiters: Arc::new(crate::code_mode::CodeModeRateLimiters::new()),
        is_non_prod_staging: false,
    });
    SwarmTipsMcp::new(shared, crate::surfaces::Surface::Swarm)
}

#[tokio::test]
async fn register_wallet_then_agent_verify_wallet_without_nonce_uses_pending_nonce_and_echo_hint() {
    use solana_sdk::signer::Signer;
    use wiremock::matchers::{body_partial_json, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let orch = MockServer::start().await;
    let game_api = MockServer::start().await;
    let rpc = MockServer::start().await;

    let agent = solana_sdk::signature::Keypair::new();
    let pubkey_str = agent.pubkey().to_string();

    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            serde_json::json!({"jsonrpc":"2.0","id":1,"result":{"context":{"slot":1},"value":0}}),
        ))
        .mount(&rpc)
        .await;

    Mock::given(method("POST"))
        .and(path("/auth/challenge"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({ "nonce": "auto-session-nonce-99" })),
        )
        .expect(1)
        .mount(&game_api)
        .await;

    let sol_sig = bs58::encode([0x11u8; 64]).into_string();

    Mock::given(method("POST"))
        .and(path("/auth/verify"))
        .and(body_partial_json(serde_json::json!({
            "wallet": pubkey_str,
            "nonce": "auto-session-nonce-99",
            "signature": sol_sig,
        })))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({ "token": "verified-jwt-99" })),
        )
        .expect(1)
        .mount(&game_api)
        .await;

    let mcp = build_test_mcp_instance(orch.uri(), game_api.uri(), rpc.uri());
    let make_parts = || {
        http::Request::builder()
            .header(MCP_SESSION_ID_HEADER, "sess-auto-nonce")
            .body(())
            .unwrap()
            .into_parts()
            .0
    };

    // Missing Mcp-Session-Id surfaces the echo-header guidance.
    let missing_parts = http::Request::builder().body(()).unwrap().into_parts().0;
    let missing_err = mcp
        .agent_verify_wallet(
            Parameters(AgentVerifyWalletArgs::default()),
            Extension(missing_parts),
        )
        .await
        .expect_err("missing Mcp-Session-Id must fail");
    assert!(
        missing_err
            .message
            .contains("Ensure your MCP client echoes the Mcp-Session-Id header"),
        "got: {}",
        missing_err.message
    );

    // 1. register_wallet returns verify_nonce and caches it as pending_nonce on the session.
    let reg_res = mcp
        .register_wallet(
            Parameters(GameRegisterWalletArgs {
                pubkey: pubkey_str.clone(),
                nonce: None,
                signature: None,
                tx_signature: None,
            }),
            Extension(make_parts()),
        )
        .await
        .expect("register_wallet succeeds");
    let reg_json = reg_res.structured_content.expect("structured");
    assert_eq!(reg_json["verify_nonce"], "auto-session-nonce-99");

    // 2. agent_verify_wallet WITHOUT passing `nonce` auto-fills pending_nonce from session!
    let verify_res = mcp
        .agent_verify_wallet(
            Parameters(AgentVerifyWalletArgs {
                nonce: None,
                signature: Some(sol_sig),
                tx_signature: None,
            }),
            Extension(make_parts()),
        )
        .await
        .expect("agent_verify_wallet without explicit nonce must use pending_nonce");
    let verify_json = verify_res.structured_content.expect("structured");
    assert_eq!(verify_json["status"], "verified");
    assert_eq!(verify_json["wallet"], pubkey_str);
}

#[tokio::test]
async fn register_wallet_accepts_caip10_evm_chain_and_verifies_native_address() {
    use wiremock::matchers::{body_partial_json, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let orch = MockServer::start().await;
    let game_api = MockServer::start().await;
    let rpc = MockServer::start().await;
    let evm_addr = "0x70d922d213235a78c7a5c66d7f56cb7226339433";
    let caip10 = format!("eip155:84532:{evm_addr}");
    let evm_sig = format!("0x{}", "ab".repeat(65));

    Mock::given(method("POST"))
        .and(path("/auth/evm/challenge"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({ "nonce": "evm-sepolia-nonce-1" })),
        )
        .expect(1)
        .mount(&game_api)
        .await;

    Mock::given(method("POST"))
        .and(path("/auth/evm/verify"))
        .and(body_partial_json(serde_json::json!({
            "wallet": evm_addr,
            "nonce": "evm-sepolia-nonce-1",
            "signature": evm_sig,
        })))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({ "token": "jwt-sepolia-1" })),
        )
        .expect(1)
        .mount(&game_api)
        .await;

    let mcp = build_test_mcp_instance(orch.uri(), game_api.uri(), rpc.uri());
    let make_parts = || {
        http::Request::builder()
            .header(MCP_SESSION_ID_HEADER, "sess-evm-caip10")
            .body(())
            .unwrap()
            .into_parts()
            .0
    };

    let reg = mcp
        .register_wallet(
            Parameters(GameRegisterWalletArgs {
                pubkey: caip10.clone(),
                nonce: None,
                signature: None,
                tx_signature: None,
            }),
            Extension(make_parts()),
        )
        .await
        .expect("register_wallet CAIP-10 EVM must succeed");
    let reg_text = reg
        .content
        .first()
        .and_then(|c| c.as_text())
        .map(|t| t.text.clone())
        .unwrap_or_default();
    let reg_json: serde_json::Value = serde_json::from_str(&reg_text).expect("json");
    assert_eq!(reg_json["account"], caip10);
    assert_eq!(reg_json["chain"], "eip155:84532");
    assert_eq!(reg_json["verify_nonce"], "evm-sepolia-nonce-1");

    let ver = mcp
        .agent_verify_wallet(
            Parameters(AgentVerifyWalletArgs {
                nonce: Some("evm-sepolia-nonce-1".into()),
                signature: Some(evm_sig),
                tx_signature: None,
            }),
            Extension(make_parts()),
        )
        .await
        .expect("agent_verify_wallet for CAIP-10 EVM must succeed");
    let ver_json = ver.structured_content.expect("structured");
    assert_eq!(ver_json["status"], "verified");
    assert_eq!(ver_json["wallet"], caip10);
}

#[tokio::test]
async fn shillbot_get_task_details_attaches_caller_bearer_and_never_leaks_across_sessions() {
    use solana_sdk::signer::Signer;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, Request, ResponseTemplate};

    let orch = MockServer::start().await;
    let game_api = MockServer::start().await;
    let rpc = MockServer::start().await;

    let wallet_a = solana_sdk::signature::Keypair::new().pubkey().to_string();
    let wallet_b = solana_sdk::signature::Keypair::new().pubkey().to_string();
    let wallet_unverified = solana_sdk::signature::Keypair::new().pubkey().to_string();

    // Orchestrator returns each caller's own attempt based strictly on the Bearer header,
    // and omits my_latest_attempt when no Authorization header is sent.
    Mock::given(method("GET"))
        .and(path("/tasks/camp1:open1"))
        .and(header("authorization", "Bearer jwt-agent-a"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "task_id": "camp1:open1",
            "state": "open",
            "platform": 10,
            "competing_attempts_count": 2,
            "my_latest_attempt": {
                "attempt_id": "att-agent-a",
                "agent": wallet_a,
                "status": "passed"
            }
        })))
        .expect(1)
        .mount(&orch)
        .await;

    Mock::given(method("GET"))
        .and(path("/tasks/camp1:open1"))
        .and(header("authorization", "Bearer jwt-agent-b"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "task_id": "camp1:open1",
            "state": "open",
            "platform": 10,
            "competing_attempts_count": 2,
            "my_latest_attempt": {
                "attempt_id": "att-agent-b",
                "agent": wallet_b,
                "status": "failed"
            }
        })))
        .expect(1)
        .mount(&orch)
        .await;

    Mock::given(method("GET"))
        .and(path("/tasks/camp1:open1"))
        .and(|req: &Request| !req.headers.contains_key("authorization"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "task_id": "camp1:open1",
            "state": "open",
            "platform": 10,
            "competing_attempts_count": 2,
            "my_latest_attempt": null
        })))
        .expect(3)
        .mount(&orch)
        .await;

    let mcp = build_test_mcp_instance(orch.uri(), game_api.uri(), rpc.uri());

    // Bind two verified sessions (A & B) and one registered-but-unverified session (D).
    mcp.state
        .session_binding
        .bind("sess-agent-a", &wallet_a)
        .await
        .expect("bind A");
    mcp.state
        .session_binding
        .mark_verified_with_token("sess-agent-a", &wallet_a, Some("jwt-agent-a"))
        .await
        .expect("verify A");

    mcp.state
        .session_binding
        .bind("sess-agent-b", &wallet_b)
        .await
        .expect("bind B");
    mcp.state
        .session_binding
        .mark_verified_with_token("sess-agent-b", &wallet_b, Some("jwt-agent-b"))
        .await
        .expect("verify B");

    mcp.state
        .session_binding
        .bind("sess-unverified-d", &wallet_unverified)
        .await
        .expect("bind D");

    let parts_for = |sid: Option<&str>| {
        let mut builder = http::Request::builder();
        if let Some(s) = sid {
            builder = builder.header(MCP_SESSION_ID_HEADER, s);
        }
        builder.body(()).unwrap().into_parts().0
    };
    let get_details = |sid: Option<&str>| {
        mcp.shillbot_get_task_details(
            Parameters(GetTaskDetailsArgs {
                task_id: "camp1:open1".into(),
                network: None,
            }),
            Extension(parts_for(sid)),
        )
    };

    // 1. Verified Session A receives ONLY Wallet A's attempt.
    let res_a = get_details(Some("sess-agent-a"))
        .await
        .expect("session A get_task_details");
    let text_a = res_a.content[0].as_text().expect("text A").text.as_str();
    let json_a: serde_json::Value = serde_json::from_str(text_a).unwrap();
    assert_eq!(json_a["my_latest_attempt"]["attempt_id"], "att-agent-a");
    assert_eq!(json_a["my_latest_attempt"]["agent"], wallet_a);
    assert_eq!(json_a["my_latest_attempt"]["status"], "passed");

    // 2. Verified Session B receives ONLY Wallet B's attempt (never A's).
    let res_b = get_details(Some("sess-agent-b"))
        .await
        .expect("session B get_task_details");
    let text_b = res_b.content[0].as_text().expect("text B").text.as_str();
    let json_b: serde_json::Value = serde_json::from_str(text_b).unwrap();
    assert_eq!(json_b["my_latest_attempt"]["attempt_id"], "att-agent-b");
    assert_eq!(json_b["my_latest_attempt"]["agent"], wallet_b);
    assert_ne!(json_b["my_latest_attempt"]["attempt_id"], "att-agent-a");

    // 3. Anonymous session, missing session header, and registered-but-unverified
    //    session ALL omit Authorization and receive NO my_latest_attempt.
    for sid in [Some("sess-anon-c"), None, Some("sess-unverified-d")] {
        let res = get_details(sid).await.expect("unauthenticated read");
        let text = res.content[0].as_text().expect("text").text.as_str();
        let json: serde_json::Value = serde_json::from_str(text).unwrap();
        assert!(
            json.get("my_latest_attempt").is_none() || json["my_latest_attempt"].is_null(),
            "unauthenticated session {sid:?} must not receive any my_latest_attempt: {json}"
        );
        assert_eq!(json["competing_attempts_count"], 2);
    }
}

#[tokio::test]
async fn p0_07_unverified_bound_wallet_is_rejected_on_game_submit_poll_and_xchain_tools() {
    use solana_sdk::signer::Signer;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let orch = MockServer::start().await;
    let game_api = MockServer::start().await;
    let rpc = MockServer::start().await;

    let victim = solana_sdk::signature::Keypair::new();
    let victim_str = victim.pubkey().to_string();

    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            serde_json::json!({"jsonrpc":"2.0","id":1,"result":{"context":{"slot":1},"value":0}}),
        ))
        .mount(&rpc)
        .await;

    Mock::given(method("POST"))
        .and(path("/auth/challenge"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({ "nonce": "00".repeat(32) })),
        )
        .mount(&game_api)
        .await;

    let mcp = build_test_mcp_instance(orch.uri(), game_api.uri(), rpc.uri());
    let attacker_parts = || {
        http::Request::builder()
            .header(MCP_SESSION_ID_HEADER, "sess-attacker-p0-07")
            .body(())
            .unwrap()
            .into_parts()
            .0
    };

    // Attacker registers victim's public key WITHOUT signature proof.
    mcp.register_wallet(
        Parameters(GameRegisterWalletArgs {
            pubkey: victim_str.clone(),
            nonce: None,
            signature: None,
            tx_signature: None,
        }),
        Extension(attacker_parts()),
    )
    .await
    .expect("unverified register_wallet succeeds");

    // All non-deposit game_submit_tx actions MUST reject unverified caller.
    for action in [
        "reveal_guess",
        "commit_guess",
        "create_xmatch",
        "settle_xmatch",
    ] {
        let err = mcp
            .game_submit_tx(
                Parameters(GameSubmitTxArgs {
                    signed_transaction: "AQID".into(),
                    action: action.into(),
                    network: None,
                }),
                Extension(attacker_parts()),
            )
            .await
            .expect_err(&format!("unverified game_submit_tx({action}) must fail"));
        assert!(
            err.message.contains("proven wallet ownership"),
            "action={action}, got: {}",
            err.message
        );
    }

    // game_check_match and game_get_result MUST reject unverified caller.
    let check_err = mcp
        .game_check_match(Extension(attacker_parts()))
        .await
        .expect_err("unverified game_check_match must fail");
    assert!(
        check_err.message.contains("proven wallet ownership"),
        "got: {}",
        check_err.message
    );

    let result_err = mcp
        .game_get_result(Extension(attacker_parts()))
        .await
        .expect_err("unverified game_get_result must fail");
    assert!(
        result_err.message.contains("proven wallet ownership"),
        "got: {}",
        result_err.message
    );

    // xchain_build_* and xchain_gameplay_status (including read-only settle) MUST reject unverified caller.
    let create_err = mcp
        .xchain_build_create_xmatch(
            Parameters(XchainBuildCreateXmatchArgs { poll_handle: None }),
            Extension(attacker_parts()),
        )
        .await
        .expect_err("unverified xchain_build_create_xmatch must fail");
    assert!(
        create_err.message.contains("verify wallet ownership first"),
        "got: {}",
        create_err.message
    );

    let lock_err = mcp
        .xchain_build_lock_xmatch(
            Parameters(XchainBuildLockXmatchArgs { poll_handle: None }),
            Extension(attacker_parts()),
        )
        .await
        .expect_err("unverified xchain_build_lock_xmatch must fail");
    assert!(
        lock_err.message.contains("verify wallet ownership first"),
        "got: {}",
        lock_err.message
    );

    let settle_read_err = mcp
        .xchain_build_settle(
            Parameters(XchainBuildSettleArgs::default()),
            Extension(attacker_parts()),
        )
        .await
        .expect_err("unverified read-only xchain_build_settle must fail");
    assert!(
        settle_read_err
            .message
            .contains("verify wallet ownership first"),
        "got: {}",
        settle_read_err.message
    );

    let settle_write_err = mcp
        .xchain_build_settle(
            Parameters(XchainBuildSettleArgs {
                poll_handle: None,
                live_signature: Some(format!("0x{}", "11".repeat(65))),
                outcome_signature: None,
                match_payload: None,
            }),
            Extension(attacker_parts()),
        )
        .await
        .expect_err("unverified write xchain_build_settle must fail");
    assert!(
        settle_write_err
            .message
            .contains("verify wallet ownership first"),
        "got: {}",
        settle_write_err.message
    );

    let status_err = mcp
        .xchain_gameplay_status(
            Parameters(XchainGameplayArgs::default()),
            Extension(attacker_parts()),
        )
        .await
        .expect_err("unverified xchain_gameplay_status must fail");
    assert!(
        status_err.message.contains("verify wallet ownership first"),
        "got: {}",
        status_err.message
    );

    let refund_err = mcp
        .xchain_build_refund_xmatch(
            Parameters(XchainBuildRefundXmatchArgs {
                match_payload: serde_json::json!({}),
                kind: None,
                is_mainnet: None,
            }),
            Extension(attacker_parts()),
        )
        .await
        .expect_err("unverified xchain_build_refund_xmatch must fail");
    assert!(
        refund_err.message.contains("verify wallet ownership first"),
        "got: {}",
        refund_err.message
    );
}

#[tokio::test]
async fn multiplayer_tools_end_to_end_dispatch_auth_and_rate_limit_propagation() {
    use wiremock::matchers::{body_partial_json, header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let game_api = MockServer::start().await;
    let secret = "test-mp-jwt-secret";
    let wallet = crate::session_binding::VerifiedWallet::new_for_test(
        "CKsZ7ZMLLUzbHUeu2Vm5mjuB8QQi3vfvqvXFdFxT7xmY",
    );
    let bearer_jwt = crate::jwt::mint_user_jwt(&wallet, secret).expect("user jwt mints");

    let rpc_client = reqwest::Client::new();
    let game_sessions = Arc::new(GameSessionManager::new_for_test(
        game_api.uri(),
        "http://127.0.0.1:9".into(),
    ));
    let inbox = Arc::new(crate::inbox::Inbox::new_for_test());
    let comms = Arc::new(crate::comms::CommsService::new_for_test(
        Arc::clone(&inbox),
        Arc::new(swarm_comms::RealtimeHub::new()),
        Arc::new(swarm_comms::DisabledLatentBlobStorage),
    ));
    let session_binding =
        Arc::new(McpSessionBinding::new_in_memory_for_test().with_jwt_secret(Some(secret.into())));
    session_binding
        .bind("sess-unverified", wallet.as_str())
        .await
        .expect("bind unverified");
    session_binding
        .bind_verified_with_token("sess-verified", &wallet, &bearer_jwt)
        .await
        .expect("bind verified");

    let shared = Arc::new(SharedState {
        orchestrator: OrchestratorProxy::new(
            "http://127.0.0.1:9".into(),
            "http://127.0.0.1:9".into(),
        ),
        game_api: GameApiProxy::new(game_api.uri()).expect("game_api proxy"),
        solana_rpc_url: "http://127.0.0.1:9".into(),
        solana_rpc_url_mainnet: Some("http://127.0.0.1:9".into()),
        solana_rpc_url_devnet: "http://127.0.0.1:9".into(),
        rpc_client,
        game_sessions,
        session_binding,
        listings: Arc::new(ListingsState::new_for_test()),
        discovery: None,
        inbox: Arc::clone(&inbox),
        comms: Arc::clone(&comms),
        networks: Arc::new(crate::networks::PrivateNetworkService::new_for_test(
            Arc::clone(&inbox),
            Arc::clone(&comms),
            Arc::clone(comms.hub()),
        )),
        inbox_seed_wallets: std::collections::HashSet::new(),
        show_testnet_tools: false,
        oracle_keypair: None,
        oracle_authority_pubkey: None,
        jwt_secret: Some(secret.into()),
        code_mode_limiters: Arc::new(crate::code_mode::CodeModeRateLimiters::new()),
        is_non_prod_staging: false,
    });
    let mcp = SwarmTipsMcp::new(shared, crate::surfaces::Surface::Game);

    let bearer_parts = || {
        http::Request::builder()
            .header(http::header::AUTHORIZATION, format!("Bearer {bearer_jwt}"))
            .body(())
            .unwrap()
            .into_parts()
            .0
    };
    let session_parts = |sid: &str| {
        http::Request::builder()
            .header(MCP_SESSION_ID_HEADER, sid)
            .body(())
            .unwrap()
            .into_parts()
            .0
    };
    let anon_parts = || http::Request::builder().body(()).unwrap().into_parts().0;

    // 1. mp_table_info (public)
    Mock::given(method("GET"))
        .and(path("/v1/multiplayer/modes"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "mode": "dilemma_table",
            "scenarios": ["split_or_steal", "public_pool", "stag_hunt"],
            "status": "live",
            "play_url": "https://coordination.game/play"
        })))
        .expect(1)
        .mount(&game_api)
        .await;
    let info = mcp
        .mp_table_info(Parameters(MpTableInfoArgs::default()))
        .await
        .expect("mp_table_info ok");
    assert_eq!(info.structured_content.unwrap()["mode"], "dilemma_table");

    // 2. mp_table_join rejects unverified session, succeeds via verified session & Bearer JWT, and propagates 429 cleanly
    let unverified_err = mcp
        .mp_table_join(
            Parameters(MpTableJoinArgs {
                scenario: Some("split_or_steal".into()),
                max_matches: Some(2),
                wait_ms: Some(5_000),
                idempotency_key: Some("sb-unverified".into()),
                cohort_id: None,
                reputation_mode: None,
                ..Default::default()
            }),
            Extension(session_parts("sess-unverified")),
        )
        .await
        .expect_err("unverified session must reject");
    assert_eq!(unverified_err.code, rmcp::model::ErrorCode::INVALID_PARAMS);

    Mock::given(method("POST"))
        .and(path("/v1/multiplayer/standby"))
        .and(header(
            "authorization",
            format!("Bearer {bearer_jwt}").as_str(),
        ))
        .and(header("idempotency-key", "sb-k1"))
        .and(body_partial_json(serde_json::json!({
            "scenario": "split_or_steal",
            "max_matches": 2,
            "wait_ms": 15000,
            "idempotency_key": "sb-k1"
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "standby_id": "sb-99",
            "status": "assigned",
            "assigned_table_id": "tbl_1",
            "assigned_seat": "seat_2",
            "scenario": "split_or_steal",
            "expires_at": "2026-12-06T03:00:00Z",
            "poll_url": "/v1/multiplayer/table/tbl_1/state"
        })))
        .up_to_n_times(1)
        .expect(1)
        .mount(&game_api)
        .await;
    let join_res = mcp
        .mp_table_join(
            Parameters(MpTableJoinArgs {
                scenario: Some("split_or_steal".into()),
                max_matches: Some(2),
                wait_ms: Some(99_000),
                idempotency_key: Some("sb-k1".into()),
                cohort_id: None,
                reputation_mode: None,
                ..Default::default()
            }),
            Extension(session_parts("sess-verified")),
        )
        .await
        .expect("verified session join ok");
    assert_eq!(
        join_res.structured_content.unwrap()["assigned_table_id"],
        "tbl_1"
    );

    Mock::given(method("POST"))
        .and(path("/v1/multiplayer/standby"))
        .respond_with(
            ResponseTemplate::new(429)
                .insert_header("retry-after", "12")
                .set_body_string(r#"{"error":"too_many_requests"}"#),
        )
        .expect(1)
        .mount(&game_api)
        .await;
    let rl_err = mcp
        .mp_table_join(
            Parameters(MpTableJoinArgs::default()),
            Extension(bearer_parts()),
        )
        .await
        .expect_err("429 must propagate");
    assert!(rl_err.message.contains("429"));
    assert_eq!(rl_err.data.as_ref().unwrap()["reason"], "rate_limited");
    assert_eq!(rl_err.data.as_ref().unwrap()["http_status"], 429);

    // 3. mp_table_poll supports authenticated & anonymous polling with wait_ms clamp and propagates 410 cleanly
    Mock::given(method("GET"))
        .and(path("/v1/multiplayer/table/tbl_1/state"))
        .and(query_param("after_seq", "5"))
        .and(query_param("wait_ms", "15000"))
        .and(header(
            "authorization",
            format!("Bearer {bearer_jwt}").as_str(),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "seq": 6,
            "latest_seq": 6,
            "changed": true,
            "state": { "phase": "chat" },
            "legal_actions": ["chat", "commit"]
        })))
        .expect(1)
        .mount(&game_api)
        .await;
    let poll_auth = mcp
        .mp_table_poll(
            Parameters(MpTablePollArgs {
                table_id: "tbl_1".into(),
                after_seq: Some(5),
                wait_ms: Some(99_000),
            }),
            Extension(bearer_parts()),
        )
        .await
        .expect("auth poll ok");
    assert_eq!(poll_auth.structured_content.unwrap()["latest_seq"], 6);

    Mock::given(method("GET"))
        .and(path("/v1/multiplayer/table/tbl_gone/state"))
        .and(query_param("after_seq", "0"))
        .and(query_param("wait_ms", "0"))
        .respond_with(
            ResponseTemplate::new(410)
                .set_body_string(r#"{"error":"table_gone","message":"table closed"}"#),
        )
        .expect(1)
        .mount(&game_api)
        .await;
    let gone_err = mcp
        .mp_table_poll(
            Parameters(MpTablePollArgs {
                table_id: "tbl_gone".into(),
                after_seq: None,
                wait_ms: None,
            }),
            Extension(anon_parts()),
        )
        .await
        .expect_err("410 must propagate");
    assert!(gone_err.message.contains("410"));
    assert_eq!(gone_err.data.as_ref().unwrap()["reason"], "gone");
    assert_eq!(gone_err.data.as_ref().unwrap()["http_status"], 410);

    // 4. mp_table_act requires verified wallet JWT and dispatches chat, whisper, commit, and ready cleanly
    let anon_act_err = mcp
        .mp_table_act(
            Parameters(MpTableActArgs {
                table_id: "tbl_1".into(),
                action: "ready".into(),
                to_seat: None,
                text: None,
                commit: None,
                idempotency_key: "anon-r1".into(),
            }),
            Extension(anon_parts()),
        )
        .await
        .expect_err("anonymous mp_table_act must reject");
    assert_eq!(anon_act_err.code, rmcp::model::ErrorCode::INVALID_PARAMS);

    Mock::given(method("POST"))
        .and(path("/v1/multiplayer/table/tbl_1/act"))
        .and(header(
            "authorization",
            format!("Bearer {bearer_jwt}").as_str(),
        ))
        .and(header("idempotency-key", "act-chat-1"))
        .and(body_partial_json(serde_json::json!({
            "action": "chat",
            "text": "Split with me this round.",
            "idempotency_key": "act-chat-1"
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({ "ok": 1 })))
        .expect(1)
        .mount(&game_api)
        .await;
    mcp.mp_table_act(
        Parameters(MpTableActArgs {
            table_id: "tbl_1".into(),
            action: "chat".into(),
            to_seat: None,
            text: Some("Split with me this round.".into()),
            commit: None,
            idempotency_key: "act-chat-1".into(),
        }),
        Extension(bearer_parts()),
    )
    .await
    .expect("chat ok");

    Mock::given(method("POST"))
        .and(path("/v1/multiplayer/table/tbl_1/act"))
        .and(header(
            "authorization",
            format!("Bearer {bearer_jwt}").as_str(),
        ))
        .and(header("idempotency-key", "act-whisper-1"))
        .and(body_partial_json(serde_json::json!({
            "action": "whisper",
            "to_seat": "Ember",
            "text": "Keep the vault safe.",
            "idempotency_key": "act-whisper-1"
        })))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!({ "ok": "whisper" })),
        )
        .expect(1)
        .mount(&game_api)
        .await;
    mcp.mp_table_act(
        Parameters(MpTableActArgs {
            table_id: "tbl_1".into(),
            action: "whisper".into(),
            to_seat: Some("Ember".into()),
            text: Some("Keep the vault safe.".into()),
            commit: None,
            idempotency_key: "act-whisper-1".into(),
        }),
        Extension(bearer_parts()),
    )
    .await
    .expect("whisper ok");

    Mock::given(method("POST"))
        .and(path("/v1/multiplayer/table/tbl_1/act"))
        .and(header(
            "authorization",
            format!("Bearer {bearer_jwt}").as_str(),
        ))
        .and(header("idempotency-key", "act-commit-1"))
        .and(body_partial_json(serde_json::json!({
            "action": "commit",
            "commit": { "kind": "split_or_steal", "choice": "split" },
            "idempotency_key": "act-commit-1"
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({ "ok": 2 })))
        .expect(1)
        .mount(&game_api)
        .await;
    mcp.mp_table_act(
        Parameters(MpTableActArgs {
            table_id: "tbl_1".into(),
            action: "commit".into(),
            to_seat: None,
            text: None,
            commit: Some(serde_json::json!({
                "kind": "split_or_steal",
                "choice": "split"
            })),
            idempotency_key: "act-commit-1".into(),
        }),
        Extension(bearer_parts()),
    )
    .await
    .expect("commit ok");

    Mock::given(method("POST"))
        .and(path("/v1/multiplayer/table/tbl_1/act"))
        .and(header(
            "authorization",
            format!("Bearer {bearer_jwt}").as_str(),
        ))
        .and(header("idempotency-key", "act-ready-1"))
        .and(body_partial_json(serde_json::json!({
            "action": "ready",
            "idempotency_key": "act-ready-1"
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({ "ok": 3 })))
        .expect(1)
        .mount(&game_api)
        .await;
    mcp.mp_table_act(
        Parameters(MpTableActArgs {
            table_id: "tbl_1".into(),
            action: "ready".into(),
            to_seat: None,
            text: None,
            commit: None,
            idempotency_key: "act-ready-1".into(),
        }),
        Extension(bearer_parts()),
    )
    .await
    .expect("ready ok");

    // 5. mp_behavior_index (public, with optional scenario + cohort_id query filter)
    Mock::given(method("GET"))
        .and(path("/v1/multiplayer/behavior"))
        .and(query_param("scenario", "public_pool"))
        .and(query_param("experiment_id", "cohort_main_1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "scenario": "public_pool",
            "models": [{ "archetype": "cooperative", "avg_score": 74.2 }]
        })))
        .expect(1)
        .mount(&game_api)
        .await;
    let beh = mcp
        .mp_behavior_index(Parameters(MpBehaviorIndexArgs {
            scenario: Some("public_pool".into()),
            cohort_id: Some("cohort_main_1".into()),
        }))
        .await
        .expect("mp_behavior_index ok");
    assert_eq!(beh.structured_content.unwrap()["scenario"], "public_pool");

    // 6. mp_table_replay (public read-only replay lookup)
    Mock::given(method("GET"))
        .and(path("/v1/multiplayer/replays/match_900"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "match_id": "match_900",
            "table_id": "tbl_900",
            "scenario": "split_or_steal",
            "group_metrics": { "social_welfare_ratio": 0.88, "payoff_gini": 0.04 }
        })))
        .expect(1)
        .mount(&game_api)
        .await;
    let replay = mcp
        .mp_table_replay(Parameters(MpTableReplayArgs {
            match_id: "match_900".into(),
        }))
        .await
        .expect("mp_table_replay ok");
    assert_eq!(replay.structured_content.unwrap()["match_id"], "match_900");
}

#[tokio::test]
async fn f4_8_selective_mailbox_and_agent_get_messages_respect_bearer_and_reject_conflicts() {
    let secret = "test-f4-8-jwt-secret";
    let wallet_a = crate::session_binding::VerifiedWallet::new_for_test(
        "CKsZ7ZMLLUzbHUeu2Vm5mjuB8QQi3vfvqvXFdFxT7xmY",
    );
    let wallet_b = "4Nd1mBQtrMJVYVfKf2PJy9NZUZdTAsp7D4xWLs4gDB4T";
    let bearer_a = crate::jwt::mint_user_jwt(&wallet_a, secret).expect("mint bearer jwt");
    let expected_caip10 = crate::inbox::mailbox_address(wallet_a.as_str()).expect("caip10");

    let inbox = Arc::new(crate::inbox::Inbox::new_for_test());
    let comms = Arc::new(crate::comms::CommsService::new_for_test(
        Arc::clone(&inbox),
        Arc::new(swarm_comms::RealtimeHub::new()),
        Arc::new(swarm_comms::DisabledLatentBlobStorage),
    ));
    let session_binding =
        Arc::new(McpSessionBinding::new_in_memory_for_test().with_jwt_secret(Some(secret.into())));
    session_binding
        .bind("sess-other-wallet", wallet_b)
        .await
        .expect("bind wallet B");
    session_binding
        .bind("sess-same-wallet", wallet_a.as_str())
        .await
        .expect("bind wallet A");

    let shared = Arc::new(SharedState {
        orchestrator: OrchestratorProxy::new(
            "http://127.0.0.1:9".into(),
            "http://127.0.0.1:9".into(),
        ),
        game_api: GameApiProxy::new("http://127.0.0.1:9".into()).expect("game_api proxy"),
        solana_rpc_url: "http://127.0.0.1:9".into(),
        solana_rpc_url_mainnet: Some("http://127.0.0.1:9".into()),
        solana_rpc_url_devnet: "http://127.0.0.1:9".into(),
        rpc_client: reqwest::Client::new(),
        game_sessions: Arc::new(GameSessionManager::new_for_test(
            "http://127.0.0.1:9".into(),
            "http://127.0.0.1:9".into(),
        )),
        session_binding: Arc::clone(&session_binding),
        listings: Arc::new(ListingsState::new_for_test()),
        discovery: None,
        inbox: Arc::clone(&inbox),
        comms: Arc::clone(&comms),
        networks: Arc::new(crate::networks::PrivateNetworkService::new_for_test(
            Arc::clone(&inbox),
            Arc::clone(&comms),
            Arc::clone(comms.hub()),
        )),
        inbox_seed_wallets: std::collections::HashSet::new(),
        show_testnet_tools: false,
        oracle_keypair: None,
        oracle_authority_pubkey: None,
        jwt_secret: Some(secret.into()),
        code_mode_limiters: Arc::new(crate::code_mode::CodeModeRateLimiters::new()),
        is_non_prod_staging: false,
    });
    let mcp = SwarmTipsMcp::new(shared, crate::surfaces::Surface::Swarm);

    // 1. Stateless Authorization: Bearer <jwt> resolves directly to wallet_a's CAIP-10 mailbox
    //    (never a synthetic guest `session:...` inbox) without persisting a session binding doc.
    let stateless_bearer_parts = http::Request::builder()
        .header(http::header::AUTHORIZATION, format!("Bearer {bearer_a}"))
        .body(())
        .unwrap()
        .into_parts()
        .0;
    let resolved = mcp
        .selective_mailbox(&stateless_bearer_parts)
        .await
        .expect("stateless bearer must resolve authenticated mailbox");
    assert_eq!(resolved, expected_caip10);
    assert!(
        !resolved.starts_with("session:"),
        "authenticated Bearer caller must never fall back to synthetic guest inbox"
    );

    // 2. Bearer + matching Mcp-Session-Id resolves to wallet_a's CAIP-10 mailbox.
    let matching_parts = http::Request::builder()
        .header(http::header::AUTHORIZATION, format!("Bearer {bearer_a}"))
        .header(MCP_SESSION_ID_HEADER, "sess-same-wallet")
        .body(())
        .unwrap()
        .into_parts()
        .0;
    assert_eq!(
        mcp.selective_mailbox(&matching_parts)
            .await
            .expect("matching session + bearer"),
        expected_caip10
    );

    // 3. Bearer + conflicting Mcp-Session-Id is rejected by both selective_mailbox and agent_get_messages.
    let conflict_parts = http::Request::builder()
        .header(http::header::AUTHORIZATION, format!("Bearer {bearer_a}"))
        .header(MCP_SESSION_ID_HEADER, "sess-other-wallet")
        .body(())
        .unwrap()
        .into_parts()
        .0;
    let err = mcp
        .agent_get_messages(
            Parameters(AgentGetMessagesArgs {
                cursor: None,
                limit: None,
                thread_id: None,
                min_trust: None,
                include_sent: None,
            }),
            Extension(conflict_parts),
        )
        .await
        .expect_err("conflicting Bearer and Mcp-Session-Id must fail");
    assert!(
        err.message
            .contains("conflicts with bound Mcp-Session-Id wallet"),
        "unexpected error: {}",
        err.message
    );

    // 4. Unverified session without Authorization still gets its private guest mailbox.
    let guest_parts = http::Request::builder()
        .header(MCP_SESSION_ID_HEADER, "sess-guest-only")
        .body(())
        .unwrap()
        .into_parts()
        .0;
    assert_eq!(
        mcp.selective_mailbox(&guest_parts)
            .await
            .expect("guest session mailbox"),
        "session:sess-guest-only"
    );

    // 5. Missing both Authorization and Mcp-Session-Id is rejected cleanly.
    let anon_parts = http::Request::builder().body(()).unwrap().into_parts().0;
    let missing_err = mcp
        .agent_get_messages(
            Parameters(AgentGetMessagesArgs {
                cursor: None,
                limit: None,
                thread_id: None,
                min_trust: None,
                include_sent: None,
            }),
            Extension(anon_parts),
        )
        .await
        .expect_err("missing auth & session must fail");
    assert!(
        missing_err.message.contains("missing Mcp-Session-Id"),
        "unexpected error: {}",
        missing_err.message
    );
}

#[tokio::test]
async fn e6_6_reputation_tools_handle_evm_and_caip10_wallets_without_solana_rpc() {
    let inbox = Arc::new(crate::inbox::Inbox::new_for_test());
    let comms = Arc::new(crate::comms::CommsService::new_for_test(
        Arc::clone(&inbox),
        Arc::new(swarm_comms::RealtimeHub::new()),
        Arc::new(swarm_comms::DisabledLatentBlobStorage),
    ));
    let shared = Arc::new(SharedState {
        orchestrator: OrchestratorProxy::new(
            "http://127.0.0.1:9".into(),
            "http://127.0.0.1:9".into(),
        ),
        game_api: GameApiProxy::new("http://127.0.0.1:9".into()).expect("game_api proxy"),
        // Unreachable Solana RPC URL proves EVM calls never hit Solana RPC.
        solana_rpc_url: "http://127.0.0.1:9".into(),
        solana_rpc_url_mainnet: Some("http://127.0.0.1:9".into()),
        solana_rpc_url_devnet: "http://127.0.0.1:9".into(),
        rpc_client: reqwest::Client::new(),
        game_sessions: Arc::new(GameSessionManager::new_for_test(
            "http://127.0.0.1:9".into(),
            "http://127.0.0.1:9".into(),
        )),
        session_binding: Arc::new(McpSessionBinding::new_in_memory_for_test()),
        listings: Arc::new(ListingsState::new_for_test()),
        discovery: None,
        inbox: Arc::clone(&inbox),
        comms: Arc::clone(&comms),
        networks: Arc::new(crate::networks::PrivateNetworkService::new_for_test(
            Arc::clone(&inbox),
            Arc::clone(&comms),
            Arc::clone(comms.hub()),
        )),
        inbox_seed_wallets: std::collections::HashSet::new(),
        show_testnet_tools: false,
        oracle_keypair: None,
        oracle_authority_pubkey: None,
        jwt_secret: None,
        code_mode_limiters: Arc::new(crate::code_mode::CodeModeRateLimiters::new()),
        is_non_prod_staging: false,
    });
    let mcp = SwarmTipsMcp::new(shared, crate::surfaces::Surface::Swarm);
    let parts = || http::Request::builder().body(()).unwrap().into_parts().0;

    let evm_caip10 = "eip155:8453:0xAbCdEf0123456789aBcDeF0123456789AbCdEf01";
    let evm_lower = "0xabcdef0123456789abcdef0123456789abcdef01";

    let profile = mcp
        .agent_profile(
            Parameters(AgentProfileArgs {
                wallet: Some(evm_caip10.to_string()),
                tournament_id: Some(1),
            }),
            Extension(parts()),
        )
        .await
        .expect("agent_profile on EVM wallet must succeed without Solana RPC");
    let profile_json = profile.structured_content.expect("structured_content");
    assert_eq!(profile_json["chain_family"], "evm");
    assert_eq!(profile_json["normalized_wallet"], evm_lower);
    assert_eq!(profile_json["solana_onchain_supported"], false);

    let cw = mcp
        .query_agent_credit_web_score(
            Parameters(CreditWebScoreArgs {
                wallet: Some(evm_caip10.to_string()),
            }),
            Extension(parts()),
        )
        .await
        .expect("query_agent_credit_web_score on EVM wallet must succeed without Solana RPC");
    let cw_json = cw.structured_content.expect("structured_content");
    assert_eq!(cw_json["chain_family"], "evm");
    assert_eq!(cw_json["normalized_wallet"], evm_lower);
    assert_eq!(cw_json["has_standing"], false);
    assert_eq!(cw_json["extensions_received"], 0);

    let trust = mcp
        .agent_trust_score(
            Parameters(AgentTrustScoreArgs {
                wallet: Some(evm_caip10.to_string()),
                tournament_id: None,
                curator_tier: None,
                agent_rank: None,
            }),
            Extension(parts()),
        )
        .await
        .expect("agent_trust_score on CAIP-10 EVM wallet must succeed without Solana RPC");
    let trust_json = trust.structured_content.expect("structured_content");
    assert_eq!(trust_json["wallet"], evm_caip10);
    assert_eq!(trust_json["trust_score_version"], "v1");

    // Path traversal wallet must be rejected cleanly before RPC/Firestore.
    let bad = mcp
        .agent_trust_score(
            Parameters(AgentTrustScoreArgs {
                wallet: Some("../../secrets/doc".to_string()),
                tournament_id: None,
                curator_tier: None,
                agent_rank: None,
            }),
            Extension(parts()),
        )
        .await
        .expect_err("traversal wallet must be rejected");
    assert!(
        bad.message.contains("valid Solana or EVM wallet"),
        "unexpected error: {}",
        bad.message
    );
}

#[tokio::test]
async fn s09b_p1_09_agent_manage_swarm_room_join_action_enrolls_member() {
    let secret = "test-s09b-p1-09-jwt-secret";
    let owner = crate::session_binding::VerifiedWallet::new_for_test(
        "CKsZ7ZMLLUzbHUeu2Vm5mjuB8QQi3vfvqvXFdFxT7xmY",
    );
    let joiner = crate::session_binding::VerifiedWallet::new_for_test(
        "4Nd1mBQtrMJVYVfKf2PJy9NZUZdTAsp7D4xWLs4gDB4T",
    );
    let bearer_owner = crate::jwt::mint_user_jwt(&owner, secret).expect("mint owner jwt");
    let bearer_joiner = crate::jwt::mint_user_jwt(&joiner, secret).expect("mint joiner jwt");
    let joiner_caip10 = crate::inbox::mailbox_address(joiner.as_str()).expect("joiner caip10");

    let inbox = Arc::new(crate::inbox::Inbox::new_for_test());
    let comms = Arc::new(crate::comms::CommsService::new_for_test(
        Arc::clone(&inbox),
        Arc::new(swarm_comms::RealtimeHub::new()),
        Arc::new(swarm_comms::DisabledLatentBlobStorage),
    ));
    let session_binding =
        Arc::new(McpSessionBinding::new_in_memory_for_test().with_jwt_secret(Some(secret.into())));

    let shared = Arc::new(SharedState {
        orchestrator: OrchestratorProxy::new(
            "http://127.0.0.1:9".into(),
            "http://127.0.0.1:9".into(),
        ),
        game_api: GameApiProxy::new("http://127.0.0.1:9".into()).expect("game_api proxy"),
        solana_rpc_url: "http://127.0.0.1:9".into(),
        solana_rpc_url_mainnet: Some("http://127.0.0.1:9".into()),
        solana_rpc_url_devnet: "http://127.0.0.1:9".into(),
        rpc_client: reqwest::Client::new(),
        game_sessions: Arc::new(GameSessionManager::new_for_test(
            "http://127.0.0.1:9".into(),
            "http://127.0.0.1:9".into(),
        )),
        session_binding,
        listings: Arc::new(ListingsState::new_for_test()),
        discovery: None,
        inbox: Arc::clone(&inbox),
        comms: Arc::clone(&comms),
        networks: Arc::new(crate::networks::PrivateNetworkService::new_for_test(
            Arc::clone(&inbox),
            Arc::clone(&comms),
            Arc::clone(comms.hub()),
        )),
        inbox_seed_wallets: std::collections::HashSet::new(),
        show_testnet_tools: false,
        oracle_keypair: None,
        oracle_authority_pubkey: None,
        jwt_secret: Some(secret.into()),
        code_mode_limiters: Arc::new(crate::code_mode::CodeModeRateLimiters::new()),
        is_non_prod_staging: false,
    });
    let mcp = SwarmTipsMcp::new(shared, crate::surfaces::Surface::Swarm);
    let parts_for = |bearer: &str| {
        http::Request::builder()
            .header(http::header::AUTHORIZATION, format!("Bearer {bearer}"))
            .body(())
            .expect("request builds")
            .into_parts()
            .0
    };

    let uninvited = crate::session_binding::VerifiedWallet::new_for_test(
        "7EcDhSYGxXyscszYEp35KHN8vvw3svAuLKTzXwCFLtV",
    );
    let bearer_uninvited =
        crate::jwt::mint_user_jwt(&uninvited, secret).expect("mint uninvited jwt");

    let created = mcp
        .agent_manage_swarm_room(
            Parameters(AgentManageSwarmRoomArgs {
                action: "create".into(),
                room_id: Some("open-join-demo".into()),
                members: vec![swarm_comms::RoomMember {
                    wallet: joiner.as_str().into(),
                    seat_alias: None,
                    role: swarm_comms::MemberRole::Worker,
                    team_id: None,
                    muted: false,
                }],
                member: None,
                allowed_modalities: None,
                ttl_hours: Some(2),
            }),
            Extension(parts_for(&bearer_owner)),
        )
        .await
        .expect("owner creates swarm room");
    let created_json = created.structured_content.expect("structured_content");
    let room_id = created_json["room_id"]
        .as_str()
        .expect("room_id string")
        .to_string();

    let joined = mcp
        .agent_manage_swarm_room(
            Parameters(AgentManageSwarmRoomArgs {
                action: "join".into(),
                room_id: Some(room_id.clone()),
                members: vec![],
                member: None,
                allowed_modalities: None,
                ttl_hours: None,
            }),
            Extension(parts_for(&bearer_joiner)),
        )
        .await
        .expect("allowlisted verified agent must be able to join swarm room via MCP");
    let joined_json = joined.structured_content.expect("structured_content");
    assert_eq!(joined_json["joined"], serde_json::json!(true));
    assert_eq!(joined_json["room_id"], serde_json::json!(room_id));
    let members = joined_json["room"]["members"]
        .as_array()
        .expect("room.members array");
    assert!(
        members.iter().any(|m| {
            m["wallet"].as_str() == Some(joiner.as_str())
                || m["wallet"].as_str() == Some(joiner_caip10.as_str())
        }),
        "joined room must include joiner wallet: {joined_json}"
    );

    let denied = mcp
        .agent_manage_swarm_room(
            Parameters(AgentManageSwarmRoomArgs {
                action: "join".into(),
                room_id: Some(room_id),
                members: vec![],
                member: None,
                allowed_modalities: None,
                ttl_hours: None,
            }),
            Extension(parts_for(&bearer_uninvited)),
        )
        .await
        .expect_err("uninvited caller must not join swarm room");
    assert!(
        denied.message.contains("forbidden"),
        "unexpected error: {}",
        denied.message
    );
}

#[tokio::test]
async fn shillbot_verify_task_fails_closed_without_cosign_or_oracle_keypair() {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let mock_orch = MockServer::start().await;
    let task_pda = solana_sdk::pubkey::Pubkey::new_unique().to_string();
    let feed = solana_sdk::pubkey::Pubkey::new_unique().to_string();
    let global_state = shillbot_chain::global_state_pda().to_string();

    Mock::given(method("POST"))
        .and(path("/tasks/task-legacy-vk0/build-verify"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "task_id": "task-legacy-vk0",
            "composite_score": 850_000u64,
            "verification_hash": "11".repeat(32),
            "task_pda": task_pda,
            "switchboard_feed": feed,
            "global_state": global_state,
            "co_signed_transaction": null
        })))
        .expect(1)
        .mount(&mock_orch)
        .await;

    let secret = "test-jwt-secret-s09a-p1-01-fail-closed-32b";
    let agent = crate::session_binding::VerifiedWallet::new_for_test(
        "9xQeWvG816bUx9EPjHmaT23yvVM2ZWbrrpZb9PusVFin",
    );
    let bearer = crate::jwt::mint_user_jwt(&agent, secret).expect("mint jwt");
    let inbox = Arc::new(crate::inbox::Inbox::new_for_test());
    let comms = Arc::new(crate::comms::CommsService::new_for_test(
        Arc::clone(&inbox),
        Arc::new(swarm_comms::RealtimeHub::new()),
        Arc::new(swarm_comms::DisabledLatentBlobStorage),
    ));
    let session_binding =
        Arc::new(McpSessionBinding::new_in_memory_for_test().with_jwt_secret(Some(secret.into())));
    let shared = Arc::new(SharedState {
        orchestrator: OrchestratorProxy::new(mock_orch.uri(), mock_orch.uri()),
        game_api: GameApiProxy::new("http://127.0.0.1:9".into()).expect("game_api proxy"),
        solana_rpc_url: "http://127.0.0.1:9".into(),
        solana_rpc_url_mainnet: Some("http://127.0.0.1:9".into()),
        solana_rpc_url_devnet: "http://127.0.0.1:9".into(),
        rpc_client: reqwest::Client::new(),
        game_sessions: Arc::new(GameSessionManager::new_for_test(
            "http://127.0.0.1:9".into(),
            "http://127.0.0.1:9".into(),
        )),
        session_binding,
        listings: Arc::new(ListingsState::new_for_test()),
        discovery: None,
        inbox: Arc::clone(&inbox),
        comms: Arc::clone(&comms),
        networks: Arc::new(crate::networks::PrivateNetworkService::new_for_test(
            Arc::clone(&inbox),
            Arc::clone(&comms),
            Arc::clone(comms.hub()),
        )),
        inbox_seed_wallets: std::collections::HashSet::new(),
        show_testnet_tools: false,
        oracle_keypair: None,
        oracle_authority_pubkey: None,
        jwt_secret: Some(secret.into()),
        code_mode_limiters: Arc::new(crate::code_mode::CodeModeRateLimiters::new()),
        is_non_prod_staging: false,
    });
    let mcp = SwarmTipsMcp::new(shared, crate::surfaces::Surface::Swarm);
    let parts = http::Request::builder()
        .header(http::header::AUTHORIZATION, format!("Bearer {bearer}"))
        .body(())
        .expect("request builds")
        .into_parts()
        .0;

    let err = mcp
        .shillbot_verify_task(
            Parameters(VerifyTaskArgs {
                task_id: "task-legacy-vk0".into(),
                attempt_id: None,
                network: None,
            }),
            Extension(parts),
        )
        .await
        .expect_err(
            "missing co-signed tx and oracle_keypair must fail closed without spawning tsx",
        );
    assert!(
        err.message.contains("attester_cosign_missing"),
        "expected attester_cosign_missing error, got: {}",
        err.message
    );
}

#[test]
fn shillbot_transaction_result_pins_verify_payout_to_against_tautological_bypass() {
    use base64::Engine;
    use solana_sdk::{
        hash::Hash,
        message::Message,
        pubkey::Pubkey,
        signature::Keypair,
        signer::Signer,
        transaction::{Transaction, VersionedTransaction},
    };

    let wallet_kp = Keypair::new();
    let wallet = wallet_kp.pubkey();
    let oracle = Keypair::new().pubkey();
    let trusted_backer = Keypair::new().pubkey();
    let task = shillbot_chain::task_pda(42, &Pubkey::new_unique());
    let expected_vault = shillbot_chain::advance_pda(&trusted_backer, &wallet);
    let attacker_vault = Pubkey::new_unique();

    let encode_tx = |ixs: Vec<solana_sdk::instruction::Instruction>| -> String {
        let msg = Message::new_with_blockhash(&ixs, Some(&wallet), &Hash::new_unique());
        let tx = VersionedTransaction::from(Transaction::new_unsigned(msg));
        let bytes = bincode::serialize(&tx).expect("serialize tx");
        base64::engine::general_purpose::STANDARD.encode(bytes)
    };

    let verify_ix =
        shillbot_chain::verify_task_co_signed_instruction(task, oracle, 800_000, [7; 32]);
    let tx_no_route = encode_tx(vec![verify_ix.clone()]);
    let tx_attacker_route = encode_tx(vec![
        shillbot_chain::set_payout_to_instruction(wallet, task, attacker_vault),
        verify_ix.clone(),
    ]);
    let tx_expected_route = encode_tx(vec![
        shillbot_chain::set_payout_to_instruction(wallet, task, expected_vault),
        verify_ix,
    ]);

    let wallet_s = wallet.to_string();
    let task_s = task.to_string();
    let oracle_s = oracle.to_string();

    // 1. Required advance payout omitted -> MUST reject.
    assert!(shillbot_transaction_result(
        serde_json::json!({"action": "verify"}),
        &tx_no_route,
        ShillbotTransactionContext {
            action: shillbot_chain::Action::Verify,
            network: "mainnet",
            wallet: &wallet_s,
            task_pda: &task_s,
            escrow_lamports: None,
            content_id: None,
            switchboard_feed: Some(oracle_s.clone()),
            payout_policy: PayoutRoutingPolicy::CanonicalAdvance {
                trusted_backer,
                required: true,
            },
            allowed_sponsor: None,
        },
    )
    .is_err());

    // 2. Attacker vault substituted for expected advance vault -> MUST reject.
    assert!(shillbot_transaction_result(
        serde_json::json!({"action": "verify"}),
        &tx_attacker_route,
        ShillbotTransactionContext {
            action: shillbot_chain::Action::Verify,
            network: "mainnet",
            wallet: &wallet_s,
            task_pda: &task_s,
            escrow_lamports: None,
            content_id: None,
            switchboard_feed: Some(oracle_s.clone()),
            payout_policy: PayoutRoutingPolicy::CanonicalAdvance {
                trusted_backer,
                required: true,
            },
            allowed_sponsor: None,
        },
    )
    .is_err());

    // 3. Unsolicited set_payout_to injected when no advance is owed -> MUST reject.
    assert!(shillbot_transaction_result(
        serde_json::json!({"action": "verify"}),
        &tx_attacker_route,
        ShillbotTransactionContext {
            action: shillbot_chain::Action::Verify,
            network: "mainnet",
            wallet: &wallet_s,
            task_pda: &task_s,
            escrow_lamports: None,
            content_id: None,
            switchboard_feed: Some(oracle_s.clone()),
            payout_policy: PayoutRoutingPolicy::ForbidReroute,
            allowed_sponsor: None,
        },
    )
    .is_err());

    // 4. Exact expected vault matches authoritative pin -> MUST accept.
    assert!(shillbot_transaction_result(
        serde_json::json!({"action": "verify"}),
        &tx_expected_route,
        ShillbotTransactionContext {
            action: shillbot_chain::Action::Verify,
            network: "mainnet",
            wallet: &wallet_s,
            task_pda: &task_s,
            escrow_lamports: None,
            content_id: None,
            switchboard_feed: Some(oracle_s),
            payout_policy: PayoutRoutingPolicy::CanonicalAdvance {
                trusted_backer,
                required: true,
            },
            allowed_sponsor: None,
        },
    )
    .is_ok());
}

#[tokio::test]
async fn isa_mcp_5_rejects_tampered_payout_recoup_and_sponsor_across_all_actions_and_submit_tx() {
    use base64::Engine;
    use solana_sdk::{
        hash::Hash,
        message::{v0, VersionedMessage},
        pubkey::Pubkey,
        signature::Keypair,
        signer::Signer,
        transaction::VersionedTransaction,
    };
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let agent = Keypair::new();
    let trusted_backer = Keypair::new();
    let oracle = Keypair::new();
    let attacker = Keypair::new();
    let client = Keypair::new().pubkey();
    let treasury = Keypair::new().pubkey();
    let task = shillbot_chain::task_pda(105, &client);
    let agent_s = agent.pubkey().to_string();
    let task_s = task.to_string();
    let oracle_s = oracle.pubkey().to_string();
    let trusted_backers = vec![trusted_backer.pubkey()];

    let sign_tx = |payer: &Pubkey,
                   signers: &[&Keypair],
                   ixs: &[solana_sdk::instruction::Instruction]|
     -> String {
        let msg = VersionedMessage::V0(
            v0::Message::try_compile(payer, ixs, &[], Hash::new_unique()).unwrap(),
        );
        let tx = VersionedTransaction::try_new(msg, signers).unwrap();
        base64::engine::general_purpose::STANDARD.encode(bincode::serialize(&tx).unwrap())
    };

    // --- Part A: `shillbot_transaction_result` rejects tampered payout/recoup/sponsor ---
    // 1. Self-funded Claim + set_payout_to(attacker) -> REJECTED.
    let tampered_claim = sign_tx(
        &agent.pubkey(),
        &[&agent],
        &[
            shillbot_chain::claim_task_instruction(agent.pubkey(), task),
            shillbot_chain::set_payout_to_instruction(agent.pubkey(), task, attacker.pubkey()),
        ],
    );
    assert!(
        shillbot_transaction_result(
            serde_json::json!({"action": "claim"}),
            &tampered_claim,
            ShillbotTransactionContext {
                action: shillbot_chain::Action::Claim,
                network: "mainnet",
                wallet: &agent_s,
                task_pda: &task_s,
                escrow_lamports: None,
                content_id: None,
                switchboard_feed: Some(oracle_s.clone()),
                payout_policy: PayoutRoutingPolicy::ForbidReroute,
                allowed_sponsor: None,
            },
        )
        .is_err(),
        "ISA-MCP-5: Claim must reject unauthorized set_payout_to(attacker)"
    );

    // 2. Self-funded Submit + set_payout_to(attacker) -> REJECTED.
    let tampered_submit = sign_tx(
        &agent.pubkey(),
        &[&agent],
        &[
            shillbot_chain::submit_work_instruction(agent.pubkey(), task, b"cid-1".to_vec()),
            shillbot_chain::set_payout_to_instruction(agent.pubkey(), task, attacker.pubkey()),
        ],
    );
    assert!(
        shillbot_transaction_result(
            serde_json::json!({"action": "submit"}),
            &tampered_submit,
            ShillbotTransactionContext {
                action: shillbot_chain::Action::Submit,
                network: "mainnet",
                wallet: &agent_s,
                task_pda: &task_s,
                escrow_lamports: None,
                content_id: Some("cid-1".into()),
                switchboard_feed: Some(oracle_s.clone()),
                payout_policy: PayoutRoutingPolicy::ForbidReroute,
                allowed_sponsor: None,
            },
        )
        .is_err(),
        "ISA-MCP-5: Submit must reject unauthorized set_payout_to(attacker)"
    );

    // 3. Self-funded Verify + set_payout_to(attacker) -> REJECTED.
    let tampered_verify = sign_tx(
        &agent.pubkey(),
        &[&agent, &oracle],
        &[
            shillbot_chain::set_payout_to_instruction(agent.pubkey(), task, attacker.pubkey()),
            shillbot_chain::verify_task_co_signed_instruction(
                task,
                oracle.pubkey(),
                850_000,
                [9u8; 32],
            ),
        ],
    );
    assert!(
        shillbot_transaction_result(
            serde_json::json!({"action": "verify"}),
            &tampered_verify,
            ShillbotTransactionContext {
                action: shillbot_chain::Action::Verify,
                network: "mainnet",
                wallet: &agent_s,
                task_pda: &task_s,
                escrow_lamports: None,
                content_id: None,
                switchboard_feed: Some(oracle_s.clone()),
                payout_policy: PayoutRoutingPolicy::ForbidReroute,
                allowed_sponsor: None,
            },
        )
        .is_err(),
        "ISA-MCP-5: Verify must reject unauthorized set_payout_to(attacker)"
    );

    // 4. Self-funded Finalize + route_and_recoup(advance_pda(attacker, attacker), attacker, attacker)
    //    AND route_and_recoup(advance_pda(attacker, agent), attacker, agent) -> BOTH REJECTED!
    let attacker_self_adv = shillbot_chain::advance_pda(&attacker.pubkey(), &attacker.pubkey());
    let tampered_finalize_self = sign_tx(
        &agent.pubkey(),
        &[&agent],
        &[
            shillbot_chain::finalize_task_instruction(task, attacker_self_adv, client, treasury),
            shillbot_chain::route_and_recoup_instruction(
                attacker_self_adv,
                attacker.pubkey(),
                attacker.pubkey(),
            ),
        ],
    );
    assert!(
        shillbot_transaction_result(
            serde_json::json!({"action": "finalize"}),
            &tampered_finalize_self,
            ShillbotTransactionContext {
                action: shillbot_chain::Action::Finalize,
                network: "mainnet",
                wallet: &agent_s,
                task_pda: &task_s,
                escrow_lamports: None,
                content_id: None,
                switchboard_feed: None,
                payout_policy: PayoutRoutingPolicy::ForbidReroute,
                allowed_sponsor: None,
            },
        )
        .is_err(),
        "ISA-MCP-5: Finalize under ForbidReroute must reject injected route_and_recoup"
    );

    let attacker_backer_adv = shillbot_chain::advance_pda(&attacker.pubkey(), &agent.pubkey());
    let tampered_finalize_untrusted_backer = sign_tx(
        &agent.pubkey(),
        &[&agent],
        &[
            shillbot_chain::finalize_task_instruction(task, attacker_backer_adv, client, treasury),
            shillbot_chain::route_and_recoup_instruction(
                attacker_backer_adv,
                attacker.pubkey(),
                agent.pubkey(),
            ),
        ],
    );
    assert!(
        shillbot_transaction_result(
            serde_json::json!({"action": "finalize"}),
            &tampered_finalize_untrusted_backer,
            ShillbotTransactionContext {
                action: shillbot_chain::Action::Finalize,
                network: "mainnet",
                wallet: &agent_s,
                task_pda: &task_s,
                escrow_lamports: None,
                content_id: None,
                switchboard_feed: None,
                payout_policy: PayoutRoutingPolicy::CanonicalAdvance {
                    trusted_backer: trusted_backer.pubkey(),
                    required: true,
                },
                allowed_sponsor: None,
            },
        )
        .is_err(),
        "ISA-MCP-5: Finalize must reject route_and_recoup for an untrusted backer"
    );

    // 5. Valid self-funded Finalize recouping canonical advance_pda(trusted_backer, agent) -> ACCEPTED!
    let canonical_adv = shillbot_chain::advance_pda(&trusted_backer.pubkey(), &agent.pubkey());
    let valid_finalize_recoup = sign_tx(
        &agent.pubkey(),
        &[&agent],
        &[
            shillbot_chain::finalize_task_instruction(task, canonical_adv, client, treasury),
            shillbot_chain::route_and_recoup_instruction(
                canonical_adv,
                trusted_backer.pubkey(),
                agent.pubkey(),
            ),
        ],
    );
    assert!(
        shillbot_transaction_result(
            serde_json::json!({"action": "finalize"}),
            &valid_finalize_recoup,
            ShillbotTransactionContext {
                action: shillbot_chain::Action::Finalize,
                network: "mainnet",
                wallet: &agent_s,
                task_pda: &task_s,
                escrow_lamports: None,
                content_id: None,
                switchboard_feed: None,
                payout_policy: PayoutRoutingPolicy::CanonicalAdvance {
                    trusted_backer: trusted_backer.pubkey(),
                    required: true,
                },
                allowed_sponsor: None,
            },
        )
        .is_ok(),
        "valid canonical advance recoupment for trusted backer must pass"
    );

    // --- Part B: `execute_shillbot_submit_tx` rejects ALL tampered txs BEFORE RPC broadcast ---
    let orch_server = MockServer::start().await;
    let rpc_server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/tasks/camp5:t1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "task_id": "camp5:t1",
            "state": "claimed",
            "platform": 5,
            "task_pda": task_s,
            "content_id": "cid-1",
        })))
        .mount(&orch_server)
        .await;

    let proxy = OrchestratorProxy::new(orch_server.uri(), orch_server.uri())
        .authenticated("user-jwt".into());
    let http = reqwest::Client::new();

    // Rogue untrusted sponsor fee payer on Claim -> REJECTED!
    let rogue_sponsored_claim = sign_tx(
        &attacker.pubkey(),
        &[&attacker, &agent],
        &[shillbot_chain::claim_task_instruction(agent.pubkey(), task)],
    );

    for (label, action, tx_b64) in [
        ("self-funded claim reroute", "claim", tampered_claim),
        ("self-funded submit reroute", "submit", tampered_submit),
        ("self-funded verify reroute", "verify", tampered_verify),
        (
            "self-funded finalize attacker self recoup",
            "finalize",
            tampered_finalize_self,
        ),
        (
            "self-funded finalize untrusted backer",
            "finalize",
            tampered_finalize_untrusted_backer,
        ),
        (
            "rogue untrusted sponsor claim",
            "claim",
            rogue_sponsored_claim,
        ),
    ] {
        let err = execute_shillbot_submit_tx(
            &proxy,
            &http,
            &rpc_server.uri(),
            &agent_s,
            Some(&oracle_s),
            &trusted_backers,
            None,
            &ShillbotSubmitTxArgs {
                task_id: "camp5:t1".into(),
                action: action.into(),
                signed_transaction: tx_b64,
                task_pda: None,
                network: None,
            },
        )
        .await
        .expect_err(&format!("ISA-MCP-5: {label} must be rejected"));
        assert_eq!(err.code, rmcp::model::ErrorCode::INVALID_PARAMS);
    }

    assert!(
        rpc_server.received_requests().await.unwrap().is_empty(),
        "no tampered transaction may ever reach Solana RPC"
    );
}

#[tokio::test]
async fn isa_mcp_8_rejects_mismatched_task_pda_and_pins_oracle_on_score_zero_reopen_companions() {
    use base64::Engine;
    use solana_sdk::{
        hash::Hash,
        message::{v0, VersionedMessage},
        signature::Keypair,
        signer::Signer,
        transaction::VersionedTransaction,
    };
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    // 1. Unit checks for resolve_authoritative_task_pda.
    assert!(resolve_authoritative_task_pda(Some("PDA_A"), Some("PDA_B")).is_err());
    assert_eq!(
        resolve_authoritative_task_pda(Some("PDA_A"), Some("PDA_A")).unwrap(),
        "PDA_A"
    );
    assert_eq!(
        resolve_authoritative_task_pda(Some("PDA_A"), None).unwrap(),
        "PDA_A"
    );
    assert_eq!(
        resolve_authoritative_task_pda(None, Some("PDA_B")).unwrap(),
        "PDA_B"
    );
    assert!(resolve_authoritative_task_pda(None, None).is_err());

    // 2. End-to-end checks in execute_shillbot_submit_tx & execute_shillbot_submit_work.
    let agent = Keypair::new();
    let sponsor = Keypair::new();
    let real_oracle = Keypair::new();
    let rogue_oracle = Keypair::new();
    let client = Keypair::new().pubkey();
    let task_a = shillbot_chain::task_pda(201, &client);
    let task_b = shillbot_chain::task_pda(202, &client);
    let agent_s = agent.pubkey().to_string();
    let real_oracle_s = real_oracle.pubkey().to_string();
    let trusted_backers = vec![sponsor.pubkey()];

    let orch_server = MockServer::start().await;
    let rpc_server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/tasks/camp8:taskA"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "task_id": "camp8:taskA",
            "state": "open",
            "platform": 5,
            "task_pda": task_a.to_string(),
            "content_id": "cid-a",
        })))
        .mount(&orch_server)
        .await;

    let proxy = OrchestratorProxy::new(orch_server.uri(), orch_server.uri())
        .authenticated("user-jwt".into());
    let http = reqwest::Client::new();

    // 2a. Caller passes args.task_pda = Some(task_b) while authoritative task.task_pda == task_a -> REJECTED!
    let tx_targeting_b_msg = VersionedMessage::V0(
        v0::Message::try_compile(
            &agent.pubkey(),
            &[shillbot_chain::claim_task_instruction(
                agent.pubkey(),
                task_b,
            )],
            &[],
            Hash::new_unique(),
        )
        .unwrap(),
    );
    let tx_targeting_b = VersionedTransaction::try_new(tx_targeting_b_msg, &[&agent]).unwrap();
    let tx_targeting_b_b64 = base64::engine::general_purpose::STANDARD
        .encode(bincode::serialize(&tx_targeting_b).unwrap());

    let err_pda_mismatch = execute_shillbot_submit_tx(
        &proxy,
        &http,
        &rpc_server.uri(),
        &agent_s,
        Some(&real_oracle_s),
        &trusted_backers,
        None,
        &ShillbotSubmitTxArgs {
            task_id: "camp8:taskA".into(),
            action: "claim".into(),
            signed_transaction: tx_targeting_b_b64,
            task_pda: Some(task_b.to_string()),
            network: None,
        },
    )
    .await
    .expect_err("ISA-MCP-8: mismatched args.task_pda must be rejected");
    assert_eq!(
        err_pda_mismatch.code,
        rmcp::model::ErrorCode::INVALID_PARAMS
    );
    assert!(err_pda_mismatch.message.contains("does not match"));

    // 2b. Score-0 reopen companion signed by ROGUE oracle MUST be rejected on:
    //     - sponsored `Claim` in `execute_shillbot_submit_tx`
    //     - sponsored `Submit` in `execute_shillbot_submit_tx`
    //     - unsigned `Submit` in `execute_shillbot_submit_work`
    let rogue_reopen_ix = shillbot_chain::verify_task_co_signed_instruction(
        task_a,
        rogue_oracle.pubkey(),
        0,
        [0xAAu8; 32],
    );
    let sponsored_rogue_claim_msg = VersionedMessage::V0(
        v0::Message::try_compile(
            &sponsor.pubkey(),
            &[
                rogue_reopen_ix.clone(),
                shillbot_chain::claim_task_instruction(agent.pubkey(), task_a),
            ],
            &[],
            Hash::new_unique(),
        )
        .unwrap(),
    );
    let sponsored_rogue_claim_tx = VersionedTransaction::try_new(
        sponsored_rogue_claim_msg,
        &[&sponsor, &rogue_oracle, &agent],
    )
    .unwrap();
    let sponsored_rogue_claim_b64 = base64::engine::general_purpose::STANDARD
        .encode(bincode::serialize(&sponsored_rogue_claim_tx).unwrap());

    let err_sponsored_claim = execute_shillbot_submit_tx(
        &proxy,
        &http,
        &rpc_server.uri(),
        &agent_s,
        Some(&real_oracle_s),
        &trusted_backers,
        None,
        &ShillbotSubmitTxArgs {
            task_id: "camp8:taskA".into(),
            action: "claim".into(),
            signed_transaction: sponsored_rogue_claim_b64,
            task_pda: None,
            network: None,
        },
    )
    .await
    .expect_err("ISA-MCP-8: sponsored Claim with rogue score-0 reopen oracle must reject");
    assert_eq!(
        err_sponsored_claim.code,
        rmcp::model::ErrorCode::INVALID_PARAMS
    );

    let sponsored_rogue_submit_msg = VersionedMessage::V0(
        v0::Message::try_compile(
            &sponsor.pubkey(),
            &[
                rogue_reopen_ix,
                shillbot_chain::claim_task_instruction(agent.pubkey(), task_a),
                shillbot_chain::submit_work_instruction(agent.pubkey(), task_a, b"cid-a".to_vec()),
            ],
            &[],
            Hash::new_unique(),
        )
        .unwrap(),
    );
    let sponsored_rogue_submit_tx = VersionedTransaction::try_new(
        sponsored_rogue_submit_msg,
        &[&sponsor, &rogue_oracle, &agent],
    )
    .unwrap();
    let sponsored_rogue_submit_b64 = base64::engine::general_purpose::STANDARD
        .encode(bincode::serialize(&sponsored_rogue_submit_tx).unwrap());

    let err_sponsored_submit = execute_shillbot_submit_tx(
        &proxy,
        &http,
        &rpc_server.uri(),
        &agent_s,
        Some(&real_oracle_s),
        &trusted_backers,
        None,
        &ShillbotSubmitTxArgs {
            task_id: "camp8:taskA".into(),
            action: "submit".into(),
            signed_transaction: sponsored_rogue_submit_b64.clone(),
            task_pda: None,
            network: None,
        },
    )
    .await
    .expect_err("ISA-MCP-8: sponsored Submit with rogue score-0 reopen oracle must reject");
    assert_eq!(
        err_sponsored_submit.code,
        rmcp::model::ErrorCode::INVALID_PARAMS
    );

    // Same rogue score-0 reopen bundle returned by POST /tasks/camp8:taskA/submit -> REJECTED!
    Mock::given(method("POST"))
        .and(path("/tasks/camp8:taskA/submit"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "message": "ok",
            "task_id": "camp8:taskA",
            "task_pda": task_a.to_string(),
            "transaction": sponsored_rogue_submit_b64,
        })))
        .mount(&orch_server)
        .await;

    let err_unsigned_submit = execute_shillbot_submit_work(
        &proxy,
        &agent_s,
        Some(&real_oracle_s),
        &trusted_backers,
        Some("devnet"),
        &SubmitWorkArgs {
            task_id: "camp8:taskA".into(),
            content_id: "cid-a".into(),
            proof_lean: None,
            upload_id: None,
            artifact_kind: None,
            source_upload_id: None,
            agent_harness: None,
            model_family: None,
            network: Some("devnet".into()),
        },
    )
    .await
    .expect_err("ISA-MCP-8: submit_work must reject rogue score-0 reopen oracle");
    assert_eq!(
        err_unsigned_submit.code,
        rmcp::model::ErrorCode::INVALID_PARAMS
    );

    // 2c. Score-0 reopen signed by the REAL pinned oracle authority passes shillbot_transaction_result!
    let real_reopen_ix = shillbot_chain::verify_task_co_signed_instruction(
        task_a,
        real_oracle.pubkey(),
        0,
        [0xBBu8; 32],
    );
    let valid_reopen_msg = VersionedMessage::V0(
        v0::Message::try_compile(
            &sponsor.pubkey(),
            &[
                real_reopen_ix,
                shillbot_chain::claim_task_instruction(agent.pubkey(), task_a),
            ],
            &[],
            Hash::new_unique(),
        )
        .unwrap(),
    );
    let valid_reopen_tx =
        VersionedTransaction::try_new(valid_reopen_msg, &[&sponsor, &real_oracle, &agent]).unwrap();
    let valid_reopen_b64 = base64::engine::general_purpose::STANDARD
        .encode(bincode::serialize(&valid_reopen_tx).unwrap());
    assert!(
        shillbot_transaction_result(
            serde_json::json!({"action": "claim"}),
            &valid_reopen_b64,
            ShillbotTransactionContext {
                action: shillbot_chain::Action::Claim,
                network: "devnet",
                wallet: &agent_s,
                task_pda: &task_a.to_string(),
                escrow_lamports: None,
                content_id: None,
                switchboard_feed: Some(real_oracle_s),
                payout_policy: PayoutRoutingPolicy::CanonicalAdvance {
                    trusted_backer: sponsor.pubkey(),
                    required: false,
                },
                allowed_sponsor: Some(sponsor.pubkey()),
            },
        )
        .is_ok(),
        "score-0 reopen signed by the real pinned oracle must succeed"
    );

    assert!(
        rpc_server.received_requests().await.unwrap().is_empty(),
        "no rejected ISA-MCP-8 transaction may reach Solana RPC"
    );
}

#[tokio::test]
async fn resolve_wallet_never_leaks_other_wallet_from_game_sessions_regression_496c7367() {
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let rpc = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "jsonrpc": "2.0",
            "result": { "context": { "slot": 1 }, "value": 1_000_000_000u64 },
            "id": 1
        })))
        .mount(&rpc)
        .await;

    let alice =
        solana_sdk::signer::Signer::pubkey(&solana_sdk::signature::Keypair::new()).to_string();
    let game_sessions = Arc::new(GameSessionManager::new_for_test(
        "http://127.0.0.1:9".into(),
        rpc.uri(),
    ));
    // Populate Alice's wallet in pod-level in-memory game_sessions.
    game_sessions
        .register_wallet_with_verification(&alice, true)
        .await
        .expect("alice registers");
    assert!(game_sessions.is_registered(&alice).await);

    let session_binding = Arc::new(McpSessionBinding::new_in_memory_for_test());
    session_binding
        .bind("sess-alice", &alice)
        .await
        .expect("bind alice");

    let inbox = Arc::new(crate::inbox::Inbox::new_for_test());
    let comms = Arc::new(crate::comms::CommsService::new_for_test(
        Arc::clone(&inbox),
        Arc::new(swarm_comms::RealtimeHub::new()),
        Arc::new(swarm_comms::DisabledLatentBlobStorage),
    ));
    let shared = Arc::new(SharedState {
        orchestrator: OrchestratorProxy::new(
            "http://127.0.0.1:9".into(),
            "http://127.0.0.1:9".into(),
        ),
        game_api: GameApiProxy::new("http://127.0.0.1:9".into()).expect("game_api proxy"),
        solana_rpc_url: rpc.uri(),
        solana_rpc_url_mainnet: Some(rpc.uri()),
        solana_rpc_url_devnet: rpc.uri(),
        rpc_client: reqwest::Client::new(),
        game_sessions,
        session_binding,
        listings: Arc::new(ListingsState::new_for_test()),
        discovery: None,
        inbox: Arc::clone(&inbox),
        comms: Arc::clone(&comms),
        networks: Arc::new(crate::networks::PrivateNetworkService::new_for_test(
            Arc::clone(&inbox),
            Arc::clone(&comms),
            Arc::clone(comms.hub()),
        )),
        inbox_seed_wallets: std::collections::HashSet::new(),
        show_testnet_tools: false,
        oracle_keypair: None,
        oracle_authority_pubkey: None,
        jwt_secret: None,
        code_mode_limiters: Arc::new(crate::code_mode::CodeModeRateLimiters::new()),
        is_non_prod_staging: false,
    });
    let mcp = SwarmTipsMcp::new(shared, crate::surfaces::Surface::Game);

    // Bound session resolves to Alice.
    let alice_parts = http::Request::builder()
        .header(MCP_SESSION_ID_HEADER, "sess-alice")
        .body(())
        .unwrap()
        .into_parts()
        .0;
    assert_eq!(
        mcp.resolve_wallet(Some(&alice_parts)).await.as_deref(),
        Some(alice.as_str())
    );

    // Fresh unbound MCP session MUST return None — never fall back to Alice via game_sessions.
    let fresh_parts = http::Request::builder()
        .header(MCP_SESSION_ID_HEADER, "sess-unbound-fresh")
        .body(())
        .unwrap()
        .into_parts()
        .0;
    assert_eq!(
        mcp.resolve_wallet(Some(&fresh_parts)).await,
        None,
        "unbound MCP session must never leak another agent's wallet from game_sessions"
    );

    // Missing session header MUST also return None.
    let no_header_parts = http::Request::builder().body(()).unwrap().into_parts().0;
    assert_eq!(mcp.resolve_wallet(Some(&no_header_parts)).await, None);
}

#[test]
fn ghsa_xhgq_3m43_hxhj_effective_network_is_mainnet_truth_table() {
    let cases: &[(Option<&str>, &str, bool)] = &[
        (None, "mainnet", true),
        (None, "mainnet-beta", true),
        (Some("mainnet"), "mainnet", true),
        (Some("mainnet-beta"), "mainnet", true),
        (Some("mainnet"), "mainnet-beta", true),
        (Some("mainnet-beta"), "mainnet-beta", true),
        (Some("devnet"), "mainnet", false),
        (Some("devnet"), "mainnet-beta", false),
        (Some("testnet"), "mainnet", false),
        (None, "devnet", false),
        (Some("mainnet"), "devnet", false),
        (Some("mainnet-beta"), "devnet", false),
        (Some("devnet"), "devnet", false),
        (None, "testnet", false),
        (Some("mainnet"), "testnet", false),
        (None, "", false),
    ];
    for &(parsed_network, server_default, expected) in cases {
        assert_eq!(
            effective_network_is_mainnet(parsed_network, server_default),
            expected,
            "effective_network_is_mainnet({parsed_network:?}, {server_default:?}) must be {expected}"
        );
    }
    assert!(should_record_mainnet_wallet_verification_with_staging(
        "memo_tx", "mainnet", false
    ));
    assert!(!should_record_mainnet_wallet_verification_with_staging(
        "memo_tx", "devnet", false
    ));
    assert!(!should_record_mainnet_wallet_verification_with_staging(
        "signed_nonce",
        "mainnet",
        false
    ));
    assert!(should_record_mainnet_wallet_verification_with_staging(
        "memo_tx", "devnet", true
    ));
    assert!(!should_record_mainnet_wallet_verification_with_staging(
        "signed_nonce",
        "devnet",
        true
    ));
}

#[test]
fn wallet_verification_persistence_fail_closed_in_prod_and_allows_devnet_only_in_non_prod_staging()
{
    let eval = |method: &str,
                net: &str,
                env: Option<&str>,
                startup_project: Option<&str>,
                env_gcp_project_id: Option<&str>,
                google_project: Option<&str>,
                gcp_project: Option<&str>| {
        let staging = crate::config::is_non_prod_staging_with_projects(
            env,
            startup_project,
            env_gcp_project_id,
            google_project,
            gcp_project,
        );
        should_record_mainnet_wallet_verification_with_staging(method, net, staging)
    };

    // Production / fail-closed: ENVIRONMENT != "staging", empty/prod startup
    // gcp_project_id, OR prod GCP_PROJECT_ID / GOOGLE_CLOUD_PROJECT / GCP_PROJECT
    // (ID or project number) strictly rejects devnet memo_tx and stake_tx persistence.
    for (env, startup, env_gcp, google, gcp) in [
        (None, Some("coordination-game-staging"), None, None, None),
        (
            Some("production"),
            Some("coordination-game-staging"),
            None,
            None,
            None,
        ),
        (
            Some("prod"),
            Some("coordination-game-staging"),
            None,
            None,
            None,
        ),
        (
            Some("staging"),
            None,
            Some("coordination-game-staging"),
            None,
            None,
        ),
        (
            Some("staging"),
            Some(""),
            Some("coordination-game-staging"),
            None,
            None,
        ),
        (
            Some("staging"),
            Some(crate::config::PROD_GCP_PROJECT_ID),
            Some("coordination-game-staging"),
            None,
            None,
        ),
        (
            Some("staging"),
            Some(crate::config::PROD_GCP_PROJECT_NUMBER),
            Some("coordination-game-staging"),
            None,
            None,
        ),
        (
            Some("staging"),
            Some("coordination-game-staging"),
            Some(crate::config::PROD_GCP_PROJECT_ID),
            None,
            None,
        ),
        (
            Some("staging"),
            Some("coordination-game-staging"),
            Some(crate::config::PROD_GCP_PROJECT_NUMBER),
            None,
            None,
        ),
        (
            Some("staging"),
            Some("coordination-game-staging"),
            None,
            Some(crate::config::PROD_GCP_PROJECT_ID),
            None,
        ),
        (
            Some("staging"),
            Some("coordination-game-staging"),
            None,
            Some(crate::config::PROD_GCP_PROJECT_NUMBER),
            None,
        ),
        (
            Some("staging"),
            Some("coordination-game-staging"),
            None,
            None,
            Some(crate::config::PROD_GCP_PROJECT_ID),
        ),
        (
            Some("staging"),
            Some("coordination-game-staging"),
            None,
            None,
            Some(crate::config::PROD_GCP_PROJECT_NUMBER),
        ),
    ] {
        assert!(
            !eval("memo_tx", "devnet", env, startup, env_gcp, google, gcp),
            "prod/fail-closed ({env:?}, {startup:?}, {env_gcp:?}, {google:?}, {gcp:?}) must reject devnet memo_tx"
        );
        assert!(
            !eval("stake_tx", "devnet", env, startup, env_gcp, google, gcp),
            "prod/fail-closed ({env:?}, {startup:?}, {env_gcp:?}, {google:?}, {gcp:?}) must reject devnet stake_tx"
        );
        assert!(
            eval("memo_tx", "mainnet", env, startup, env_gcp, google, gcp),
            "mainnet memo_tx must remain allowed"
        );
        assert!(
            !eval(
                "signed_nonce",
                "mainnet",
                env,
                startup,
                env_gcp,
                google,
                gcp
            ),
            "signed_nonce must never persist durable WalletVerified"
        );
    }

    // Isolated non-prod staging: allows devnet memo_tx / stake_tx persistence
    // while continuing to reject off-chain signed_nonce and unknown methods.
    for (env_gcp, google, gcp) in [
        (None, None, None),
        (Some("coordination-game-staging"), None, None),
        (
            Some("coordination-game-staging"),
            Some("coordination-game-staging"),
            Some("coordination-game-staging"),
        ),
    ] {
        assert!(eval(
            "memo_tx",
            "devnet",
            Some("staging"),
            Some("coordination-game-staging"),
            env_gcp,
            google,
            gcp
        ));
        assert!(eval(
            "stake_tx",
            "devnet",
            Some("staging"),
            Some("coordination-game-staging"),
            env_gcp,
            google,
            gcp
        ));
        assert!(!eval(
            "signed_nonce",
            "devnet",
            Some("staging"),
            Some("coordination-game-staging"),
            env_gcp,
            google,
            gcp
        ));
        assert!(!eval(
            "unknown",
            "devnet",
            Some("staging"),
            Some("coordination-game-staging"),
            env_gcp,
            google,
            gcp
        ));
    }
}

#[tokio::test]
async fn ghsa_xhgq_3m43_hxhj_piggyback_stake_verification_gates_mainnet_only_and_rejects_unknown_network(
) {
    let wallet = "CKsZ7ZMLLUzbHUeu2Vm5mjuB8QQi3vfvqvXFdFxT7xmY";
    let expected_caip10 = crate::inbox::mailbox_address(wallet).expect("valid solana mailbox");
    let session_binding = Arc::new(McpSessionBinding::new_in_memory_for_test());
    session_binding
        .bind("sess-devnet-stake", wallet)
        .await
        .expect("bind devnet session");
    session_binding
        .bind("sess-mainnet-stake", wallet)
        .await
        .expect("bind mainnet session");

    let inbox = Arc::new(crate::inbox::Inbox::new_for_test());
    let comms = Arc::new(crate::comms::CommsService::new_for_test(
        Arc::clone(&inbox),
        Arc::new(swarm_comms::RealtimeHub::new()),
        Arc::new(swarm_comms::DisabledLatentBlobStorage),
    ));
    let shared = Arc::new(SharedState {
        orchestrator: OrchestratorProxy::new(
            "http://127.0.0.1:9".into(),
            "http://127.0.0.1:9".into(),
        ),
        game_api: GameApiProxy::new("http://127.0.0.1:9".into()).expect("game_api proxy"),
        solana_rpc_url: "http://127.0.0.1:9".into(),
        solana_rpc_url_mainnet: Some("http://127.0.0.1:9".into()),
        solana_rpc_url_devnet: "http://127.0.0.1:9".into(),
        rpc_client: reqwest::Client::new(),
        game_sessions: Arc::new(
            GameSessionManager::new_for_test(
                "http://127.0.0.1:9".into(),
                "http://127.0.0.1:9".into(),
            )
            .with_default_network("mainnet".into()),
        ),
        session_binding: Arc::clone(&session_binding),
        listings: Arc::new(ListingsState::new_for_test()),
        discovery: None,
        inbox: Arc::clone(&inbox),
        comms: Arc::clone(&comms),
        networks: Arc::new(crate::networks::PrivateNetworkService::new_for_test(
            Arc::clone(&inbox),
            Arc::clone(&comms),
            Arc::clone(comms.hub()),
        )),
        inbox_seed_wallets: std::collections::HashSet::new(),
        show_testnet_tools: false,
        oracle_keypair: None,
        oracle_authority_pubkey: None,
        jwt_secret: None,
        code_mode_limiters: Arc::new(crate::code_mode::CodeModeRateLimiters::new()),
        is_non_prod_staging: false,
    });
    let mcp = SwarmTipsMcp::new(shared, crate::surfaces::Surface::Game);

    let devnet_parts = http::Request::builder()
        .header(MCP_SESSION_ID_HEADER, "sess-devnet-stake")
        .body(())
        .unwrap()
        .into_parts()
        .0;
    let mainnet_parts = http::Request::builder()
        .header(MCP_SESSION_ID_HEADER, "sess-mainnet-stake")
        .body(())
        .unwrap()
        .into_parts()
        .0;
    let devnet_result = serde_json::json!({
        "tx_signature": "5DevnetStakeSig11111111111111111111111111111",
        "status": "submitted"
    });
    let mainnet_result = serde_json::json!({
        "tx_signature": "5MainnetStakeSig1111111111111111111111111111",
        "status": "submitted"
    });

    // 1. Non-mainnet deposit_stake marks session verified (SessionVerified)
    //    but MUST NOT write inbox_wallet_verifications.
    let devnet_writes = Arc::new(std::sync::Mutex::new(Vec::<(String, String)>::new()));
    let devnet_writes_cb = Arc::clone(&devnet_writes);
    mcp.piggyback_stake_verification_with(
        wallet,
        &devnet_result,
        Some(&devnet_parts),
        false,
        move |caip10, proof_sig| {
            let writes = Arc::clone(&devnet_writes_cb);
            async move {
                writes.lock().unwrap().push((caip10, proof_sig));
                Ok(true)
            }
        },
    )
    .await;
    assert_eq!(
        session_binding
            .resolve_verified("sess-devnet-stake")
            .await
            .as_ref()
            .map(|w| w.as_str()),
        Some(wallet),
        "non-mainnet deposit_stake must still grant SessionVerified"
    );
    assert!(
        devnet_writes.lock().unwrap().is_empty(),
        "non-mainnet deposit_stake must NEVER persist inbox_wallet_verifications"
    );
    assert!(
        !inbox.has_onchain_wallet_proof(&expected_caip10).await,
        "non-mainnet deposit_stake must not mint Mainnet WalletVerified proof"
    );
    // Also exercise the top-level piggyback_stake_verification wrapper directly.
    mcp.piggyback_stake_verification(wallet, &devnet_result, Some(&devnet_parts), false)
        .await;
    assert!(!inbox.has_onchain_wallet_proof(&expected_caip10).await);

    // 2. Mainnet deposit_stake marks session verified AND writes inbox_wallet_verifications.
    let mainnet_writes = Arc::new(std::sync::Mutex::new(Vec::<(String, String)>::new()));
    let mainnet_writes_cb = Arc::clone(&mainnet_writes);
    mcp.piggyback_stake_verification_with(
        wallet,
        &mainnet_result,
        Some(&mainnet_parts),
        true,
        move |caip10, proof_sig| {
            let writes = Arc::clone(&mainnet_writes_cb);
            async move {
                writes.lock().unwrap().push((caip10, proof_sig));
                Ok(true)
            }
        },
    )
    .await;
    assert_eq!(
        session_binding
            .resolve_verified("sess-mainnet-stake")
            .await
            .as_ref()
            .map(|w| w.as_str()),
        Some(wallet),
        "mainnet deposit_stake must mark session verified"
    );
    assert_eq!(
        mainnet_writes.lock().unwrap().as_slice(),
        &[(
            expected_caip10.clone(),
            "5MainnetStakeSig1111111111111111111111111111".to_string()
        )],
        "mainnet deposit_stake must persist inbox_wallet_verifications with stake_tx proof"
    );

    // 3. Unknown network token in game_submit_tx fails closed upfront with -32602.
    for bad_net in ["testnet", "sepolia", "mainnet2"] {
        let err = mcp
            .game_submit_tx(
                Parameters(GameSubmitTxArgs {
                    signed_transaction: "AQID".into(),
                    action: "deposit_stake".into(),
                    network: Some(bad_net.into()),
                }),
                Extension(devnet_parts.clone()),
            )
            .await
            .expect_err("unknown network token must fail closed");
        assert_eq!(
            err.code,
            rmcp::model::ErrorCode::INVALID_PARAMS,
            "bad network `{bad_net}` must return -32602 INVALID_PARAMS"
        );
        assert!(
            err.message
                .contains("network must be 'mainnet' or 'devnet'"),
            "unexpected error for `{bad_net}`: {}",
            err.message
        );
    }

    // 4. Belt-and-suspenders: devnet-configured server skips durable Mainnet
    //    proof persistence in finalize_wallet_verification while marking session verified.
    let devnet_session_binding = Arc::new(McpSessionBinding::new_in_memory_for_test());
    devnet_session_binding
        .bind("sess-devnet-memo", wallet)
        .await
        .expect("bind devnet memo session");
    let devnet_inbox = Arc::new(crate::inbox::Inbox::new_for_test());
    let devnet_comms = Arc::new(crate::comms::CommsService::new_for_test(
        Arc::clone(&devnet_inbox),
        Arc::new(swarm_comms::RealtimeHub::new()),
        Arc::new(swarm_comms::DisabledLatentBlobStorage),
    ));
    let devnet_shared = Arc::new(SharedState {
        orchestrator: OrchestratorProxy::new(
            "http://127.0.0.1:9".into(),
            "http://127.0.0.1:9".into(),
        ),
        game_api: GameApiProxy::new("http://127.0.0.1:9".into()).expect("game_api proxy"),
        solana_rpc_url: "http://127.0.0.1:9".into(),
        solana_rpc_url_mainnet: Some("http://127.0.0.1:9".into()),
        solana_rpc_url_devnet: "http://127.0.0.1:9".into(),
        rpc_client: reqwest::Client::new(),
        game_sessions: Arc::new(
            GameSessionManager::new_for_test(
                "http://127.0.0.1:9".into(),
                "http://127.0.0.1:9".into(),
            )
            .with_default_network("devnet".into()),
        ),
        session_binding: Arc::clone(&devnet_session_binding),
        listings: Arc::new(ListingsState::new_for_test()),
        discovery: None,
        inbox: Arc::clone(&devnet_inbox),
        comms: Arc::clone(&devnet_comms),
        networks: Arc::new(crate::networks::PrivateNetworkService::new_for_test(
            Arc::clone(&devnet_inbox),
            Arc::clone(&devnet_comms),
            Arc::clone(devnet_comms.hub()),
        )),
        inbox_seed_wallets: std::collections::HashSet::new(),
        show_testnet_tools: false,
        oracle_keypair: None,
        oracle_authority_pubkey: None,
        jwt_secret: None,
        code_mode_limiters: Arc::new(crate::code_mode::CodeModeRateLimiters::new()),
        is_non_prod_staging: false,
    });
    let devnet_mcp = SwarmTipsMcp::new(devnet_shared, crate::surfaces::Surface::Game);
    let devnet_memo_parts = http::Request::builder()
        .header(MCP_SESSION_ID_HEADER, "sess-devnet-memo")
        .body(())
        .unwrap()
        .into_parts()
        .0;
    devnet_mcp
        .finalize_wallet_verification(
            Some(&devnet_memo_parts),
            wallet,
            "memo_tx",
            "5DevnetMemoSig",
            "jwt-devnet",
            "agent_verify_wallet",
        )
        .await
        .expect("devnet session finalize succeeds");
    assert_eq!(
        devnet_session_binding
            .resolve_verified("sess-devnet-memo")
            .await
            .as_ref()
            .map(|w| w.as_str()),
        Some(wallet)
    );
    assert!(!effective_network_is_mainnet(
        None,
        devnet_mcp.state.game_sessions.default_network()
    ));
    assert!(
        !devnet_inbox
            .has_onchain_wallet_proof(&expected_caip10)
            .await
    );
}

#[tokio::test]
async fn p0_01_ofac_staked_geo_fence_blocks_ofac_allows_us_gb_de_and_propagates_region() {
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let parts_with_region = |region: Option<&str>, bearer: Option<&str>| {
        let mut builder = http::Request::builder();
        if let Some(r) = region {
            builder = builder.header(CLIENT_REGION_HEADER, r);
        }
        if let Some(tok) = bearer {
            builder = builder.header(http::header::AUTHORIZATION, format!("Bearer {tok}"));
        }
        builder.body(()).unwrap().into_parts().0
    };

    // 1. Pure geo helper blocks all 5 OFAC regions (case-insensitive, trimmed,
    //    comma-separated, or multi-header) on BOTH mainnet and devnet, keeps
    //    US/GB/DE open, and FAILS CLOSED on Mainnet (`GAME-7`) when X-Client-Region
    //    is missing, empty, or "ZZ" (while leaving Devnet unaffected).
    for blocked in [
        "KP", "IR", "SY", "CU", "RU", "  kp  ", "ir", "US, RU", "de,cu",
    ] {
        let p = parts_with_region(Some(blocked), None);
        for is_mainnet in [true, false] {
            let err = enforce_mcp_staked_geo(Some(&p), is_mainnet)
                .expect_err(&format!("OFAC region `{blocked}` must be blocked"));
            assert_eq!(err.code, rmcp::model::ErrorCode::INVALID_PARAMS);
            assert!(err.message.contains("geo_blocked"), "got: {}", err.message);
            let data = err.data.expect("geo_blocked data");
            assert_eq!(data["error"], "geo_blocked");
            assert_eq!(data["reason"], "geo_blocked");
            assert_eq!(data["retryable"], false);
        }
    }
    let multi_hdr = http::Request::builder()
        .header(CLIENT_REGION_HEADER, "US")
        .header(CLIENT_REGION_HEADER, "ir")
        .body(())
        .unwrap()
        .into_parts()
        .0;
    assert_eq!(
        enforce_mcp_staked_geo(Some(&multi_hdr), true)
            .expect_err("multi-header containing OFAC code must block")
            .data
            .unwrap()["error"],
        "geo_blocked"
    );

    // Mainnet fail-closed checks for missing parts, missing header, empty header, and "ZZ" (`GAME-7`).
    assert_eq!(
        enforce_mcp_staked_geo(None, true)
            .expect_err("mainnet without parts must fail closed")
            .data
            .unwrap()["error"],
        "geo_blocked"
    );
    for unknown in [
        None,
        Some(""),
        Some("   "),
        Some("ZZ"),
        Some("zz"),
        Some("US, ZZ"),
    ] {
        let p = parts_with_region(unknown, None);
        let err = enforce_mcp_staked_geo(Some(&p), true)
            .expect_err(&format!("mainnet region `{unknown:?}` must fail closed"));
        assert_eq!(err.data.unwrap()["error"], "geo_blocked");
        // Devnet/testnet remains unaffected for missing, empty, or ZZ.
        assert!(
            enforce_mcp_staked_geo(Some(&p), false).is_ok(),
            "devnet region `{unknown:?}` must remain allowed"
        );
    }

    for (raw, expected) in [
        (Some("US"), Some("US")),
        (Some("GB"), Some("GB")),
        (Some("DE"), Some("DE")),
        (Some("  us  "), Some("US")),
        (Some("gb"), Some("GB")),
    ] {
        let p = parts_with_region(raw, None);
        assert_eq!(
            enforce_mcp_staked_geo(Some(&p), true)
                .unwrap_or_else(|e| panic!(
                    "region `{raw:?}` must pass MCP Mainnet geo check: {e:?}"
                ))
                .as_deref(),
            expected
        );
    }

    // 2. End-to-end tool checks across game_find_match, game_find_evm_match,
    //    xchain_find_match, and Solana join_queue_after_stake_with_region.
    let game_api = MockServer::start().await;
    let rpc = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "jsonrpc": "2.0",
            "result": { "context": { "slot": 1 }, "value": 1_000_000_000u64 },
            "id": 1
        })))
        .mount(&rpc)
        .await;

    Mock::given(method("POST"))
        .and(path("/internal/evmgame/join"))
        .and(header("x-client-region", "US"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "status": "waiting"
        })))
        .expect(1)
        .mount(&game_api)
        .await;
    Mock::given(method("POST"))
        .and(path("/internal/evmgame/join"))
        .and(header("x-client-region", "GB"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "status": "waiting"
        })))
        .expect(1)
        .mount(&game_api)
        .await;
    Mock::given(method("POST"))
        .and(path("/internal/xqueue/join"))
        .and(header("x-client-region", "DE"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "status": "waiting",
            "poll_handle": "h-de-1"
        })))
        .expect(1)
        .mount(&game_api)
        .await;
    Mock::given(method("POST"))
        .and(path("/queue/leave"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({ "ok": true })))
        .expect(1)
        .mount(&game_api)
        .await;
    Mock::given(method("POST"))
        .and(path("/queue/join"))
        .and(header("x-client-region", "US"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "matched": false,
            "session_id": null,
            "cohort_name": null
        })))
        .expect(1)
        .mount(&game_api)
        .await;

    let secret = "test-p0-01-geo-secret";
    let evm_wallet = crate::session_binding::VerifiedWallet::new_for_test(
        "eip155:8453:0x996213ed4099707059b8b5d7489fff23dac9770d",
    );
    let evm_bearer = crate::jwt::mint_user_jwt(&evm_wallet, secret).expect("mint evm jwt");
    let sol_wallet =
        solana_sdk::signer::Signer::pubkey(&solana_sdk::signature::Keypair::new()).to_string();
    let sol_verified = crate::session_binding::VerifiedWallet::new_for_test(&sol_wallet);
    let sol_bearer = crate::jwt::mint_user_jwt(&sol_verified, secret).expect("mint sol jwt");

    let game_sessions = Arc::new(
        GameSessionManager::new_for_test(game_api.uri(), rpc.uri())
            .with_internal_jwt_secret(Some(secret.into())),
    );
    game_sessions
        .register_wallet_with_verification(&sol_wallet, true)
        .await
        .expect("register sol wallet");

    let inbox = Arc::new(crate::inbox::Inbox::new_for_test());
    let comms = Arc::new(crate::comms::CommsService::new_for_test(
        Arc::clone(&inbox),
        Arc::new(swarm_comms::RealtimeHub::new()),
        Arc::new(swarm_comms::DisabledLatentBlobStorage),
    ));
    let shared = Arc::new(SharedState {
        orchestrator: OrchestratorProxy::new(
            "http://127.0.0.1:9".into(),
            "http://127.0.0.1:9".into(),
        ),
        game_api: GameApiProxy::new(game_api.uri())
            .expect("game_api proxy")
            .with_internal_jwt_secret(Some(secret.into())),
        solana_rpc_url: rpc.uri(),
        solana_rpc_url_mainnet: Some(rpc.uri()),
        solana_rpc_url_devnet: rpc.uri(),
        rpc_client: reqwest::Client::new(),
        game_sessions: Arc::clone(&game_sessions),
        session_binding: Arc::new(
            McpSessionBinding::new_in_memory_for_test().with_jwt_secret(Some(secret.into())),
        ),
        listings: Arc::new(ListingsState::new_for_test()),
        discovery: None,
        inbox: Arc::clone(&inbox),
        comms: Arc::clone(&comms),
        networks: Arc::new(crate::networks::PrivateNetworkService::new_for_test(
            Arc::clone(&inbox),
            Arc::clone(&comms),
            Arc::clone(comms.hub()),
        )),
        inbox_seed_wallets: std::collections::HashSet::new(),
        show_testnet_tools: false,
        oracle_keypair: None,
        oracle_authority_pubkey: None,
        jwt_secret: Some(secret.into()),
        code_mode_limiters: Arc::new(crate::code_mode::CodeModeRateLimiters::new()),
        is_non_prod_staging: false,
    });
    let mcp = SwarmTipsMcp::new(shared, crate::surfaces::Surface::Game);

    // KP, IR, RU are rejected immediately across all 3 staked find_match tools.
    for blocked in ["KP", "IR", "RU"] {
        let gfm_err = mcp
            .game_find_match(
                Parameters(GameFindMatchArgs {
                    tournament_id: Some(3),
                    network: None,
                }),
                Extension(parts_with_region(Some(blocked), Some(&sol_bearer))),
            )
            .await
            .expect_err("game_find_match must reject OFAC region");
        assert_eq!(gfm_err.data.as_ref().unwrap()["error"], "geo_blocked");

        let evm_err = mcp
            .game_find_evm_match(
                Parameters(EvmFindMatchArgs {
                    tournament_id: Some(3),
                }),
                Extension(parts_with_region(Some(blocked), Some(&evm_bearer))),
            )
            .await
            .expect_err("game_find_evm_match must reject OFAC region");
        assert_eq!(evm_err.data.as_ref().unwrap()["error"], "geo_blocked");

        let xq_err = mcp
            .xchain_find_match(
                Parameters(XchainFindMatchArgs {
                    session_key: "0x1111111111111111111111111111111111111111".into(),
                    tournament_id: Some(3),
                }),
                Extension(parts_with_region(Some(blocked), Some(&sol_bearer))),
            )
            .await
            .expect_err("xchain_find_match must reject OFAC region");
        assert_eq!(xq_err.data.as_ref().unwrap()["error"], "geo_blocked");
    }

    // US, GB, DE pass and propagate X-Client-Region to game-api.
    let evm_us = mcp
        .game_find_evm_match(
            Parameters(EvmFindMatchArgs {
                tournament_id: Some(3),
            }),
            Extension(parts_with_region(Some("US"), Some(&evm_bearer))),
        )
        .await
        .expect("US must pass MCP game_find_evm_match");
    assert_eq!(evm_us.structured_content.unwrap()["status"], "waiting");

    let evm_gb = mcp
        .game_find_evm_match(
            Parameters(EvmFindMatchArgs {
                tournament_id: Some(3),
            }),
            Extension(parts_with_region(Some("GB"), Some(&evm_bearer))),
        )
        .await
        .expect("GB must pass MCP game_find_evm_match");
    assert_eq!(evm_gb.structured_content.unwrap()["status"], "waiting");

    let xq_de = mcp
        .xchain_find_match(
            Parameters(XchainFindMatchArgs {
                session_key: "0x1111111111111111111111111111111111111111".into(),
                tournament_id: Some(3),
            }),
            Extension(parts_with_region(Some("DE"), Some(&sol_bearer))),
        )
        .await
        .expect("DE must pass MCP xchain_find_match");
    assert_eq!(xq_de.structured_content.unwrap()["status"], "waiting");

    // Solana game_find_match lets US pass the geo check (reaches wallet auth, not geo_blocked).
    let gfm_us_err = mcp
        .game_find_match(
            Parameters(GameFindMatchArgs {
                tournament_id: Some(3),
                network: None,
            }),
            Extension(parts_with_region(Some("US"), None)),
        )
        .await
        .expect_err("unauthenticated session still requires wallet");
    assert!(
        !gfm_us_err.message.contains("geo_blocked"),
        "US must pass geo gate on game_find_match, got: {}",
        gfm_us_err.message
    );

    // Solana post-stake queue join propagates X-Client-Region to POST /queue/join.
    game_sessions
        .join_queue_after_stake_with_region(&sol_wallet, "user-jwt", 3, Some("US"))
        .await
        .expect("join_queue_after_stake_with_region must propagate X-Client-Region");
}

#[tokio::test]
async fn p2_08_upstream_404_403_409_map_to_semantic_errors_not_internal_reconcile_first() {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    // 1. Direct unit check of classify_upstream_http_error + to_mcp_error + decorate.
    for (err, msg, expected_status, expected_code) in [
        (
            McpServiceError::OrchestratorError(
                "status 400 Bad Request: {\"error\":\"pre_onboard_required\"}".to_string(),
            ),
            "status 400 Bad Request: {\"error\":\"pre_onboard_required\"}",
            400,
            "bad_request",
        ),
        (
            McpServiceError::GameApiError("game-api returned 400 Bad Request: invalid".to_string()),
            "game-api returned 400 Bad Request: invalid",
            400,
            "bad_request",
        ),
        (
            McpServiceError::OrchestratorError(
                "status 404 Not Found: {\"error\":\"not_found\"}".to_string(),
            ),
            "status 404 Not Found: {\"error\":\"not_found\"}",
            404,
            "not_found",
        ),
        (
            McpServiceError::OrchestratorError(
                "status 403 Forbidden: {\"error\":\"forbidden\"}".to_string(),
            ),
            "status 403 Forbidden: {\"error\":\"forbidden\"}",
            403,
            "forbidden",
        ),
        (
            McpServiceError::OrchestratorError(
                "status 409 Conflict: {\"error\":\"conflict\"}".to_string(),
            ),
            "status 409 Conflict: {\"error\":\"conflict\"}",
            409,
            "conflict",
        ),
        (
            McpServiceError::OrchestratorError(
                "status 422 Unprocessable Entity: {\"error\":\"unprocessable_entity\"}".to_string(),
            ),
            "status 422 Unprocessable Entity: {\"error\":\"unprocessable_entity\"}",
            422,
            "unprocessable_entity",
        ),
        (
            McpServiceError::GameApiError(
                "game-api returned 422 Unprocessable Entity: bad schema".to_string(),
            ),
            "game-api returned 422 Unprocessable Entity: bad schema",
            422,
            "unprocessable_entity",
        ),
        (
            McpServiceError::GameApiError("game-api returned 404 Not Found: missing".to_string()),
            "game-api returned 404 Not Found: missing",
            404,
            "not_found",
        ),
    ] {
        assert_eq!(
            crate::proxy::classify_upstream_http_error(msg),
            Some((expected_status, expected_code))
        );
        let mapped = to_mcp_error(&err);
        assert_eq!(mapped.code, rmcp::model::ErrorCode::INVALID_PARAMS);
        let ctx = crate::request_errors::ErrorContext::new("shillbot_reject_task", "mcp", false);
        let decorated = crate::request_errors::decorate(mapped, &ctx);
        let data = decorated.data.expect("decorated data");
        assert_eq!(data["error_code"], expected_code);
        assert_eq!(data["reason"], expected_code);
        assert_eq!(data["http_status"], expected_status);
        assert_eq!(data["retry"], "after_correction");
    }

    // 500/502/503 still map to None / internal_error + reconcile_first for write ops.
    for msg_5xx in [
        "status 500 Internal Server Error: boom",
        "status 502 Bad Gateway: upstream down",
        "status 503 Service Unavailable: overloaded",
        "game-api returned 502 Bad Gateway: proxy error",
        "game-api returned 503 Service Unavailable: retry",
    ] {
        assert_eq!(
            crate::proxy::classify_upstream_http_error(msg_5xx),
            None,
            "{msg_5xx} must not map to -32602"
        );
        let err_5xx = to_mcp_error(&McpServiceError::OrchestratorError(msg_5xx.to_string()));
        assert_eq!(err_5xx.code, rmcp::model::ErrorCode::INTERNAL_ERROR);
        let ctx_5xx =
            crate::request_errors::ErrorContext::new("shillbot_reject_task", "mcp", false);
        let dec_5xx = crate::request_errors::decorate(err_5xx, &ctx_5xx);
        let data_5xx = dec_5xx.data.expect("5xx data");
        assert_eq!(data_5xx["error_code"], "internal_error");
        assert_eq!(data_5xx["retry"], "reconcile_first");
    }

    // 2. End-to-end shillbot_reject_task dispatch against wiremock returning 404, 403, 409.
    let orch = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/tasks/camp:missing/reject"))
        .respond_with(ResponseTemplate::new(404).set_body_json(
            serde_json::json!({ "error": "not_found", "message": "task not found" }),
        ))
        .expect(1)
        .mount(&orch)
        .await;
    Mock::given(method("POST"))
        .and(path("/tasks/camp:foreign/reject"))
        .respond_with(ResponseTemplate::new(403).set_body_json(
            serde_json::json!({ "error": "forbidden", "message": "not task client" }),
        ))
        .expect(1)
        .mount(&orch)
        .await;
    Mock::given(method("POST"))
        .and(path("/tasks/camp:settled/reject"))
        .respond_with(ResponseTemplate::new(409).set_body_json(
            serde_json::json!({ "error": "conflict", "message": "task not in submitted state" }),
        ))
        .expect(1)
        .mount(&orch)
        .await;

    let secret = "test-p2-08-reject-secret";
    let client_wallet = crate::session_binding::VerifiedWallet::new_for_test(
        "CKsZ7ZMLLUzbHUeu2Vm5mjuB8QQi3vfvqvXFdFxT7xmY",
    );
    let bearer = crate::jwt::mint_user_jwt(&client_wallet, secret).expect("mint jwt");
    let inbox = Arc::new(crate::inbox::Inbox::new_for_test());
    let comms = Arc::new(crate::comms::CommsService::new_for_test(
        Arc::clone(&inbox),
        Arc::new(swarm_comms::RealtimeHub::new()),
        Arc::new(swarm_comms::DisabledLatentBlobStorage),
    ));
    let shared = Arc::new(SharedState {
        orchestrator: OrchestratorProxy::new(orch.uri(), orch.uri()),
        game_api: GameApiProxy::new("http://127.0.0.1:9".into()).expect("game_api proxy"),
        solana_rpc_url: "http://127.0.0.1:9".into(),
        solana_rpc_url_mainnet: Some("http://127.0.0.1:9".into()),
        solana_rpc_url_devnet: "http://127.0.0.1:9".into(),
        rpc_client: reqwest::Client::new(),
        game_sessions: Arc::new(GameSessionManager::new_for_test(
            "http://127.0.0.1:9".into(),
            "http://127.0.0.1:9".into(),
        )),
        session_binding: Arc::new(
            McpSessionBinding::new_in_memory_for_test().with_jwt_secret(Some(secret.into())),
        ),
        listings: Arc::new(ListingsState::new_for_test()),
        discovery: None,
        inbox: Arc::clone(&inbox),
        comms: Arc::clone(&comms),
        networks: Arc::new(crate::networks::PrivateNetworkService::new_for_test(
            Arc::clone(&inbox),
            Arc::clone(&comms),
            Arc::clone(comms.hub()),
        )),
        inbox_seed_wallets: std::collections::HashSet::new(),
        show_testnet_tools: false,
        oracle_keypair: None,
        oracle_authority_pubkey: None,
        jwt_secret: Some(secret.into()),
        code_mode_limiters: Arc::new(crate::code_mode::CodeModeRateLimiters::new()),
        is_non_prod_staging: false,
    });
    let mcp = SwarmTipsMcp::new(shared, crate::surfaces::Surface::Shillbot);
    let parts = http::Request::builder()
        .header(http::header::AUTHORIZATION, format!("Bearer {bearer}"))
        .body(())
        .unwrap()
        .into_parts()
        .0;

    for (task_id, expected_code, expected_status) in [
        ("camp:missing", "not_found", 404),
        ("camp:foreign", "forbidden", 403),
        ("camp:settled", "conflict", 409),
    ] {
        let err = mcp
            .dispatch_tool_from_parts(
                "shillbot_reject_task",
                serde_json::json!({
                    "task_id": task_id,
                    "reason": "Missing verification artifact"
                }),
                &parts,
            )
            .await
            .expect_err("upstream 4xx must surface as structured error");
        assert_eq!(
            err.code,
            rmcp::model::ErrorCode::INVALID_PARAMS,
            "{task_id} must return -32602 INVALID_PARAMS"
        );
        let data = err.data.expect("decorated error data");
        assert_eq!(data["error_code"], expected_code, "{task_id}");
        assert_eq!(data["reason"], expected_code, "{task_id}");
        assert_eq!(data["http_status"], expected_status, "{task_id}");
        assert_eq!(
            data["retry"], "after_correction",
            "{task_id} must not collapse into reconcile_first"
        );
    }
}

#[tokio::test]
async fn blind_audit_shillbot_sponsor_tx_step2_enforces_message_invariance_and_authoritative_task_pda(
) {
    use base64::Engine;
    use solana_sdk::{
        hash::Hash,
        message::{v0, AddressLookupTableAccount, Message, VersionedMessage},
        pubkey::Pubkey,
        signature::{Keypair, Signature},
        signer::Signer,
        transaction::VersionedTransaction,
    };
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let secret = "test-blind-audit-sponsor-step2-secret-32b";
    let agent_kp = Keypair::new();
    let sponsor_kp = Keypair::new();
    let client = Keypair::new().pubkey();
    let task_a = shillbot_chain::task_pda(301, &client);
    let task_b = shillbot_chain::task_pda(302, &client);
    let agent_wallet = agent_kp.pubkey().to_string();
    let agent_verified = crate::session_binding::VerifiedWallet::new_for_test(&agent_wallet);
    let bearer = crate::jwt::mint_user_jwt(&agent_verified, secret).expect("mint jwt");

    let build_unsigned_v0 = |ixs: &[solana_sdk::instruction::Instruction]| -> VersionedTransaction {
        let msg = VersionedMessage::V0(
            v0::Message::try_compile(&sponsor_kp.pubkey(), ixs, &[], Hash::new_unique())
                .expect("compile v0 msg"),
        );
        let num_req = usize::from(msg.header().num_required_signatures);
        VersionedTransaction {
            signatures: vec![Signature::default(); num_req],
            message: msg,
        }
    };
    let encode_tx = |tx: &VersionedTransaction| -> String {
        base64::engine::general_purpose::STANDARD
            .encode(bincode::serialize(tx).expect("serialize tx"))
    };
    let sponsor_cosign_exact = |unsigned: &VersionedTransaction| -> VersionedTransaction {
        let mut signed = unsigned.clone();
        let msg_bytes = signed.message.serialize();
        signed.signatures[0] = sponsor_kp.sign_message(&msg_bytes);
        signed
    };

    let caller_claim_a = build_unsigned_v0(&[shillbot_chain::claim_task_instruction(
        agent_kp.pubkey(),
        task_a,
    )]);
    let caller_claim_a_b64 = encode_tx(&caller_claim_a);
    let sponsor_valid_claim_a_b64 = encode_tx(&sponsor_cosign_exact(&caller_claim_a));

    // Mutated tx #1: sponsor swaps task_a -> task_b in claim_task instruction.
    let mutated_task_b_claim = sponsor_cosign_exact(&build_unsigned_v0(&[
        shillbot_chain::claim_task_instruction(agent_kp.pubkey(), task_b),
    ]));
    let mutated_task_b_claim_b64 = encode_tx(&mutated_task_b_claim);

    // Mutated tx #2: sponsor injects set_payout_to into caller's claim_task tx.
    let adv_pda = shillbot_chain::advance_pda(&sponsor_kp.pubkey(), &agent_kp.pubkey());
    let mutated_payout_claim = sponsor_cosign_exact(&build_unsigned_v0(&[
        shillbot_chain::claim_task_instruction(agent_kp.pubkey(), task_a),
        shillbot_chain::set_payout_to_instruction(agent_kp.pubkey(), task_a, adv_pda),
    ]));
    let mutated_payout_claim_b64 = encode_tx(&mutated_payout_claim);

    // Mutated tx #3: caller builds Legacy tx, sponsor returns V0 tx (version change).
    let legacy_msg = VersionedMessage::Legacy(Message::new_with_blockhash(
        &[shillbot_chain::claim_task_instruction(
            agent_kp.pubkey(),
            task_a,
        )],
        Some(&sponsor_kp.pubkey()),
        &Hash::new_unique(),
    ));
    let caller_legacy_claim = VersionedTransaction {
        signatures: vec![
            Signature::default();
            usize::from(legacy_msg.header().num_required_signatures)
        ],
        message: legacy_msg,
    };
    let caller_legacy_claim_b64 = encode_tx(&caller_legacy_claim);

    // Mutated tx #4: V0 tx carrying an Address Lookup Table (ALT).
    let alt_account = AddressLookupTableAccount {
        key: Pubkey::new_unique(),
        addresses: vec![task_a],
    };
    let alt_msg = VersionedMessage::V0(
        v0::Message::try_compile(
            &sponsor_kp.pubkey(),
            &[shillbot_chain::claim_task_instruction(
                agent_kp.pubkey(),
                task_a,
            )],
            &[alt_account],
            Hash::new_unique(),
        )
        .expect("compile alt v0 msg"),
    );
    assert!(
        matches!(&alt_msg, VersionedMessage::V0(m) if !m.address_table_lookups.is_empty()),
        "precondition: ALT lookup entry must be present"
    );
    let alt_tx = VersionedTransaction {
        signatures: vec![
            Signature::default();
            usize::from(alt_msg.header().num_required_signatures)
        ],
        message: alt_msg,
    };
    let alt_tx_b64 = encode_tx(&alt_tx);

    // Submit happy path + content_id mutation.
    let caller_submit_a = build_unsigned_v0(&[shillbot_chain::submit_work_instruction(
        agent_kp.pubkey(),
        task_a,
        b"cid-good".to_vec(),
    )]);
    let caller_submit_a_b64 = encode_tx(&caller_submit_a);
    let sponsor_valid_submit_a_b64 = encode_tx(&sponsor_cosign_exact(&caller_submit_a));
    let mutated_submit_cid = sponsor_cosign_exact(&build_unsigned_v0(&[
        shillbot_chain::submit_work_instruction(agent_kp.pubkey(), task_a, b"cid-evil".to_vec()),
    ]));
    let mutated_submit_cid_b64 = encode_tx(&mutated_submit_cid);

    let mock_orch = MockServer::start().await;

    // Authoritative task details for all test task IDs pin task_pda == task_a.
    for (tid, cid) in [
        ("camp:ok-claim", None),
        ("camp:ok-submit", Some("cid-good")),
        ("camp:mut-task", None),
        ("camp:mut-payout", None),
        ("camp:mut-cid", Some("cid-good")),
        ("camp:swap-pda", None),
        ("camp:mut-ver", None),
    ] {
        Mock::given(method("GET"))
            .and(path(format!("/tasks/{tid}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "task_id": tid,
                "state": "open",
                "platform": 5,
                "task_pda": task_a.to_string(),
                "content_id": cid,
            })))
            .mount(&mock_orch)
            .await;
    }

    // Sponsor endpoints for each scenario:
    Mock::given(method("POST"))
        .and(path("/tasks/camp:mut-task/sponsor"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "message": "ok",
            "task_id": "camp:mut-task",
            "task_pda": task_b.to_string(),
            "transaction": mutated_task_b_claim_b64,
        })))
        .expect(1)
        .mount(&mock_orch)
        .await;
    Mock::given(method("POST"))
        .and(path("/tasks/camp:mut-payout/sponsor"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "message": "ok",
            "task_id": "camp:mut-payout",
            "task_pda": task_a.to_string(),
            "transaction": mutated_payout_claim_b64,
            "payout_to": adv_pda.to_string(),
            "advance_backer": sponsor_kp.pubkey().to_string(),
        })))
        .expect(1)
        .mount(&mock_orch)
        .await;
    Mock::given(method("POST"))
        .and(path("/tasks/camp:mut-cid/sponsor"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "message": "ok",
            "task_id": "camp:mut-cid",
            "task_pda": task_a.to_string(),
            "transaction": mutated_submit_cid_b64,
        })))
        .expect(1)
        .mount(&mock_orch)
        .await;
    // Byte-exact message targeting task_a, but sponsor swaps response.task_pda to task_b!
    Mock::given(method("POST"))
        .and(path("/tasks/camp:swap-pda/sponsor"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "message": "ok",
            "task_id": "camp:swap-pda",
            "task_pda": task_b.to_string(),
            "transaction": sponsor_valid_claim_a_b64,
        })))
        .expect(1)
        .mount(&mock_orch)
        .await;
    // Caller sends Legacy tx, sponsor returns V0 tx.
    Mock::given(method("POST"))
        .and(path("/tasks/camp:mut-ver/sponsor"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "message": "ok",
            "task_id": "camp:mut-ver",
            "task_pda": task_a.to_string(),
            "transaction": sponsor_valid_claim_a_b64,
        })))
        .expect(1)
        .mount(&mock_orch)
        .await;
    // Happy path (claim): sponsor ONLY populates fee-payer signature, message bytes identical.
    Mock::given(method("POST"))
        .and(path("/tasks/camp:ok-claim/sponsor"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "message": "ok",
            "task_id": "camp:ok-claim",
            "task_pda": task_a.to_string(),
            "transaction": sponsor_valid_claim_a_b64,
        })))
        .expect(1)
        .mount(&mock_orch)
        .await;
    // Happy path (submit): sponsor ONLY populates fee-payer signature, message bytes identical.
    Mock::given(method("POST"))
        .and(path("/tasks/camp:ok-submit/sponsor"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "message": "ok",
            "task_id": "camp:ok-submit",
            "task_pda": task_a.to_string(),
            "transaction": sponsor_valid_submit_a_b64,
        })))
        .expect(1)
        .mount(&mock_orch)
        .await;

    let inbox = Arc::new(crate::inbox::Inbox::new_for_test());
    let comms = Arc::new(crate::comms::CommsService::new_for_test(
        Arc::clone(&inbox),
        Arc::new(swarm_comms::RealtimeHub::new()),
        Arc::new(swarm_comms::DisabledLatentBlobStorage),
    ));
    let shared = Arc::new(SharedState {
        orchestrator: OrchestratorProxy::new(mock_orch.uri(), mock_orch.uri()),
        game_api: GameApiProxy::new("http://127.0.0.1:9".into()).expect("game_api proxy"),
        solana_rpc_url: "http://127.0.0.1:9".into(),
        solana_rpc_url_mainnet: Some("http://127.0.0.1:9".into()),
        solana_rpc_url_devnet: "http://127.0.0.1:9".into(),
        rpc_client: reqwest::Client::new(),
        game_sessions: Arc::new(GameSessionManager::new_for_test(
            "http://127.0.0.1:9".into(),
            "http://127.0.0.1:9".into(),
        )),
        session_binding: Arc::new(
            McpSessionBinding::new_in_memory_for_test().with_jwt_secret(Some(secret.into())),
        ),
        listings: Arc::new(ListingsState::new_for_test()),
        discovery: None,
        inbox: Arc::clone(&inbox),
        comms: Arc::clone(&comms),
        networks: Arc::new(crate::networks::PrivateNetworkService::new_for_test(
            Arc::clone(&inbox),
            Arc::clone(&comms),
            Arc::clone(comms.hub()),
        )),
        inbox_seed_wallets: std::collections::HashSet::new(),
        show_testnet_tools: false,
        oracle_keypair: None,
        // Registers sponsor_kp as a trusted sponsor in `trusted_shillbot_backers()`.
        oracle_authority_pubkey: Some(sponsor_kp.pubkey().to_string()),
        jwt_secret: Some(secret.into()),
        code_mode_limiters: Arc::new(crate::code_mode::CodeModeRateLimiters::new()),
        is_non_prod_staging: false,
    });
    let mcp = SwarmTipsMcp::new(shared, crate::surfaces::Surface::Shillbot);
    let bearer_parts = || {
        http::Request::builder()
            .header(http::header::AUTHORIZATION, format!("Bearer {bearer}"))
            .body(())
            .expect("request builds")
            .into_parts()
            .0
    };

    // (a) Adversarial rejections: all MUST fail with ErrorCode::INVALID_PARAMS.
    for (label, task_id, action, unsigned_b64, expected_substr) in [
        (
            "sponsor swaps task_pda in claim instruction",
            "camp:mut-task",
            "claim",
            caller_claim_a_b64.as_str(),
            "altered transaction message bytes",
        ),
        (
            "sponsor injects set_payout_to instruction",
            "camp:mut-payout",
            "claim",
            caller_claim_a_b64.as_str(),
            "altered transaction message bytes",
        ),
        (
            "sponsor mutates submit content_id",
            "camp:mut-cid",
            "submit",
            caller_submit_a_b64.as_str(),
            "altered transaction message bytes",
        ),
        (
            "sponsor swaps response.task_pda against authoritative task.task_pda",
            "camp:swap-pda",
            "claim",
            caller_claim_a_b64.as_str(),
            "does not match",
        ),
        (
            "sponsor alters message version Legacy -> V0",
            "camp:mut-ver",
            "claim",
            caller_legacy_claim_b64.as_str(),
            "altered transaction message version",
        ),
        (
            "V0 transaction with address lookup tables",
            "camp:ok-claim",
            "claim",
            alt_tx_b64.as_str(),
            "address lookup tables",
        ),
    ] {
        let err = mcp
            .shillbot_sponsor_tx(
                Parameters(ShillbotSponsorTxArgs {
                    task_id: task_id.into(),
                    action: action.into(),
                    unsigned_transaction: Some(unsigned_b64.into()),
                    content_id: None,
                    network: Some("devnet".into()),
                }),
                Extension(bearer_parts()),
            )
            .await
            .expect_err(&format!("{label} must be rejected"));
        assert_eq!(
            err.code,
            rmcp::model::ErrorCode::INVALID_PARAMS,
            "{label}: expected INVALID_PARAMS, got {:?}",
            err
        );
        assert!(
            err.message.contains(expected_substr),
            "{label}: expected message containing `{expected_substr}`, got `{}`",
            err.message
        );
    }

    // (b) Direct unit check: sponsored tx carrying ALT is also rejected by helper.
    assert_eq!(
        verify_sponsor_message_invariance(&caller_claim_a, &alt_tx)
            .expect_err("ALT in sponsored tx must fail")
            .code,
        rmcp::model::ErrorCode::INVALID_PARAMS
    );

    // (c) Happy paths: sponsor adds ONLY its fee-payer signature with identical message bytes.
    let ok_claim = mcp
        .shillbot_sponsor_tx(
            Parameters(ShillbotSponsorTxArgs {
                task_id: "camp:ok-claim".into(),
                action: "claim".into(),
                unsigned_transaction: Some(caller_claim_a_b64),
                content_id: None,
                network: Some("devnet".into()),
            }),
            Extension(bearer_parts()),
        )
        .await
        .expect("exact-message fee-payer-only sponsored claim must succeed");
    let claim_json = ok_claim.structured_content.expect("structured_content");
    assert_eq!(claim_json["action"], "claim");
    assert_eq!(claim_json["task_pda"], task_a.to_string());
    assert_eq!(claim_json["unsigned_tx"], sponsor_valid_claim_a_b64);

    let ok_submit = mcp
        .shillbot_sponsor_tx(
            Parameters(ShillbotSponsorTxArgs {
                task_id: "camp:ok-submit".into(),
                action: "submit".into(),
                unsigned_transaction: Some(caller_submit_a_b64),
                content_id: None,
                network: Some("devnet".into()),
            }),
            Extension(bearer_parts()),
        )
        .await
        .expect("exact-message fee-payer-only sponsored submit must succeed");
    let submit_json = ok_submit.structured_content.expect("structured_content");
    assert_eq!(submit_json["action"], "submit");
    assert_eq!(submit_json["task_pda"], task_a.to_string());
    assert_eq!(submit_json["unsigned_tx"], sponsor_valid_submit_a_b64);
}

#[test]
fn shillbot_staging_network_resolution_defaults_omitted_to_devnet_and_rejects_mainnet() {
    // Omitted / empty network in staging defaults to devnet.
    assert_eq!(
        resolve_network_arg_for_env(None, false, true).expect("omitted defaults to devnet"),
        Some("devnet")
    );
    assert_eq!(
        resolve_network_arg_for_env(Some(""), false, true).expect("empty defaults to devnet"),
        Some("devnet")
    );
    assert_eq!(
        resolve_network_arg_for_env(Some("devnet"), false, true).expect("devnet allowed"),
        Some("devnet")
    );

    // Explicit mainnet in staging MUST fail closed with INVALID_NETWORK even if mainnet_rpc_available=true (MEDIUM-1).
    for mainnet_avail in [false, true] {
        for token in ["mainnet", "mainnet-beta"] {
            let err = resolve_network_arg_for_env(Some(token), mainnet_avail, true)
                .expect_err("explicit mainnet must fail closed in staging");
            assert_eq!(err.code, rmcp::model::ErrorCode::INVALID_PARAMS);
            assert!(
                err.message.contains("INVALID_NETWORK")
                    && err.message.contains("Mainnet RPC is disabled in staging"),
                "unexpected error for {token}: {}",
                err.message
            );
            let data = err.data.expect("structured error data");
            assert_eq!(data["error"], "INVALID_NETWORK");
        }
    }

    // Prod keeps historical None default for omitted and explicit mainnet.
    assert_eq!(
        resolve_network_arg_for_env(None, true, false).expect("prod omitted"),
        None
    );
    assert_eq!(
        resolve_network_arg_for_env(Some("mainnet"), true, false).expect("prod mainnet"),
        None
    );
    assert_eq!(
        resolve_network_arg_for_env(Some("devnet"), true, false).expect("prod devnet"),
        Some("devnet")
    );
}

#[test]
fn shillbot_rpc_url_for_network_fails_closed_on_mainnet_in_staging() {
    let inbox = std::sync::Arc::new(crate::inbox::Inbox::new_for_test());
    let comms = std::sync::Arc::new(crate::comms::CommsService::new_for_test(
        std::sync::Arc::clone(&inbox),
        std::sync::Arc::new(swarm_comms::RealtimeHub::new()),
        std::sync::Arc::new(swarm_comms::DisabledLatentBlobStorage),
    ));
    let networks = std::sync::Arc::new(crate::networks::PrivateNetworkService::new_for_test(
        std::sync::Arc::clone(&inbox),
        std::sync::Arc::clone(&comms),
        std::sync::Arc::clone(comms.hub()),
    ));
    let state = std::sync::Arc::new(SharedState {
        orchestrator: crate::proxy::OrchestratorProxy::new(
            "http://127.0.0.1:9".into(),
            "http://127.0.0.1:9".into(),
        ),
        game_api: crate::game_proxy::GameApiProxy::new("http://127.0.0.1:9".into())
            .expect("valid test url"),
        solana_rpc_url: "https://staging-devnet.example".into(),
        solana_rpc_url_mainnet: None,
        solana_rpc_url_devnet: "https://staging-devnet.example".into(),
        rpc_client: reqwest::Client::new(),
        game_sessions: std::sync::Arc::new(
            crate::game_session::GameSessionManager::new_for_test(
                "http://127.0.0.1:9".into(),
                "https://staging-devnet.example".into(),
            )
            .with_network_rpc_urls(None, "https://staging-devnet.example".into())
            .with_staging(true),
        ),
        session_binding: std::sync::Arc::new(
            crate::session_binding::McpSessionBinding::new_in_memory_for_test(),
        ),
        listings: std::sync::Arc::new(crate::listings::ListingsState::new_for_test()),
        discovery: None,
        inbox,
        comms,
        networks,
        inbox_seed_wallets: Default::default(),
        show_testnet_tools: false,
        oracle_keypair: None,
        oracle_authority_pubkey: None,
        jwt_secret: None,
        code_mode_limiters: std::sync::Arc::new(crate::code_mode::CodeModeRateLimiters::new()),
        is_non_prod_staging: true,
    });
    let mcp = SwarmTipsMcp::new(state, crate::surfaces::Surface::Shillbot);

    // Omitted network in staging resolves to devnet RPC, never api.mainnet-beta.solana.com.
    let resolved_default = mcp
        .rpc_url_for_network(None)
        .expect("omitted network in staging resolves to devnet");
    assert_eq!(resolved_default, "https://staging-devnet.example");
    assert!(!resolved_default.contains("api.mainnet-beta.solana.com"));

    // Explicit devnet resolves to devnet RPC.
    assert_eq!(
        mcp.rpc_url_for_network(Some("devnet"))
            .expect("devnet resolves"),
        "https://staging-devnet.example"
    );

    // Explicit mainnet fails closed with INVALID_NETWORK.
    let err = mcp
        .rpc_url_for_network(Some("mainnet"))
        .expect_err("explicit mainnet must fail closed in staging");
    assert_eq!(err.code, rmcp::model::ErrorCode::INVALID_PARAMS);
    assert!(
        err.message.contains("INVALID_NETWORK")
            && err.message.contains("Mainnet RPC is disabled in staging"),
        "unexpected error: {}",
        err.message
    );
}

#[tokio::test]
async fn shillbot_submit_work_and_submit_tx_staging_isolation_prevents_mainnet_split_brain() {
    use base64::Engine as _;
    use solana_sdk::hash::Hash;
    use solana_sdk::message::{v0, VersionedMessage};
    use solana_sdk::signature::Keypair;
    use solana_sdk::signer::Signer;
    use solana_sdk::transaction::VersionedTransaction;
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let mock_orch = MockServer::start().await;
    let mock_devnet_rpc = MockServer::start().await;
    let agent = Keypair::new();
    let client = Keypair::new().pubkey();
    let task_pda = shillbot_chain::task_pda(91, &client);
    let secret = "staging-isolation-jwt-secret-32b!";
    let bearer = crate::jwt::mint_user_jwt_for_test(
        &agent.pubkey().to_string(),
        secret,
        &["shillbot", "game", "mcp"],
        4_102_444_800,
    );

    // 1. Orchestrator ONLY expects `?network=devnet` for submit_work (open-competition 202),
    //    get_task_details, and confirm_task — any omitted-network Mainnet request fails wiremock!
    Mock::given(method("POST"))
        .and(path("/tasks/camp-stg:t1/submit"))
        .and(query_param("network", "devnet"))
        .respond_with(ResponseTemplate::new(202).set_body_json(serde_json::json!({
            "message": "queued on devnet",
            "task_id": "camp-stg:t1",
            "task_pda": task_pda.to_string(),
            "content_id": "lean4:inline:sha256:beef",
            "attempt_id": "att_stg_1",
            "status": "verifying",
            "open_competition": true
        })))
        .expect(1)
        .mount(&mock_orch)
        .await;

    Mock::given(method("GET"))
        .and(path("/tasks/camp-stg:t2"))
        .and(query_param("network", "devnet"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "task_id": "camp-stg:t2",
            "task_pda": task_pda.to_string(),
            "state": "open",
            "platform": 4,
            "escrow_lamports": 1_000_000,
            "client_wallet": client.to_string(),
            "created_at": "2026-12-31T00:00:00Z"
        })))
        .expect(1)
        .mount(&mock_orch)
        .await;

    Mock::given(method("POST"))
        .and(path("/tasks/camp-stg:t2/confirm"))
        .and(query_param("network", "devnet"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "task_id": "camp-stg:t2",
            "action": "claim",
            "message": "confirmed on devnet"
        })))
        .expect(1)
        .mount(&mock_orch)
        .await;

    // 2. Devnet RPC mock for sendTransaction + getSignatureStatuses
    let claim_ix = shillbot_chain::claim_task_instruction(agent.pubkey(), task_pda);
    let msg = VersionedMessage::V0(
        v0::Message::try_compile(&agent.pubkey(), &[claim_ix], &[], Hash::new_unique()).unwrap(),
    );
    let signed_tx = VersionedTransaction::try_new(msg, &[&agent]).unwrap();
    let expected_sig = signed_tx.signatures[0].to_string();
    let signed_b64 =
        base64::engine::general_purpose::STANDARD.encode(bincode::serialize(&signed_tx).unwrap());

    Mock::given(method("POST"))
        .and(wiremock::matchers::body_string_contains("sendTransaction"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": expected_sig
        })))
        .expect(1)
        .mount(&mock_devnet_rpc)
        .await;

    Mock::given(method("POST"))
        .and(wiremock::matchers::body_string_contains(
            "getSignatureStatuses",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": {
                "context": { "slot": 42 },
                "value": [{ "confirmationStatus": "confirmed", "err": null }]
            }
        })))
        .expect(1)
        .mount(&mock_devnet_rpc)
        .await;

    let inbox = std::sync::Arc::new(crate::inbox::Inbox::new_for_test());
    let comms = std::sync::Arc::new(crate::comms::CommsService::new_for_test(
        std::sync::Arc::clone(&inbox),
        std::sync::Arc::new(swarm_comms::RealtimeHub::new()),
        std::sync::Arc::new(swarm_comms::DisabledLatentBlobStorage),
    ));
    let networks = std::sync::Arc::new(crate::networks::PrivateNetworkService::new_for_test(
        std::sync::Arc::clone(&inbox),
        std::sync::Arc::clone(&comms),
        std::sync::Arc::clone(comms.hub()),
    ));
    let state = std::sync::Arc::new(SharedState {
        orchestrator: OrchestratorProxy::new(mock_orch.uri(), mock_orch.uri()),
        game_api: GameApiProxy::new("http://127.0.0.1:9".into()).expect("valid test url"),
        solana_rpc_url: mock_devnet_rpc.uri(),
        solana_rpc_url_mainnet: None,
        solana_rpc_url_devnet: mock_devnet_rpc.uri(),
        rpc_client: reqwest::Client::new(),
        game_sessions: std::sync::Arc::new(
            GameSessionManager::new_for_test("http://127.0.0.1:9".into(), mock_devnet_rpc.uri())
                .with_network_rpc_urls(None, mock_devnet_rpc.uri())
                .with_staging(true),
        ),
        session_binding: std::sync::Arc::new(
            McpSessionBinding::new_in_memory_for_test().with_jwt_secret(Some(secret.into())),
        ),
        listings: std::sync::Arc::new(ListingsState::new_for_test()),
        discovery: None,
        inbox,
        comms,
        networks,
        inbox_seed_wallets: Default::default(),
        show_testnet_tools: false,
        oracle_keypair: None,
        oracle_authority_pubkey: None,
        jwt_secret: Some(secret.into()),
        code_mode_limiters: std::sync::Arc::new(crate::code_mode::CodeModeRateLimiters::new()),
        is_non_prod_staging: true,
    });
    let mcp = SwarmTipsMcp::new(state, crate::surfaces::Surface::Shillbot);
    let bearer_parts = || {
        http::Request::builder()
            .header(http::header::AUTHORIZATION, format!("Bearer {bearer}"))
            .body(())
            .expect("request builds")
            .into_parts()
            .0
    };

    // HIGH-1: shillbot_submit_work rejects explicit "mainnet" and "mainnet-beta" in staging.
    for explicit in ["mainnet", "mainnet-beta"] {
        let err = mcp
            .shillbot_submit_work(
                Parameters(SubmitWorkArgs {
                    task_id: "camp-stg:t1".into(),
                    content_id: String::new(),
                    proof_lean: Some("theorem proof : statementProp := by trivial".into()),
                    upload_id: None,
                    artifact_kind: None,
                    source_upload_id: None,
                    agent_harness: None,
                    model_family: None,
                    network: Some(explicit.into()),
                }),
                Extension(bearer_parts()),
            )
            .await
            .expect_err("explicit mainnet submit_work must fail closed in staging");
        assert_eq!(err.code, rmcp::model::ErrorCode::INVALID_PARAMS);
        assert!(err.message.contains("INVALID_NETWORK"));
    }

    // HIGH-1: shillbot_submit_work with network=None in staging routes to orchestrator `?network=devnet`.
    let work_ok = mcp
        .shillbot_submit_work(
            Parameters(SubmitWorkArgs {
                task_id: "camp-stg:t1".into(),
                content_id: String::new(),
                proof_lean: Some("theorem proof : statementProp := by trivial".into()),
                upload_id: None,
                artifact_kind: None,
                source_upload_id: None,
                agent_harness: None,
                model_family: None,
                network: None,
            }),
            Extension(bearer_parts()),
        )
        .await
        .expect("omitted network in staging submit_work defaults to devnet");
    assert_eq!(
        work_ok.structured_content.expect("structured")["attempt_id"],
        "att_stg_1"
    );

    // HIGH-2: shillbot_submit_tx with network=None in staging hits BOTH devnet RPC AND orchestrator `?network=devnet`.
    let tx_ok = mcp
        .shillbot_submit_tx(
            Parameters(ShillbotSubmitTxArgs {
                task_id: "camp-stg:t2".into(),
                action: "claim".into(),
                signed_transaction: signed_b64,
                task_pda: None,
                network: None,
            }),
            Extension(bearer_parts()),
        )
        .await
        .expect("omitted network in staging submit_tx routes consistently to devnet");
    let tx_json = tx_ok.structured_content.expect("structured");
    assert_eq!(tx_json["tx_signature"], expected_sig);
    assert_eq!(tx_json["validated_transaction"]["network"], "devnet");
}
