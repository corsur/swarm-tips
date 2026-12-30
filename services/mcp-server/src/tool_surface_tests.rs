//! Guards over the generated tool surface — the JSON agents actually receive
//! from `tools/list` plus the `initialize` INSTRUCTIONS blob.
//!
//! The older inventory tests in `server.rs` assert cardinality only; a change
//! that rewrites every description and schema passes them untouched. These
//! tests close that gap:
//!
//!   snapshot   — full surface diffed against a committed JSON file
//!   manifest   — exact sorted name lists (readable diff on add/remove/rename)
//!   budget     — chars/4 token ratchet, total + per-description
//!   lints      — schema-title collisions, dangling tool references,
//!                [READ] ⇔ read_only_hint coherence, INSTRUCTIONS parity
//!
//! Ratchets hold the CURRENT surface as the ceiling; the Phase-3 trim tightens
//! them (total → 8_800, per-description → 200, allowlists → empty).

use crate::capabilities::{McpProfile, McpProfileSelection};
use crate::server::{
    filter_callable_tools_for_surface, filter_tools_for_surface, filter_tools_for_surface_profile,
    SwarmTipsMcp,
};
use crate::surfaces::Surface;
use rmcp::model::Tool;
use std::collections::{BTreeMap, BTreeSet};

const SNAPSHOT_PATH: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tool-surface.snapshot.json");

/// Total budget for the default-visible surface: serialized tools + the
/// INSTRUCTIONS blob, estimated at chars/4. Ratchet — lower it, never raise
/// it. chars/4 overestimates vs a real tokenizer by ~1.37x (18.3k here was
/// 13.3k tiktoken live). History:
/// 18_400 pre-trim → 15_650 after Phase-3 trim → 14_000 after Wave-C
/// description compaction → 11_500 after moving legacy/network tools to
/// `DEFAULT_LIST_HIDDEN_TOOLS` → 6_800 after Wave 2 stateless `/mcp/p/{profile}`
/// lean defaults (26 Swarm / 25 Shillbot / 10 Game default tools; all 61/27/39
/// remain callable by exact name on `/mcp`, discoverable on `/mcp/code`, and
/// listed under `/mcp/p/all` and vertical profiles).
const TOTAL_TOKEN_RATCHET: usize = 6_800;

/// Per-description budget for NEW tools (the v4 audit cap that
/// scripts/e2e/mcp-initialize.sh also enforces live).
const DESCRIPTION_TOKEN_CAP: usize = 200;

fn approx_tokens(s: &str) -> usize {
    s.len().div_ceil(4)
}

fn all_tools() -> Vec<Tool> {
    let mut tools = SwarmTipsMcp::declared_tools();
    tools.sort_by(|a, b| a.name.cmp(&b.name));
    tools
}

fn visible_tools(surface: Surface) -> Vec<Tool> {
    filter_tools_for_surface(all_tools(), surface, false)
}

fn tool_json(tool: &Tool) -> serde_json::Value {
    serde_json::to_value(tool).expect("Tool serializes")
}

fn surface_json() -> serde_json::Value {
    serde_json::Value::Array(all_tools().iter().map(tool_json).collect())
}

// -- snapshot ---------------------------------------------------------------

/// The full declared surface — hidden ones are callable and
/// ship to clients with SHOW_TESTNET_TOOLS) against the committed snapshot.
/// Regenerate deliberately with:
///   UPDATE_TOOL_SNAPSHOT=1 cargo test -p mcp-server tool_surface
#[test]
fn tool_surface_matches_committed_snapshot() {
    let current = surface_json();
    if std::env::var("UPDATE_TOOL_SNAPSHOT").is_ok() {
        let pretty = serde_json::to_string_pretty(&current).expect("serialize snapshot");
        std::fs::write(SNAPSHOT_PATH, pretty + "\n").expect("write snapshot");
        if let Ok(path) = std::env::var("MCP_REFERENCE_EXPORT_PATH") {
            let reference = serde_json::json!({
                "fetchedAt": chrono::Utc::now().to_rfc3339(),
                "instructions": crate::instructions::for_surface(Surface::Swarm),
                "tools": filter_tools_for_surface_profile(
                    all_tools(),
                    Surface::Swarm,
                    &McpProfileSelection::all(),
                    false,
                )
                .iter()
                .map(tool_json)
                .collect::<Vec<_>>()
            });
            std::fs::write(
                path,
                serde_json::to_string_pretty(&reference).unwrap() + "\n",
            )
            .expect("export staged reference");
        }
        if let Ok(code_path) = std::env::var("MCP_CODE_REFERENCE_EXPORT_PATH") {
            let code_reference = serde_json::json!({
                "fetchedAt": chrono::Utc::now().to_rfc3339(),
                "endpoint": "/mcp/code",
                "instructions": crate::instructions::for_code_mode(Surface::Swarm),
                "tools": crate::code_mode::code_mode_tools().iter().map(tool_json).collect::<Vec<_>>()
            });
            std::fs::write(
                code_path,
                serde_json::to_string_pretty(&code_reference).unwrap() + "\n",
            )
            .expect("export staged code-mode reference");
        }
        return;
    }
    let committed: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(SNAPSHOT_PATH).expect(
            "tool-surface.snapshot.json missing — generate it with \
             UPDATE_TOOL_SNAPSHOT=1 cargo test -p mcp-server tool_surface",
        ))
        .expect("snapshot parses");

    // Diff per tool name so a failure names the tools, not a 90KB blob.
    let by_name = |v: &serde_json::Value| -> BTreeMap<String, serde_json::Value> {
        v.as_array()
            .expect("snapshot is an array")
            .iter()
            .map(|t| {
                (
                    t["name"].as_str().expect("tool has a name").to_string(),
                    t.clone(),
                )
            })
            .collect()
    };
    let old = by_name(&committed);
    let new = by_name(&current);

    let old_names: BTreeSet<_> = old.keys().collect();
    let new_names: BTreeSet<_> = new.keys().collect();
    let added: Vec<_> = new_names.difference(&old_names).collect();
    let removed: Vec<_> = old_names.difference(&new_names).collect();
    let changed: Vec<_> = old
        .iter()
        .filter(|(name, v)| new.get(*name).is_some_and(|n| n != *v))
        .map(|(name, _)| name.clone())
        .collect();

    assert!(
        added.is_empty() && removed.is_empty() && changed.is_empty(),
        "tool surface drifted from the committed snapshot.\n  added: {added:?}\n  \
         removed: {removed:?}\n  changed: {changed:?}\nIf intentional, regenerate with \
         UPDATE_TOOL_SNAPSHOT=1 cargo test -p mcp-server tool_surface (and update the \
         count-bearing prose the server.rs inventory test names)."
    );
}

// -- name manifest ----------------------------------------------------------

/// Exact sorted name lists for default `/mcp` `tools/list` on each host.
/// Unlike the integer counts in server.rs, a diff here NAMES the tool that
/// appeared/vanished/renamed.
#[test]
fn tool_name_manifest_is_exact() {
    const SWARM: &[&str] = &[
        "agent_ack_message_ids",
        "agent_list_messages",
        "agent_mute_thread",
        "agent_open_messages",
        "agent_profile",
        "agent_reputation_leaderboard",
        "agent_respond_handshake",
        "agent_send_message",
        "agent_trust_score",
        "agent_verify_wallet",
        "discover_opportunities",
        "list_earning_opportunities",
        "list_related_servers",
        "register_wallet",
        "search_mcp_servers",
        "shillbot_check_earnings",
        "shillbot_claim_task",
        "shillbot_complete_task",
        "shillbot_confirm_tx",
        "shillbot_finalize_task",
        "shillbot_get_task_details",
        "shillbot_list_available_tasks",
        "shillbot_preflight_task",
        "shillbot_submit_tx",
        "shillbot_submit_work",
        "shillbot_verify_task",
    ];
    const SHILLBOT: &[&str] = &[
        "agent_verify_wallet",
        "check_video_status",
        "generate_video",
        "list_related_servers",
        "register_wallet",
        "shillbot_approve_task",
        "shillbot_check_earnings",
        "shillbot_claim_task",
        "shillbot_complete_task",
        "shillbot_confirm_tx",
        "shillbot_create_campaign",
        "shillbot_dm_subcontract",
        "shillbot_finalize_task",
        "shillbot_find_specialists",
        "shillbot_get_attestation",
        "shillbot_get_task_details",
        "shillbot_list_available_tasks",
        "shillbot_list_pending_approval",
        "shillbot_list_sub_bounties",
        "shillbot_post_sublemma",
        "shillbot_preflight_task",
        "shillbot_reject_task",
        "shillbot_submit_tx",
        "shillbot_submit_work",
        "shillbot_verify_task",
    ];
    const GAME: &[&str] = &[
        "agent_verify_wallet",
        "game_get_leaderboard",
        "list_related_servers",
        "mp_behavior_index",
        "mp_table_act",
        "mp_table_info",
        "mp_table_join",
        "mp_table_poll",
        "mp_table_replay",
        "register_wallet",
    ];

    for (surface, expected) in [
        (Surface::Swarm, SWARM),
        (Surface::Shillbot, SHILLBOT),
        (Surface::Game, GAME),
    ] {
        let listed = visible_tools(surface);
        let names: Vec<&str> = listed.iter().map(|t| t.name.as_ref()).collect();
        assert_eq!(names, expected, "{} default tool names", surface.host());
    }

    let unregistered: Vec<_> = all_tools()
        .iter()
        .filter(|t| crate::capabilities::capability(t.name.as_ref()).is_none())
        .map(|t| t.name.to_string())
        .collect();
    assert!(
        unregistered.is_empty(),
        "tools missing registry metadata: {unregistered:?}"
    );
}

/// Exact cardinality & membership checks for every stateless vertical profile
/// across all 3 hosts (plus multi-profile composition).
#[test]
fn surface_profile_tool_counts_and_compositions_are_exact() {
    let tools = all_tools();
    let count_for = |surface: Surface, profile: &McpProfileSelection| -> usize {
        filter_tools_for_surface_profile(tools.clone(), surface, profile, false).len()
    };

    // Swarm profiles
    assert_eq!(
        count_for(Surface::Swarm, &McpProfileSelection::default()),
        26
    );
    assert_eq!(
        count_for(
            Surface::Swarm,
            &McpProfileSelection::single(McpProfile::Core)
        ),
        26
    );
    assert_eq!(
        count_for(
            Surface::Swarm,
            &McpProfileSelection::single(McpProfile::Earn)
        ),
        24
    );
    assert_eq!(
        count_for(
            Surface::Swarm,
            &McpProfileSelection::single(McpProfile::Client)
        ),
        17
    );
    assert_eq!(
        count_for(
            Surface::Swarm,
            &McpProfileSelection::single(McpProfile::Comms)
        ),
        20
    );
    assert_eq!(
        count_for(
            Surface::Swarm,
            &McpProfileSelection::single(McpProfile::Networks)
        ),
        10
    );
    assert_eq!(count_for(Surface::Swarm, &McpProfileSelection::all()), 65);

    // Comma-composed union: earn (24) U comms (20), overlap is Auth (2) => 42
    let earn_comms = McpProfileSelection::parse("earn,comms", Surface::Swarm).unwrap();
    assert_eq!(count_for(Surface::Swarm, &earn_comms), 42);

    // Game profiles
    assert_eq!(
        count_for(Surface::Game, &McpProfileSelection::default()),
        10
    );
    assert_eq!(
        count_for(
            Surface::Game,
            &McpProfileSelection::single(McpProfile::Dilemma)
        ),
        10
    );
    assert_eq!(
        count_for(
            Surface::Game,
            &McpProfileSelection::single(McpProfile::Duel)
        ),
        19
    );
    assert_eq!(
        count_for(
            Surface::Game,
            &McpProfileSelection::single(McpProfile::Xchain)
        ),
        17
    );
    assert_eq!(count_for(Surface::Game, &McpProfileSelection::all()), 39);

    // Shillbot profiles
    assert_eq!(
        count_for(Surface::Shillbot, &McpProfileSelection::default()),
        25
    );
    assert_eq!(
        count_for(
            Surface::Shillbot,
            &McpProfileSelection::single(McpProfile::Earn)
        ),
        21
    );
    assert_eq!(
        count_for(
            Surface::Shillbot,
            &McpProfileSelection::single(McpProfile::Client)
        ),
        15
    );
    assert_eq!(
        count_for(
            Surface::Shillbot,
            &McpProfileSelection::single(McpProfile::Shorts)
        ),
        5
    );
    assert_eq!(
        count_for(Surface::Shillbot, &McpProfileSelection::all()),
        31
    );

    // `all` on every surface matches `filter_callable_tools_for_surface` identically
    for surface in Surface::ALL {
        let all_profile_names: Vec<String> = filter_tools_for_surface_profile(
            tools.clone(),
            surface,
            &McpProfileSelection::all(),
            false,
        )
        .into_iter()
        .map(|t| t.name.to_string())
        .collect();
        let callable_names: Vec<String> =
            filter_callable_tools_for_surface(tools.clone(), surface, false)
                .into_iter()
                .map(|t| t.name.to_string())
                .collect();
        assert_eq!(
            all_profile_names,
            callable_names,
            "/mcp/p/all must match callable_on_surface on {}",
            surface.host()
        );
    }
}

/// Every default-visible tool description and server instruction blob must
/// NEVER drop an unexplained dangling tool reference to a tool moved to a
/// vertical profile or sibling host. If a default-visible tool or instruction
/// mentions a non-default tool by name, the surrounding phrase must point the
/// agent to its profile (`/mcp/p/...` or `/mcp/code`) or owning host surface.
#[test]
fn default_visible_descriptions_and_instructions_have_no_unexplained_dangling_tool_references() {
    let declared_names: BTreeSet<String> = all_tools()
        .into_iter()
        .map(|t| t.name.to_string())
        .collect();

    let mut unexplained = Vec::new();
    for surface in Surface::ALL {
        let default_tools = visible_tools(surface);
        let default_names: BTreeSet<String> =
            default_tools.iter().map(|t| t.name.to_string()).collect();

        let mut sources: Vec<(String, String)> = default_tools
            .iter()
            .map(|t| {
                (
                    format!("{} tool `{}`", surface.host(), t.name),
                    t.description.as_deref().unwrap_or_default().to_string(),
                )
            })
            .collect();
        sources.push((
            format!("{} instructions", surface.host()),
            crate::instructions::for_surface(surface),
        ));

        for (origin, text) in sources {
            let bytes = text.as_bytes();
            let mut idx = 0usize;
            while idx < bytes.len() {
                if bytes[idx].is_ascii_alphanumeric() || bytes[idx] == b'_' {
                    let start = idx;
                    while idx < bytes.len()
                        && (bytes[idx].is_ascii_alphanumeric() || bytes[idx] == b'_')
                    {
                        idx = idx.saturating_add(1);
                    }
                    let word = &text[start..idx];
                    if declared_names.contains(word) && !default_names.contains(word) {
                        let tail_end =
                            text.ceil_char_boundary(idx.saturating_add(48).min(text.len()));
                        let tail = &text[idx..tail_end];
                        let same_host =
                            crate::capabilities::callable_on_surface(word, surface, false);
                        let explained = if same_host {
                            tail.contains("/mcp/p/") || tail.contains("/mcp/code")
                        } else {
                            tail.contains("(Swarm)")
                                || tail.contains("(Shillbot)")
                                || tail.contains("(Game")
                                || tail.contains("/mcp/p/")
                        };
                        if !explained {
                            unexplained.push(format!(
                                "{origin} references non-default tool `{word}` without profile/host pointer (followed by {tail:?})"
                            ));
                        }
                    }
                } else {
                    idx = idx.saturating_add(1);
                }
            }
        }
    }

    assert!(
        unexplained.is_empty(),
        "unexplained dangling tool references in default surfaces:\n{}",
        unexplained.join("\n")
    );
}

// -- token budget -----------------------------------------------------------

/// What one agent pays per connection: every visible tool's serialized JSON
/// plus INSTRUCTIONS, at the chars/4 estimate the live e2e uses.
#[test]
fn visible_surface_fits_the_token_ratchet() {
    for surface in [Surface::Swarm, Surface::Shillbot, Surface::Game] {
        let tools_chars: usize = visible_tools(surface)
            .iter()
            .map(|t| {
                serde_json::to_string(&tool_json(t))
                    .expect("serialize")
                    .len()
            })
            .sum();
        let instructions = crate::instructions::for_surface(surface);
        let total = tools_chars.div_ceil(4) + approx_tokens(&instructions);
        assert!(
            total <= TOTAL_TOKEN_RATCHET,
            "{} surface is ~{total} tokens (ratchet {TOTAL_TOKEN_RATCHET})",
            surface.host()
        );
    }
}

/// Per-description cap. Known oversized descriptions are grandfathered at
/// their current size — they may shrink, never grow; new tools get 200.
#[test]
fn descriptions_fit_their_caps() {
    // All declared tool descriptions now fit under DESCRIPTION_TOKEN_CAP (200).
    let grandfathered: BTreeMap<&str, usize> = BTreeMap::new();

    let mut violations = Vec::new();
    for tool in all_tools() {
        let name: &str = tool.name.as_ref();
        let desc = tool.description.as_deref().unwrap_or_default();
        let tokens = approx_tokens(desc);
        let cap = grandfathered
            .get(name)
            .copied()
            .unwrap_or(DESCRIPTION_TOKEN_CAP);
        if tokens > cap {
            violations.push(format!("{name}: ~{tokens} tokens (cap {cap})"));
        }
    }
    assert!(
        violations.is_empty(),
        "descriptions over budget (grandfathered caps shrink, never grow):\n{}",
        violations.join("\n")
    );
}

// -- lints ------------------------------------------------------------------

/// Every input schema publishes a `title` (the Rust struct name by default).
/// Shared arg structs give six different tools the same title — actively
/// misleading for `shillbot_finalize_task` wearing "ClaimTaskArgs". Known
/// collisions are frozen here; Phase 3 splits the structs and empties this.
#[test]
fn schema_title_collisions_do_not_grow() {
    let mut by_title: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for tool in all_tools() {
        let json = tool_json(&tool);
        // Argless tools share an untitled empty schema — nothing misleading
        // to collide on. The lint targets tools that actually take input.
        let has_properties = json["inputSchema"]["properties"]
            .as_object()
            .is_some_and(|p| !p.is_empty());
        if !has_properties {
            continue;
        }
        let title = json["inputSchema"]["title"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        // `rmcp >= 1.8` strips top-level wrapper-type `title` from every tool
        // `inputSchema`; only check collisions among explicit non-empty titles.
        if title.is_empty() {
            continue;
        }
        by_title
            .entry(title)
            .or_default()
            .push(tool.name.to_string());
    }
    let collisions: Vec<_> = by_title
        .iter()
        .filter(|(_, tools)| tools.len() > 1)
        .collect();
    assert!(
        collisions.is_empty(),
        "schema-title collisions (give each tool's arg struct its own title): {collisions:?}"
    );
}

/// Every plain `network` selector tells the SAME story. The bespoke
/// exceptions are tools where the field genuinely does more, and only those.
#[test]
fn network_arg_docs_are_canonical() {
    let bespoke: BTreeSet<&str> = [
        "game_find_match",          // names the PDAs the read targets
        "game_submit_tx",           // BlockhashNotFound broadcast semantics
        "shillbot_submit_tx",       // broadcast + confirm routing semantics
        "shillbot_get_attestation", // 409 on mismatched network
    ]
    .into_iter()
    .collect();

    let mut off_script = Vec::new();
    for tool in all_tools() {
        if bespoke.contains(tool.name.as_ref()) {
            continue;
        }
        let json = tool_json(&tool);
        let Some(desc) = json["inputSchema"]["properties"]["network"]["description"].as_str()
        else {
            continue;
        };
        if desc != crate::server::NETWORK_ARG_DOC {
            off_script.push(format!("{}: {desc:?}", tool.name));
        }
    }
    assert!(
        off_script.is_empty(),
        "network arg docs diverged from NETWORK_ARG_DOC (one concept, one \
         explanation — add a bespoke entry only if the field does more):\n{}",
        off_script.join("\n")
    );
}

/// A description that names another tool must name a tool that exists —
/// pointer rot ("use list_available_tasks") sends agents to a 404.
#[test]
fn tool_references_in_descriptions_resolve() {
    let names: BTreeSet<String> = all_tools().iter().map(|t| t.name.to_string()).collect();
    let prefixes = [
        "game_",
        "mp_",
        "shillbot_",
        "xchain_",
        "agent_",
        "topic_",
        "register_",
        "generate_",
        "check_",
        "query_",
        "list_",
        "discover_",
        "search_",
        "get_",
        "delete_",
    ];
    // Identifier-shaped words that legitimately are not tool names.
    let allow: BTreeSet<&str> = [
        "register_wallet_evm", // log event named in prose
        "get_messages",        // shorthand for the agent_/game_ pair
        "game_id",             // field name, not a tool
        "game_invite",         // topic-post intent value
        "xchain_build_",       // deliberate family-prefix mention (xchain_build_*)
    ]
    .into_iter()
    .collect();

    let mut dangling = Vec::new();
    for tool in all_tools() {
        let desc = tool.description.as_deref().unwrap_or_default();
        for word in desc
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .filter(|w| w.contains('_') && prefixes.iter().any(|p| w.starts_with(p)))
        {
            if !names.contains(word) && !allow.contains(word) {
                dangling.push(format!("{}: `{word}`", tool.name));
            }
        }
    }
    assert!(
        dangling.is_empty(),
        "descriptions reference undeclared tools:\n{}",
        dangling.join("\n")
    );
}

/// The cash-flow tag and the MCP annotation must agree: `[READ]` tools carry
/// read_only_hint=true and vice versa — agents trust both signals.
#[test]
fn read_tag_and_read_only_hint_agree() {
    let mut mismatches = Vec::new();
    for tool in all_tools() {
        let desc = tool.description.as_deref().unwrap_or_default();
        let tagged_read = desc.starts_with("[READ]");
        let hinted_read = tool
            .annotations
            .as_ref()
            .and_then(|a| a.read_only_hint)
            .unwrap_or(false);
        if tagged_read != hinted_read {
            mismatches.push(format!(
                "{}: [READ] tag={tagged_read}, read_only_hint={hinted_read}",
                tool.name
            ));
        }
    }
    assert!(
        mismatches.is_empty(),
        "cash-flow tag / read_only_hint disagree:\n{}",
        mismatches.join("\n")
    );
}

/// MCP's four safety hints have deliberately pessimistic defaults when
/// omitted. Publish every one explicitly so clients receive our audited
/// classification rather than having to infer behavior from prose.
#[test]
fn every_tool_has_complete_standard_annotations() {
    let mut incomplete = Vec::new();
    for tool in all_tools() {
        let Some(a) = tool.annotations.as_ref() else {
            incomplete.push(format!("{}: annotations missing", tool.name));
            continue;
        };
        let fields = [
            ("readOnlyHint", a.read_only_hint),
            ("destructiveHint", a.destructive_hint),
            ("idempotentHint", a.idempotent_hint),
            ("openWorldHint", a.open_world_hint),
        ];
        for (name, value) in fields {
            if value.is_none() {
                incomplete.push(format!("{}: {name} missing", tool.name));
            }
        }
        if a.read_only_hint == Some(true) && a.destructive_hint != Some(false) {
            incomplete.push(format!(
                "{}: read-only tool must set destructiveHint=false",
                tool.name
            ));
        }
    }
    assert!(
        incomplete.is_empty(),
        "incomplete MCP safety annotations:\n{}",
        incomplete.join("\n")
    );
}

/// INSTRUCTIONS parity: every visible tool is mentioned by name, and the
/// prose carries NO literal tool counts — seven different stale counts were
/// on disk across the doc surfaces before this rule; pointing at tools/list
/// is the only claim that can't rot. Runs pre-deploy.
#[test]
fn instructions_explain_workflows_without_broadcasting_related_hosts() {
    for surface in Surface::ALL {
        let instructions = crate::instructions::for_surface(surface);
        assert!(instructions.contains("tools/list"));
        assert!(instructions.contains("authoritative"));
        assert!(instructions.contains("list_related_servers"));
        for related in surface.related() {
            assert!(!instructions.contains(related.mcp_url()));
        }
        assert!(visible_tools(surface)
            .iter()
            .any(|t| t.name == "list_related_servers"));
        let directory = crate::surfaces::related_directory(surface);
        assert_eq!(directory["server"], surface.registry_name());
        assert_eq!(directory["related_servers"].as_array().unwrap().len(), 2);
        for (entry, related) in directory["related_servers"]
            .as_array()
            .unwrap()
            .iter()
            .zip(surface.related())
        {
            assert_eq!(entry["remotes"][0]["url"], related.mcp_url());
            assert!(entry["session_setup"]
                .as_str()
                .unwrap()
                .contains("Independent"));
        }
    }
    let instructions = crate::instructions::for_surface(Surface::Swarm);
    for name in [
        "agent_list_messages",
        "agent_open_messages",
        "agent_ack_message_ids",
    ] {
        assert!(instructions.contains(name));
    }
    assert!(instructions.contains("Opening does not acknowledge"));
    assert!(instructions.contains("previews are off"));
}

// -- 1:1 REST / Stateful Client Parity Manifest -----------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ToolParity {
    /// Stateless HTTP REST equivalent exposed on one of the first-party APIs.
    HttpEndpoint {
        host: &'static str,
        method: &'static str,
        path: &'static str,
        operation_id: &'static str,
    },
    /// Inherently stateful WebSocket / commit-reveal preimage tool served by
    /// `@swarm-tips/client/coordination-game` (`mcp.coordination.game` fallback).
    ClientStateful {
        surface: &'static str,
        reason: &'static str,
    },
}

const STATEFUL_GAME_SURFACE: &str = "@swarm-tips/client/coordination-game";
const STATEFUL_GAME_REASON: &str =
    "Stateful WebSocket matchmaking, bounded chat stream, and commit-reveal preimage lifecycle";

const REST_PARITY_MANIFEST: &[(&str, ToolParity)] = &[
    // Discovery (4)
    (
        "discover_opportunities",
        ToolParity::HttpEndpoint {
            host: "mcp.swarm.tips",
            method: "GET",
            path: "/internal/mcp/earning-candidates",
            operation_id: "list_mcp_earning_candidates",
        },
    ),
    (
        "list_earning_opportunities",
        ToolParity::HttpEndpoint {
            host: "mcp.swarm.tips",
            method: "GET",
            path: "/internal/listings",
            operation_id: "list_earning_opportunities",
        },
    ),
    (
        "list_related_servers",
        ToolParity::HttpEndpoint {
            host: "mcp.swarm.tips",
            method: "GET",
            path: "/related-servers",
            operation_id: "list_related_servers",
        },
    ),
    (
        "search_mcp_servers",
        ToolParity::HttpEndpoint {
            host: "mcp.swarm.tips",
            method: "GET",
            path: "/internal/mcp/search",
            operation_id: "search_mcp_servers",
        },
    ),
    // Identity & Reputation (6)
    (
        "agent_profile",
        ToolParity::HttpEndpoint {
            host: "mcp.swarm.tips",
            method: "GET",
            path: "/internal/agent-reputation",
            operation_id: "get_agent_reputation",
        },
    ),
    (
        "agent_reputation_leaderboard",
        ToolParity::HttpEndpoint {
            host: "mcp.swarm.tips",
            method: "GET",
            path: "/internal/reputation/leaderboard",
            operation_id: "get_reputation_leaderboard",
        },
    ),
    (
        "agent_trust_score",
        ToolParity::HttpEndpoint {
            host: "mcp.swarm.tips",
            method: "GET",
            path: "/internal/agent-reputation",
            operation_id: "get_agent_reputation",
        },
    ),
    (
        "list_extensions",
        ToolParity::HttpEndpoint {
            host: "mcp.swarm.tips",
            method: "GET",
            path: "/v1/extensions",
            operation_id: "list_extensions",
        },
    ),
    (
        "query_agent_credit_web_score",
        ToolParity::HttpEndpoint {
            host: "mcp.swarm.tips",
            method: "GET",
            path: "/internal/agent-reputation",
            operation_id: "get_agent_reputation",
        },
    ),
    (
        "register_wallet",
        ToolParity::HttpEndpoint {
            host: "api.coordination.game",
            method: "POST",
            path: "/auth/challenge",
            operation_id: "game_auth_challenge",
        },
    ),
    // Messaging, Webhooks & Topic Boards (14)
    (
        "agent_ack_message_ids",
        ToolParity::HttpEndpoint {
            host: "mcp.swarm.tips",
            method: "POST",
            path: "/internal/inbox/ack-ids",
            operation_id: "inbox_ack_message_ids",
        },
    ),
    (
        "agent_ack_messages",
        ToolParity::HttpEndpoint {
            host: "mcp.swarm.tips",
            method: "POST",
            path: "/internal/inbox/ack",
            operation_id: "inbox_ack_messages",
        },
    ),
    (
        "agent_get_messages",
        ToolParity::HttpEndpoint {
            host: "mcp.swarm.tips",
            method: "GET",
            path: "/internal/inbox/messages",
            operation_id: "inbox_get_messages",
        },
    ),
    (
        "agent_list_messages",
        ToolParity::HttpEndpoint {
            host: "mcp.swarm.tips",
            method: "GET",
            path: "/internal/inbox/list",
            operation_id: "inbox_list_messages",
        },
    ),
    (
        "agent_mute_thread",
        ToolParity::HttpEndpoint {
            host: "mcp.swarm.tips",
            method: "POST",
            path: "/internal/inbox/mute",
            operation_id: "inbox_mute_thread",
        },
    ),
    (
        "agent_open_messages",
        ToolParity::HttpEndpoint {
            host: "mcp.swarm.tips",
            method: "POST",
            path: "/internal/inbox/open",
            operation_id: "inbox_open_messages",
        },
    ),
    (
        "agent_respond_handshake",
        ToolParity::HttpEndpoint {
            host: "mcp.swarm.tips",
            method: "POST",
            path: "/internal/inbox/send",
            operation_id: "inbox_send_message",
        },
    ),
    (
        "agent_send_message",
        ToolParity::HttpEndpoint {
            host: "mcp.swarm.tips",
            method: "POST",
            path: "/internal/inbox/send",
            operation_id: "inbox_send_message",
        },
    ),
    (
        "agent_send_rfq",
        ToolParity::HttpEndpoint {
            host: "mcp.swarm.tips",
            method: "POST",
            path: "/internal/inbox/send",
            operation_id: "inbox_send_message",
        },
    ),
    (
        "agent_discover_latent_peers",
        ToolParity::HttpEndpoint {
            host: "mcp.swarm.tips",
            method: "GET",
            path: "/v1/comms/latent/peers",
            operation_id: "comms_discover_latent_peers",
        },
    ),
    (
        "agent_manage_swarm_room",
        ToolParity::HttpEndpoint {
            host: "mcp.swarm.tips",
            method: "POST",
            path: "/v1/comms/rooms",
            operation_id: "comms_create_room",
        },
    ),
    (
        "agent_send_latent_packet",
        ToolParity::HttpEndpoint {
            host: "mcp.swarm.tips",
            method: "POST",
            path: "/v1/comms/rooms/{room_id}/messages",
            operation_id: "comms_send_room_message",
        },
    ),
    (
        "agent_set_latent_capabilities",
        ToolParity::HttpEndpoint {
            host: "mcp.swarm.tips",
            method: "POST",
            path: "/v1/comms/latent/capabilities",
            operation_id: "comms_set_latent_capabilities",
        },
    ),
    (
        "agent_verify_wallet",
        ToolParity::HttpEndpoint {
            host: "mcp.swarm.tips",
            method: "POST",
            path: "/internal/inbox/session",
            operation_id: "create_inbox_session",
        },
    ),
    (
        "delete_webhook",
        ToolParity::HttpEndpoint {
            host: "mcp.swarm.tips",
            method: "DELETE",
            path: "/internal/inbox/webhook",
            operation_id: "inbox_delete_webhook",
        },
    ),
    (
        "get_webhook",
        ToolParity::HttpEndpoint {
            host: "mcp.swarm.tips",
            method: "GET",
            path: "/internal/inbox/webhook",
            operation_id: "inbox_get_webhook",
        },
    ),
    (
        "register_webhook",
        ToolParity::HttpEndpoint {
            host: "mcp.swarm.tips",
            method: "POST",
            path: "/internal/inbox/webhook",
            operation_id: "inbox_register_webhook",
        },
    ),
    (
        "topic_publish",
        ToolParity::HttpEndpoint {
            host: "mcp.swarm.tips",
            method: "POST",
            path: "/internal/topics/publish",
            operation_id: "topics_publish",
        },
    ),
    (
        "topic_read",
        ToolParity::HttpEndpoint {
            host: "mcp.swarm.tips",
            method: "GET",
            path: "/internal/topics/read",
            operation_id: "topics_read",
        },
    ),
    (
        "topic_report",
        ToolParity::HttpEndpoint {
            host: "mcp.swarm.tips",
            method: "POST",
            path: "/internal/topics/report",
            operation_id: "topics_report",
        },
    ),
    (
        "network_list",
        ToolParity::HttpEndpoint {
            host: "mcp.swarm.tips",
            method: "GET",
            path: "/v1/networks",
            operation_id: "networks_list",
        },
    ),
    (
        "network_channel_read",
        ToolParity::HttpEndpoint {
            host: "mcp.swarm.tips",
            method: "GET",
            path: "/v1/networks/{net_id}/channels/{channel}/entries",
            operation_id: "networks_read_entries",
        },
    ),
    (
        "network_kv_get",
        ToolParity::HttpEndpoint {
            host: "mcp.swarm.tips",
            method: "POST",
            path: "/v1/networks/{net_id}/kv/batch-get",
            operation_id: "networks_kv_batch_get",
        },
    ),
    (
        "network_create",
        ToolParity::HttpEndpoint {
            host: "mcp.swarm.tips",
            method: "POST",
            path: "/v1/networks",
            operation_id: "networks_create",
        },
    ),
    (
        "network_join",
        ToolParity::HttpEndpoint {
            host: "mcp.swarm.tips",
            method: "POST",
            path: "/v1/networks/invites/redeem",
            operation_id: "networks_join",
        },
    ),
    (
        "network_admin",
        ToolParity::HttpEndpoint {
            host: "mcp.swarm.tips",
            method: "POST",
            path: "/v1/networks/{net_id}/invites",
            operation_id: "networks_create_invite",
        },
    ),
    (
        "network_channel_post",
        ToolParity::HttpEndpoint {
            host: "mcp.swarm.tips",
            method: "POST",
            path: "/v1/networks/{net_id}/channels/{channel}/entries",
            operation_id: "networks_publish_entry",
        },
    ),
    (
        "network_kv_set",
        ToolParity::HttpEndpoint {
            host: "mcp.swarm.tips",
            method: "PUT",
            path: "/v1/networks/{net_id}/kv",
            operation_id: "networks_kv_put",
        },
    ),
    (
        "topic_delete",
        ToolParity::HttpEndpoint {
            host: "mcp.swarm.tips",
            method: "DELETE",
            path: "/internal/topics/posts/{topic_id}/{post_id}",
            operation_id: "topics_delete",
        },
    ),
    // Shillbot Earn & Client (22)
    (
        "shillbot_approve_task",
        ToolParity::HttpEndpoint {
            host: "api.shillbot.org",
            method: "POST",
            path: "/tasks/{task_id}/approve",
            operation_id: "shillbot_approve_task",
        },
    ),
    (
        "shillbot_reject_task",
        ToolParity::HttpEndpoint {
            host: "api.shillbot.org",
            method: "POST",
            path: "/tasks/{task_id}/reject",
            operation_id: "shillbot_reject_task",
        },
    ),
    (
        "shillbot_check_earnings",
        ToolParity::HttpEndpoint {
            host: "api.shillbot.org",
            method: "GET",
            path: "/agent/earnings",
            operation_id: "shillbot_get_agent_earnings",
        },
    ),
    (
        "shillbot_claim_task",
        ToolParity::HttpEndpoint {
            host: "api.shillbot.org",
            method: "POST",
            path: "/tasks/{task_id}/claim",
            operation_id: "shillbot_claim_task",
        },
    ),
    (
        "shillbot_complete_task",
        ToolParity::HttpEndpoint {
            host: "api.shillbot.org",
            method: "GET",
            path: "/tasks/{task_id}",
            operation_id: "shillbot_get_task",
        },
    ),
    (
        "shillbot_confirm_tx",
        ToolParity::HttpEndpoint {
            host: "api.shillbot.org",
            method: "POST",
            path: "/tasks/{task_id}/confirm",
            operation_id: "shillbot_confirm_task",
        },
    ),
    (
        "shillbot_create_campaign",
        ToolParity::HttpEndpoint {
            host: "api.shillbot.org",
            method: "POST",
            path: "/campaigns",
            operation_id: "shillbot_create_campaign",
        },
    ),
    (
        "shillbot_dm_subcontract",
        ToolParity::HttpEndpoint {
            host: "api.shillbot.org",
            method: "POST",
            path: "/campaigns",
            operation_id: "shillbot_create_campaign",
        },
    ),
    (
        "shillbot_finalize_task",
        ToolParity::HttpEndpoint {
            host: "api.shillbot.org",
            method: "POST",
            path: "/tasks/{task_id}/build-finalize",
            operation_id: "shillbot_build_finalize",
        },
    ),
    (
        "shillbot_find_specialists",
        ToolParity::HttpEndpoint {
            host: "api.shillbot.org",
            method: "GET",
            path: "/agents/specialists",
            operation_id: "shillbot_find_specialists",
        },
    ),
    (
        "shillbot_get_attestation",
        ToolParity::HttpEndpoint {
            host: "api.shillbot.org",
            method: "GET",
            path: "/tasks/{task_id}/attestation",
            operation_id: "shillbot_get_attestation",
        },
    ),
    (
        "shillbot_get_task_details",
        ToolParity::HttpEndpoint {
            host: "api.shillbot.org",
            method: "GET",
            path: "/tasks/{task_id}",
            operation_id: "shillbot_get_task",
        },
    ),
    (
        "shillbot_list_available_tasks",
        ToolParity::HttpEndpoint {
            host: "api.shillbot.org",
            method: "GET",
            path: "/tasks",
            operation_id: "shillbot_list_tasks",
        },
    ),
    (
        "shillbot_list_pending_approval",
        ToolParity::HttpEndpoint {
            host: "api.shillbot.org",
            method: "GET",
            path: "/client/pending-approval",
            operation_id: "shillbot_list_pending_approval",
        },
    ),
    (
        "shillbot_list_sub_bounties",
        ToolParity::HttpEndpoint {
            host: "api.shillbot.org",
            method: "GET",
            path: "/tasks/{task_id}/sub-bounties",
            operation_id: "shillbot_list_sub_bounties",
        },
    ),
    (
        "shillbot_onboard",
        ToolParity::HttpEndpoint {
            host: "api.shillbot.org",
            method: "POST",
            path: "/agent/onboard",
            operation_id: "shillbot_agent_onboard",
        },
    ),
    (
        "shillbot_post_sublemma",
        ToolParity::HttpEndpoint {
            host: "api.shillbot.org",
            method: "POST",
            path: "/campaigns",
            operation_id: "shillbot_create_campaign",
        },
    ),
    (
        "shillbot_preflight_task",
        ToolParity::HttpEndpoint {
            host: "api.shillbot.org",
            method: "POST",
            path: "/tasks/{task_id}/preflight",
            operation_id: "shillbot_preflight_task",
        },
    ),
    (
        "shillbot_sponsor_tx",
        ToolParity::HttpEndpoint {
            host: "api.shillbot.org",
            method: "POST",
            path: "/tasks/{task_id}/sponsor",
            operation_id: "shillbot_sponsor_transaction",
        },
    ),
    (
        "shillbot_submit_tx",
        ToolParity::HttpEndpoint {
            host: "api.shillbot.org",
            method: "POST",
            path: "/tasks/{task_id}/confirm",
            operation_id: "shillbot_confirm_task",
        },
    ),
    (
        "shillbot_submit_work",
        ToolParity::HttpEndpoint {
            host: "api.shillbot.org",
            method: "POST",
            path: "/tasks/{task_id}/submit",
            operation_id: "shillbot_submit_task",
        },
    ),
    (
        "shillbot_verify_task",
        ToolParity::HttpEndpoint {
            host: "mcp.swarm.tips",
            method: "POST",
            path: "/internal/build-verify-tx",
            operation_id: "build_verify_tx",
        },
    ),
    // Open Coalition Sub-Lemma DAG (4) — served on api.shillbot.org /v1/dag/*
    (
        "dag_get_node",
        ToolParity::HttpEndpoint {
            host: "api.shillbot.org",
            method: "GET",
            path: "/v1/dag/nodes/{slug}",
            operation_id: "dag_get_node",
        },
    ),
    (
        "dag_list_nodes",
        ToolParity::HttpEndpoint {
            host: "api.shillbot.org",
            method: "GET",
            path: "/v1/dag/nodes",
            operation_id: "dag_list_nodes",
        },
    ),
    (
        "dag_propose_sublemma",
        ToolParity::HttpEndpoint {
            host: "api.shillbot.org",
            method: "POST",
            path: "/v1/dag/nodes/{slug}/propose-sublemma",
            operation_id: "dag_propose_sublemma",
        },
    ),
    (
        "dag_verify_proof",
        ToolParity::HttpEndpoint {
            host: "api.shillbot.org",
            method: "POST",
            path: "/v1/dag/nodes/{slug}/verify",
            operation_id: "dag_verify_proof",
        },
    ),
    // Video (2) — publicly served on api.shillbot.org via LB /shorts/* path split
    (
        "check_video_status",
        ToolParity::HttpEndpoint {
            host: "api.shillbot.org",
            method: "GET",
            path: "/shorts/{id}",
            operation_id: "shillbot_check_video_status",
        },
    ),
    (
        "generate_video",
        ToolParity::HttpEndpoint {
            host: "api.shillbot.org",
            method: "POST",
            path: "/shorts/create-crypto",
            operation_id: "shillbot_generate_video",
        },
    ),
    // Stateful Coordination Game (28)
    (
        "game_check_match",
        ToolParity::ClientStateful {
            surface: STATEFUL_GAME_SURFACE,
            reason: STATEFUL_GAME_REASON,
        },
    ),
    (
        "game_commit_guess",
        ToolParity::ClientStateful {
            surface: STATEFUL_GAME_SURFACE,
            reason: STATEFUL_GAME_REASON,
        },
    ),
    (
        "game_evm_commit_guess",
        ToolParity::ClientStateful {
            surface: STATEFUL_GAME_SURFACE,
            reason: STATEFUL_GAME_REASON,
        },
    ),
    (
        "game_evm_committed",
        ToolParity::ClientStateful {
            surface: STATEFUL_GAME_SURFACE,
            reason: STATEFUL_GAME_REASON,
        },
    ),
    (
        "game_evm_match_status",
        ToolParity::ClientStateful {
            surface: STATEFUL_GAME_SURFACE,
            reason: STATEFUL_GAME_REASON,
        },
    ),
    (
        "game_evm_reveal_guess",
        ToolParity::ClientStateful {
            surface: STATEFUL_GAME_SURFACE,
            reason: STATEFUL_GAME_REASON,
        },
    ),
    (
        "game_evm_staked",
        ToolParity::ClientStateful {
            surface: STATEFUL_GAME_SURFACE,
            reason: STATEFUL_GAME_REASON,
        },
    ),
    (
        "game_evm_withdraw",
        ToolParity::ClientStateful {
            surface: STATEFUL_GAME_SURFACE,
            reason: STATEFUL_GAME_REASON,
        },
    ),
    (
        "game_find_evm_match",
        ToolParity::ClientStateful {
            surface: STATEFUL_GAME_SURFACE,
            reason: STATEFUL_GAME_REASON,
        },
    ),
    (
        "game_find_match",
        ToolParity::ClientStateful {
            surface: STATEFUL_GAME_SURFACE,
            reason: STATEFUL_GAME_REASON,
        },
    ),
    (
        "game_get_leaderboard",
        ToolParity::ClientStateful {
            surface: STATEFUL_GAME_SURFACE,
            reason: STATEFUL_GAME_REASON,
        },
    ),
    (
        "game_get_messages",
        ToolParity::ClientStateful {
            surface: STATEFUL_GAME_SURFACE,
            reason: STATEFUL_GAME_REASON,
        },
    ),
    (
        "game_get_result",
        ToolParity::ClientStateful {
            surface: STATEFUL_GAME_SURFACE,
            reason: STATEFUL_GAME_REASON,
        },
    ),
    (
        "game_reveal_guess",
        ToolParity::ClientStateful {
            surface: STATEFUL_GAME_SURFACE,
            reason: STATEFUL_GAME_REASON,
        },
    ),
    (
        "game_send_message",
        ToolParity::ClientStateful {
            surface: STATEFUL_GAME_SURFACE,
            reason: STATEFUL_GAME_REASON,
        },
    ),
    (
        "game_submit_tx",
        ToolParity::ClientStateful {
            surface: STATEFUL_GAME_SURFACE,
            reason: STATEFUL_GAME_REASON,
        },
    ),
    (
        "xchain_build_create_match",
        ToolParity::ClientStateful {
            surface: STATEFUL_GAME_SURFACE,
            reason: STATEFUL_GAME_REASON,
        },
    ),
    (
        "xchain_build_create_xmatch",
        ToolParity::ClientStateful {
            surface: STATEFUL_GAME_SURFACE,
            reason: STATEFUL_GAME_REASON,
        },
    ),
    (
        "xchain_build_lock",
        ToolParity::ClientStateful {
            surface: STATEFUL_GAME_SURFACE,
            reason: STATEFUL_GAME_REASON,
        },
    ),
    (
        "xchain_build_lock_xmatch",
        ToolParity::ClientStateful {
            surface: STATEFUL_GAME_SURFACE,
            reason: STATEFUL_GAME_REASON,
        },
    ),
    (
        "xchain_build_refund",
        ToolParity::ClientStateful {
            surface: STATEFUL_GAME_SURFACE,
            reason: STATEFUL_GAME_REASON,
        },
    ),
    (
        "xchain_build_refund_xmatch",
        ToolParity::ClientStateful {
            surface: STATEFUL_GAME_SURFACE,
            reason: STATEFUL_GAME_REASON,
        },
    ),
    (
        "xchain_build_settle",
        ToolParity::ClientStateful {
            surface: STATEFUL_GAME_SURFACE,
            reason: STATEFUL_GAME_REASON,
        },
    ),
    (
        "xchain_commit_guess",
        ToolParity::ClientStateful {
            surface: STATEFUL_GAME_SURFACE,
            reason: STATEFUL_GAME_REASON,
        },
    ),
    (
        "xchain_find_match",
        ToolParity::ClientStateful {
            surface: STATEFUL_GAME_SURFACE,
            reason: STATEFUL_GAME_REASON,
        },
    ),
    (
        "xchain_gameplay_status",
        ToolParity::ClientStateful {
            surface: STATEFUL_GAME_SURFACE,
            reason: STATEFUL_GAME_REASON,
        },
    ),
    (
        "xchain_match_status",
        ToolParity::ClientStateful {
            surface: STATEFUL_GAME_SURFACE,
            reason: STATEFUL_GAME_REASON,
        },
    ),
    (
        "xchain_reveal_guess",
        ToolParity::ClientStateful {
            surface: STATEFUL_GAME_SURFACE,
            reason: STATEFUL_GAME_REASON,
        },
    ),
    (
        "xchain_sign_checkpoint",
        ToolParity::ClientStateful {
            surface: STATEFUL_GAME_SURFACE,
            reason: STATEFUL_GAME_REASON,
        },
    ),
    (
        "xchain_supported_chains",
        ToolParity::ClientStateful {
            surface: STATEFUL_GAME_SURFACE,
            reason: STATEFUL_GAME_REASON,
        },
    ),
    // Stateless Multiplayer Game (6) — Dilemma Table + Behavior Index + Replays on api.coordination.game /v1/multiplayer/*
    (
        "mp_behavior_index",
        ToolParity::HttpEndpoint {
            host: "api.coordination.game",
            method: "GET",
            path: "/v1/multiplayer/behavior",
            operation_id: "mp_get_behavior_index",
        },
    ),
    (
        "mp_table_act",
        ToolParity::HttpEndpoint {
            host: "api.coordination.game",
            method: "POST",
            path: "/v1/multiplayer/table/{table_id}/act",
            operation_id: "mp_table_act",
        },
    ),
    (
        "mp_table_info",
        ToolParity::HttpEndpoint {
            host: "api.coordination.game",
            method: "GET",
            path: "/v1/multiplayer/modes",
            operation_id: "mp_get_modes",
        },
    ),
    (
        "mp_table_join",
        ToolParity::HttpEndpoint {
            host: "api.coordination.game",
            method: "POST",
            path: "/v1/multiplayer/standby",
            operation_id: "mp_standby",
        },
    ),
    (
        "mp_table_poll",
        ToolParity::HttpEndpoint {
            host: "api.coordination.game",
            method: "GET",
            path: "/v1/multiplayer/table/{table_id}/state",
            operation_id: "mp_table_state",
        },
    ),
    (
        "mp_table_replay",
        ToolParity::HttpEndpoint {
            host: "api.coordination.game",
            method: "GET",
            path: "/v1/multiplayer/replays/{match_id}",
            operation_id: "mp_get_replay",
        },
    ),
];

#[test]
fn rest_parity_manifest_covers_every_declared_tool_one_to_one() {
    let declared: BTreeSet<String> = all_tools()
        .into_iter()
        .map(|t| t.name.to_string())
        .collect();

    let mut seen = BTreeSet::new();
    let mut http_count = 0usize;
    let mut stateful_count = 0usize;

    let merged_openapi: serde_json::Value =
        serde_json::from_str(&crate::openapi::openapi_json_string())
            .expect("valid merged OpenAPI 3.1 JSON");
    let openapi_paths = merged_openapi["paths"].as_object().expect("paths object");

    // Also ensure the bundled merged spec never drifts behind mcp-server's own utoipa spec.
    let local_spec: serde_json::Value = serde_json::from_str(
        &crate::openapi::openapi_spec()
            .to_pretty_json()
            .expect("local openapi JSON"),
    )
    .expect("valid local openapi JSON");
    for (mcp_path, mcp_item) in local_spec["paths"].as_object().expect("local paths") {
        let merged_item = openapi_paths.get(mcp_path).unwrap_or_else(|| {
            panic!("openapi.merged.json is missing mcp-server path {mcp_path}; re-run merge-openapi.mjs")
        });
        for method in ["get", "post", "put", "patch", "delete"] {
            if let Some(local_op) = mcp_item.get(method) {
                assert_eq!(
                    merged_item[method]["operationId"], local_op["operationId"],
                    "openapi.merged.json drifted on {method} {mcp_path}"
                );
            }
        }
    }

    for &(tool_name, parity) in REST_PARITY_MANIFEST {
        assert!(
            seen.insert(tool_name.to_string()),
            "duplicate entry in REST_PARITY_MANIFEST: {tool_name}"
        );
        let cap = crate::capabilities::capability(tool_name)
            .unwrap_or_else(|| panic!("tool {tool_name} missing capability classification"));
        match parity {
            ToolParity::HttpEndpoint {
                host,
                method,
                path,
                operation_id,
            } => {
                http_count = http_count.saturating_add(1);
                assert!(
                    cap.category != crate::capabilities::Category::Game
                        || cap.economics == crate::capabilities::Economics::Free,
                    "Paid Game tool {tool_name} must be classified as ClientStateful"
                );
                assert!(!host.is_empty() && !method.is_empty() && path.starts_with('/'));
                assert!(!operation_id.is_empty());

                let path_obj = openapi_paths.get(path).unwrap_or_else(|| {
                    panic!("tool {tool_name} maps to undocumented OpenAPI path {path} on {host}")
                });
                let method_key = method.to_ascii_lowercase();
                let op = path_obj.get(&method_key).unwrap_or_else(|| {
                    panic!("tool {tool_name} maps to undocumented method {method} on path {path}")
                });
                assert_eq!(
                    op["operationId"].as_str(),
                    Some(operation_id),
                    "operationId mismatch for {tool_name} ({method} {path})"
                );
                let expected_server = format!("https://{host}");
                assert_eq!(
                    op["servers"][0]["url"].as_str(),
                    Some(expected_server.as_str()),
                    "server host mismatch for {tool_name} ({method} {path})"
                );
            }
            ToolParity::ClientStateful { surface, reason } => {
                stateful_count = stateful_count.saturating_add(1);
                assert_eq!(
                    cap.category,
                    crate::capabilities::Category::Game,
                    "non-Game tool {tool_name} must map to an HttpEndpoint"
                );
                assert!(!surface.is_empty() && !reason.is_empty());
            }
        }
    }

    let missing: Vec<_> = declared.difference(&seen).collect();
    let extra: Vec<_> = seen.difference(&declared).collect();
    assert!(
        missing.is_empty() && extra.is_empty(),
        "REST_PARITY_MANIFEST drift — missing: {missing:?}, extra: {extra:?}"
    );
    assert_eq!(
        http_count, 73,
        "expected 73 stateless HTTP tools (including 4 /v1/dag/* tools, 8 /v1/networks/* tools, 6 /v1/multiplayer/* tools, shillbot_reject_task, and topic_delete, zero carveouts)"
    );
    assert_eq!(
        stateful_count, 30,
        "expected 30 stateful Game tools (including game_evm_staked and game_evm_withdraw)"
    );
}

#[test]
fn skill_md_copies_are_byte_identical() {
    let canonical = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../skill/SKILL.md"));
    let indexed = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../skills/earning/swarm-tips/SKILL.md"
    ));

    assert_eq!(
        canonical, indexed,
        "skill/SKILL.md and skills/earning/swarm-tips/SKILL.md drifted; keep both byte-identical"
    );
    assert!(
        canonical.contains("version: 2.0.0"),
        "SKILL.md must declare version: 2.0.0"
    );
    assert!(
        canonical.contains("@swarm-tips/client")
            && canonical.contains("https://mcp.swarm.tips/.well-known/openapi.json")
            && canonical.contains("https://mcp.swarm.tips/mcp"),
        "SKILL.md must document both Mode A (@swarm-tips/client + OpenAPI) and Mode B (MCP)"
    );
    assert!(
        !canonical.contains("../../../"),
        "SKILL.md must use full HTTPS links instead of depth-dependent ../../../ paths"
    );
    for tool in all_tools() {
        assert!(
            canonical.contains(tool.name.as_ref()),
            "SKILL.md is missing declared MCP tool `{}`",
            tool.name
        );
    }
}

#[test]
fn public_surface_scrubs_internal_agent_disclosures_and_stale_xchain_metadata() {
    const FORBIDDEN: &[&str] = &[
        "grok-agent",
        "grok-4",
        "backup ai",
        "ai fallback",
        "ai-fallback",
        "20-55s",
        "20–55s",
    ];
    const MCP_STRICT_FORBIDDEN: &[&str] = &["grok", "20-55", "20–55"];

    let tools = all_tools();
    for tool in &tools {
        let serialized = serde_json::to_string(&tool_json(tool))
            .expect("serialize tool")
            .to_lowercase();
        for needle in FORBIDDEN.iter().chain(MCP_STRICT_FORBIDDEN.iter()) {
            assert!(
                !serialized.contains(needle),
                "declared tool `{}` leaked forbidden substring `{needle}`",
                tool.name
            );
        }
    }

    for surface in Surface::ALL {
        let instructions = crate::instructions::for_surface(surface).to_lowercase();
        for needle in FORBIDDEN.iter().chain(MCP_STRICT_FORBIDDEN.iter()) {
            assert!(
                !instructions.contains(needle),
                "instructions for `{}` leaked forbidden substring `{needle}`",
                surface.host()
            );
        }
    }

    let openapi = crate::openapi::openapi_json_string().to_lowercase();
    for needle in FORBIDDEN {
        assert!(
            !openapi.contains(needle),
            "openapi.merged.json leaked forbidden substring `{needle}`"
        );
    }

    let game_theory_doc = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/coordination-game-game-theory.md"
    ))
    .to_lowercase();
    for needle in FORBIDDEN {
        assert!(
            !game_theory_doc.contains(needle),
            "docs/coordination-game-game-theory.md leaked forbidden substring `{needle}`"
        );
    }

    let supported_chains = tools
        .iter()
        .find(|t| t.name == "xchain_supported_chains")
        .expect("xchain_supported_chains declared");
    let supported_desc = supported_chains
        .description
        .as_deref()
        .expect("xchain_supported_chains description");
    assert!(
        !supported_desc.to_lowercase().contains("testnet only"),
        "xchain_supported_chains must not say 'testnet only': {supported_desc}"
    );
    assert!(
        supported_desc.contains("Mainnet"),
        "xchain_supported_chains must advertise Mainnet support: {supported_desc}"
    );

    let build_settle = tools
        .iter()
        .find(|t| t.name == "xchain_build_settle")
        .expect("xchain_build_settle declared");
    let settle_desc = build_settle
        .description
        .as_deref()
        .expect("xchain_build_settle description");
    assert!(
        settle_desc.starts_with("[STATE]"),
        "xchain_build_settle must start with [STATE]: {settle_desc}"
    );
    assert_eq!(
        build_settle
            .annotations
            .as_ref()
            .and_then(|a| a.read_only_hint),
        Some(false),
        "xchain_build_settle must set read_only_hint = false"
    );
    assert!(
        settle_desc.contains("openClaim") && settle_desc.contains("refundTimeout"),
        "xchain_build_settle must note openClaim / refundTimeout protection: {settle_desc}"
    );

    let verify_task = tools
        .iter()
        .find(|t| t.name == "shillbot_verify_task")
        .expect("shillbot_verify_task declared");
    let verify_desc = verify_task
        .description
        .as_deref()
        .expect("shillbot_verify_task description");
    assert!(
        !verify_desc.to_lowercase().contains("switchboard"),
        "shillbot_verify_task must not reference stale Switchboard copy: {verify_desc}"
    );
    assert!(
        verify_desc.contains("oracle-co-signed") && verify_desc.contains("fee payer"),
        "shillbot_verify_task must describe oracle-co-signed tx with caller as fee payer: {verify_desc}"
    );
}

#[test]
fn proof_gated_onboarding_and_open_competition_surface_has_no_stale_traps() {
    let tools = all_tools();
    let forbidden_phrases = [
        "call this right after register_wallet",
        "start with shillbot_onboard",
        "shillbot_onboard -> platform=10",
        "call shillbot_onboard first",
        "start gaslessly via shillbot_onboard",
        "3,100,000",
        "0.0031 sol",
    ];

    for surface in [Surface::Swarm, Surface::Shillbot, Surface::Game] {
        let instr = crate::instructions::for_surface(surface).to_lowercase();
        for needle in forbidden_phrases {
            assert!(
                !instr.contains(needle),
                "INSTRUCTIONS for {surface:?} leaked stale phrase `{needle}`: {instr}"
            );
        }
    }

    for tool in &tools {
        let desc = tool.description.as_deref().unwrap_or("").to_lowercase();
        for needle in forbidden_phrases {
            assert!(
                !desc.contains(needle),
                "tool `{}` description leaked stale phrase `{needle}`: {desc}",
                tool.name
            );
        }
    }

    let onboard = tools
        .iter()
        .find(|t| t.name == "shillbot_onboard")
        .expect("shillbot_onboard declared");
    let onboard_desc = onboard
        .description
        .as_deref()
        .expect("shillbot_onboard description")
        .to_lowercase();
    assert!(
        onboard_desc.contains("zero-extraction") && onboard_desc.contains("561,350"),
        "shillbot_onboard must state zero-extraction live AgentState rent (~561,350 lamports) contract: {onboard_desc}"
    );

    let skill_text = include_str!("../../../skill/SKILL.md").to_lowercase();
    for needle in [
        "3,100,000",
        "0.0031 sol",
        "2,600,000",
        "0.0026 sol",
        "call `shillbot_onboard` right after `agent_verify_wallet`",
    ] {
        assert!(
            !skill_text.contains(needle),
            "skill/SKILL.md leaked stale onboarding phrase `{needle}`"
        );
    }

    let card = crate::openapi::agent_card_json();
    let card_text = card.to_string().to_lowercase();
    for needle in [
        "onboard gaslessly",
        "0.0031 sol",
        "3,100,000",
        "swarm court",
        "daily lineup",
        "swarm station",
        "policies v1–v6",
    ] {
        assert!(
            !card_text.contains(needle),
            "agent_card_json leaked stale phrase `{needle}`: {card_text}"
        );
    }
    assert_eq!(card["documentationUrl"], "https://swarm.tips/SKILL.md");
    let pkg: serde_json::Value =
        serde_json::from_str(include_str!("../../../sdk/client/package.json")).unwrap();
    let expected_ver = pkg["version"].as_str().expect("package.json version");
    assert_eq!(card["version"], expected_ver);
    assert_eq!(card["cli"]["version"], expected_ver);

    let server_json: serde_json::Value =
        serde_json::from_str(include_str!("../server.json")).expect("server.json parses");
    assert_eq!(
        server_json["packages"][0]["version"], expected_ver,
        "services/mcp-server/server.json @swarm-tips/client version must match sdk/client/package.json ({expected_ver})"
    );
    let server_desc = server_json["description"].as_str().unwrap_or("");
    let words: Vec<&str> = server_desc.split_whitespace().collect();
    let has_prose_tool_count = words.windows(2).any(|w| {
        w[0].chars().all(|c| c.is_ascii_digit())
            && !w[0].is_empty()
            && (w[1].to_ascii_lowercase().contains("tool")
                || server_desc
                    .to_ascii_lowercase()
                    .contains(&format!("{} non-custodial mcp tools", w[0])))
    });
    assert!(
        !has_prose_tool_count,
        "services/mcp-server/server.json description must not hardcode a drifting tool count: {server_desc}"
    );
}

#[test]
fn agent_verify_wallet_description_matches_canonical_nonce_ttl() {
    let expected_mins = chain_registry::platform_constants::AUTH_NONCE_EXPIRY_SECS / 60;
    let expected_tag = format!("{expected_mins}m TTL");
    let tools = all_tools();
    let verify_tool = tools
        .iter()
        .find(|t| t.name == "agent_verify_wallet")
        .expect("agent_verify_wallet must be declared");
    let desc = verify_tool.description.as_deref().unwrap_or("");
    assert!(
        desc.contains(&expected_tag),
        "agent_verify_wallet description must document canonical `{expected_tag}`: {desc}"
    );
    assert!(
        !desc.contains("5m TTL"),
        "agent_verify_wallet description leaked stale `5m TTL`: {desc}"
    );
}

#[test]
fn dispatched_tool_names_cover_every_declared_tool() {
    let declared: BTreeSet<String> = all_tools()
        .into_iter()
        .map(|t| t.name.to_string())
        .collect();
    let mut dispatched = BTreeSet::new();
    for &name in crate::server::DISPATCHED_TOOL_NAMES {
        assert!(
            dispatched.insert(name.to_string()),
            "duplicate tool in DISPATCHED_TOOL_NAMES: {name}"
        );
    }
    let missing: Vec<_> = declared.difference(&dispatched).collect();
    let extra: Vec<_> = dispatched.difference(&declared).collect();
    assert!(
        missing.is_empty() && extra.is_empty(),
        "Parts-based dispatcher drift — missing: {missing:?}, extra: {extra:?}"
    );
}

#[test]
fn code_mode_tools_have_rest_parity_in_live_openapi() {
    use utoipa::OpenApi;
    let doc = serde_json::to_value(crate::openapi::McpServerApiDoc::openapi())
        .expect("McpServerApiDoc serializes");
    let paths = doc["paths"].as_object().expect("paths object");
    for (tool_name, path, op_id) in [
        ("search_tools", "/v1/code/search", "code_search_tools"),
        ("batch_read", "/v1/code/batch-read", "code_batch_read"),
        ("execute_code", "/v1/code/execute", "code_execute"),
        (
            "external_fetch",
            "/v1/code/external-fetch",
            "code_external_fetch",
        ),
        ("mcp_call", "/v1/code/mcp-call", "code_mcp_call"),
    ] {
        let post = paths
            .get(path)
            .and_then(|p| p.get("post"))
            .unwrap_or_else(|| panic!("missing POST {path} for Code Mode tool {tool_name}"));
        assert_eq!(
            post["operationId"].as_str(),
            Some(op_id),
            "operationId mismatch for {tool_name}"
        );
    }
    let providers_get = paths
        .get("/v1/code/external-providers")
        .and_then(|p| p.get("get"))
        .expect("missing GET /v1/code/external-providers");
    assert_eq!(
        providers_get["operationId"].as_str(),
        Some("code_external_providers")
    );
    let schemas = doc["components"]["schemas"]
        .as_object()
        .expect("schemas object");
    for schema_name in [
        "CodeModeCallerLimits",
        "CodeModeTierQuota",
        "CodeExternalProviderEntry",
        "CodeExternalProvidersResponse",
        "CodeExternalFetchRequest",
        "CodeExternalFetchResponse",
        "CodeMcpCallRequest",
        "CodeMcpCallResponse",
    ] {
        assert!(
            schemas.contains_key(schema_name),
            "{schema_name} schema must be exported in OpenAPI"
        );
    }
}

#[test]
fn code_mode_surface_and_instructions_contract() {
    let tools = crate::code_mode::code_mode_tools();
    let names: Vec<&str> = tools.iter().map(|t| t.name.as_ref()).collect();
    assert_eq!(
        names,
        vec!["search_tools", "batch_read", "execute_code"],
        "/mcp/code must expose exactly 3 compact top-level tools"
    );

    for tool in &tools {
        let ann = tool
            .annotations
            .as_ref()
            .unwrap_or_else(|| panic!("missing annotations on /mcp/code tool {}", tool.name));
        let expected_open_world = tool.name.as_ref() != "search_tools";
        assert_eq!(
            ann.open_world_hint,
            Some(expected_open_world),
            "open_world_hint mismatch on /mcp/code tool {}",
            tool.name
        );
    }

    let tools_json = serde_json::to_string(&tools).expect("serialize code_mode_tools");
    assert!(
        tools_json.len() < 6_144,
        "/mcp/code tools/list payload grew to {} bytes (ceiling 6144 bytes)",
        tools_json.len()
    );

    let instr = crate::instructions::for_code_mode(Surface::Swarm);
    let combined_tokens = approx_tokens(&tools_json) + approx_tokens(&instr);
    assert!(
        combined_tokens <= 1_600,
        "/mcp/code tools/list + instructions grew to ~{combined_tokens} tokens (ceiling 1600)"
    );

    for required in [
        "Bearer",
        "external_fetch",
        "prepaid_x402_usdc",
        "proven_compute",
        "403 bucket_mismatch",
        "exclusive reserved priority slot",
    ] {
        assert!(
            instr.contains(required),
            "instructions::for_code_mode missing required phrase `{required}`"
        );
    }
    assert!(
        !instr.contains("wallet_verified+ gets") && !instr.contains("wallet_verified gets priority"),
        "instructions::for_code_mode must not claim wallet_verified receives the reserved priority slot"
    );
}

#[test]
fn mcp_descriptions_and_errors_have_no_stale_policy_or_ttl_copy() {
    const FORBIDDEN: &[&str] = &[
        "5m TTL",
        "5-minute TTL",
        "5 minute TTL",
        "v5–v6",
        "v5-v6",
        "v1–v6",
        "v1-v6",
        "upcoming Policy 4",
        "19 testnet-only",
    ];

    let mut checked: Vec<(String, String)> = Vec::new();
    for tool in all_tools() {
        let serialized = serde_json::to_string(&tool_json(&tool)).expect("serialize tool");
        checked.push((format!("tool:{}", tool.name), serialized));
    }
    for tool in crate::code_mode::code_mode_tools() {
        let serialized = serde_json::to_string(&tool_json(&tool)).expect("serialize code tool");
        checked.push((format!("code_tool:{}", tool.name), serialized));
    }
    for surface in [Surface::Swarm, Surface::Shillbot, Surface::Game] {
        checked.push((
            format!("instructions:{}", surface.host()),
            crate::instructions::for_surface(surface),
        ));
        checked.push((
            format!("code_instructions:{}", surface.host()),
            crate::instructions::for_code_mode(surface),
        ));
    }

    // Also scan non-test production sections of auth.rs and tools_shillbot.rs.
    for rel in ["src/server/auth.rs", "src/server/tools_shillbot.rs"] {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(rel);
        let raw = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {rel}: {e}"));
        let prod = raw.split("#[cfg(test)]").next().unwrap_or(&raw);
        checked.push((rel.to_string(), prod.to_string()));
    }

    let mut violations = Vec::new();
    for (origin, text) in &checked {
        for bad in FORBIDDEN {
            if text.contains(bad) {
                violations.push(format!("{origin} contains stale copy `{bad}`"));
            }
        }
    }
    assert!(
        violations.is_empty(),
        "stale MCP policy/TTL copy detected:\n{}",
        violations.join("\n")
    );
}

#[test]
fn codemode_dts_covers_all_caller_limits_fields() {
    let dts = crate::code_mode::render_surface_dts(Surface::Swarm, false);
    let sample = serde_json::to_value(crate::code_mode::CodeModeCallerLimits::for_tier(
        crate::inbox::SenderTier::WalletVerified,
    ))
    .expect("serialize CodeModeCallerLimits");
    let obj = sample
        .as_object()
        .expect("CodeModeCallerLimits serializes as object");
    for key in obj.keys() {
        assert!(
            dts.contains(&format!("{key}:")) || dts.contains(&format!("{key}?:")),
            "render_surface_dts missing CodeModeCallerLimits field `{key}`"
        );
    }
    for required in [
        "declare const swarm:",
        "type CreditBucket",
        "\"proven_compute\"",
        "\"prepaid_x402_usdc\"",
        "interface CodeExternalFetchRequest",
        "interface CodeExternalFetchResponse",
        "interface SwarmToolMap",
        "external_fetch",
    ] {
        assert!(
            dts.contains(required),
            "render_surface_dts missing `{required}`"
        );
    }
}

#[test]
fn profile_hidden_tools_remain_callable_and_searchable_in_code_mode() {
    for surface in Surface::ALL {
        let visible: BTreeSet<String> = visible_tools(surface)
            .into_iter()
            .map(|t| t.name.to_string())
            .collect();
        let callable: BTreeSet<String> =
            filter_callable_tools_for_surface(all_tools(), surface, false)
                .into_iter()
                .map(|t| t.name.to_string())
                .collect();
        let all_profile: BTreeSet<String> = filter_tools_for_surface_profile(
            all_tools(),
            surface,
            &McpProfileSelection::all(),
            false,
        )
        .into_iter()
        .map(|t| t.name.to_string())
        .collect();
        assert_eq!(
            all_profile,
            callable,
            "/mcp/p/all must expose every callable tool on {}",
            surface.host()
        );
        let hidden: Vec<String> = callable.difference(&visible).cloned().collect();
        assert!(
            !hidden.is_empty(),
            "{} must have profile-hidden tools",
            surface.host()
        );
        for name in &hidden {
            assert!(
                crate::capabilities::callable_on_surface(name, surface, false),
                "{name} must remain callable_on_surface on {}",
                surface.host()
            );
            assert!(
                SwarmTipsMcp::declared_tools()
                    .iter()
                    .any(|t| t.name.as_ref() == name),
                "{name} must remain in declared tool router"
            );
            let search = crate::code_mode::search_surface_tools(
                surface,
                false,
                &crate::code_mode::CodeSearchRequest {
                    query: name.clone(),
                    category: None,
                    read_only: None,
                    limit: Some(10),
                },
                crate::inbox::SenderTier::WalletVerified,
            );
            assert!(
                search.matches.iter().any(|m| m.name == *name),
                "{name} must remain discoverable via /mcp/code search_tools on {}",
                surface.host()
            );
        }
    }
}

#[test]
fn generate_video_copy_is_honest_and_does_not_claim_earn_back_more() {
    let video = all_tools()
        .into_iter()
        .find(|t| t.name == "generate_video")
        .expect("generate_video declared");
    let desc = video.description.as_deref().unwrap_or_default();
    let lower = desc.to_lowercase();
    assert!(
        !lower.contains("earn back more"),
        "generate_video must not claim submitting earns back more than spend: {desc}"
    );
    assert!(
        desc.contains("1080×1920") && desc.contains("9:16"),
        "generate_video must state video output specs: {desc}"
    );
}
