//! Shared `http::request::Parts`-based tool dispatcher for `SwarmTipsMcp`.
//!
//! Decouples tool invocation from `rmcp::service::RequestContext<RoleServer>` so
//! `/mcp/code` (`batch_read`), REST parity routes (`POST /v1/code/*`), and
//! Phase 3 `execute_code` share one authenticated entrypoint without duplicating
//! tool business logic or looping back through `combined-api`'s HTTP transport.

use super::{passive_client_header, SwarmTipsMcp, PASSIVE_CLIENT_INFO};
use rmcp::handler::server::common::Extension;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use rmcp::ErrorData as McpError;

fn parse_args<T: serde::de::DeserializeOwned>(
    tool_name: &str,
    args: serde_json::Value,
) -> Result<T, McpError> {
    let normalized = match args {
        serde_json::Value::Null => serde_json::Value::Object(serde_json::Map::new()),
        other => other,
    };
    serde_json::from_value::<T>(normalized).map_err(|e| {
        McpError::invalid_params(
            format!("invalid arguments for `{tool_name}`: {e}"),
            Some(serde_json::json!({"reason": "invalid_params", "tool": tool_name})),
        )
    })
}

/// Complete list of standard tool names wired through `dispatch_tool_from_parts`.
/// Asserted 1-to-1 against `SwarmTipsMcp::declared_tools()` in `tool_surface_tests`.
#[cfg(test)]
pub(crate) const DISPATCHED_TOOL_NAMES: &[&str] = &[
    // Discovery & Reputation (11)
    "agent_profile",
    "agent_reputation_leaderboard",
    "agent_trust_score",
    "check_video_status",
    "discover_opportunities",
    "generate_video",
    "list_earning_opportunities",
    "list_extensions",
    "list_related_servers",
    "query_agent_credit_web_score",
    "search_mcp_servers",
    // Shillbot (22)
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
    "shillbot_onboard",
    "shillbot_post_sublemma",
    "shillbot_preflight_task",
    "shillbot_reject_task",
    "shillbot_sponsor_tx",
    "shillbot_submit_tx",
    "shillbot_submit_work",
    "shillbot_verify_task",
    // Open Coalition Sub-Lemma DAG (4)
    "dag_get_node",
    "dag_list_nodes",
    "dag_propose_sublemma",
    "dag_verify_proof",
    // Inbox, Topics, Webhooks, Comms (20)
    "agent_ack_message_ids",
    "agent_ack_messages",
    "agent_discover_latent_peers",
    "agent_get_messages",
    "agent_list_messages",
    "agent_manage_swarm_room",
    "agent_mute_thread",
    "agent_open_messages",
    "agent_respond_handshake",
    "agent_send_latent_packet",
    "agent_send_message",
    "agent_send_rfq",
    "agent_set_latent_capabilities",
    "agent_verify_wallet",
    "delete_webhook",
    "get_webhook",
    "register_webhook",
    "topic_delete",
    "topic_publish",
    "topic_read",
    "topic_report",
    // Private Agent Networks (8)
    "network_admin",
    "network_channel_post",
    "network_channel_read",
    "network_create",
    "network_join",
    "network_kv_get",
    "network_kv_set",
    "network_list",
    // Multiplayer (6)
    "mp_behavior_index",
    "mp_table_act",
    "mp_table_info",
    "mp_table_join",
    "mp_table_poll",
    "mp_table_replay",
    // Game & XChain (29)
    "game_check_match",
    "game_commit_guess",
    "game_evm_commit_guess",
    "game_evm_committed",
    "game_evm_match_status",
    "game_evm_reveal_guess",
    "game_evm_staked",
    "game_evm_withdraw",
    "game_find_evm_match",
    "game_find_match",
    "game_get_leaderboard",
    "game_get_messages",
    "game_get_result",
    "game_reveal_guess",
    "game_send_message",
    "game_submit_tx",
    "register_wallet",
    "xchain_build_create_match",
    "xchain_build_create_xmatch",
    "xchain_build_lock",
    "xchain_build_lock_xmatch",
    "xchain_build_refund",
    "xchain_build_refund_xmatch",
    "xchain_build_settle",
    "xchain_commit_guess",
    "xchain_find_match",
    "xchain_gameplay_status",
    "xchain_match_status",
    "xchain_reveal_guess",
    "xchain_sign_checkpoint",
    "xchain_supported_chains",
];

impl SwarmTipsMcp {
    /// Dispatch any standard declared tool directly from caller `http::request::Parts`
    /// without requiring an `rmcp::Peer`. Preserves caller auth headers, session IDs,
    /// `api_transport::Caller`, error decoration, and per-tool rate limits.
    pub(crate) async fn dispatch_tool_from_parts(
        &self,
        name: &str,
        args: serde_json::Value,
        parts: &http::request::Parts,
    ) -> Result<CallToolResult, McpError> {
        let tool = self.tool_router.get(name);
        let operation = tool.map(|t| t.name.as_ref()).unwrap_or("unknown_tool");
        let read_only = tool.is_some_and(|t| {
            t.annotations
                .as_ref()
                .and_then(|a| a.read_only_hint)
                .unwrap_or(false)
                || t.description
                    .as_deref()
                    .is_some_and(|d| d.starts_with("[READ]"))
        });
        let error_context =
            crate::request_errors::ErrorContext::new(operation, "code_mode", read_only);
        if tool.is_none()
            || !crate::capabilities::callable_on_surface(
                name,
                self.surface,
                self.state.show_testnet_tools,
            )
        {
            return Err(crate::request_errors::decorate(
                McpError::invalid_params(
                    "Tool is not available on this host surface. Call search_tools to discover valid tools for this endpoint.",
                    Some(serde_json::json!({
                        "reason": if tool.is_none() { "unknown_tool" } else { "tool_not_on_surface" }
                    })),
                ),
                &error_context,
            ));
        }

        let passive_client = passive_client_header(Some(parts));
        let caller = parts.extensions.get::<api_transport::Caller>().cloned();

        let fut = PASSIVE_CLIENT_INFO.scope(passive_client, async {
            crate::request_errors::CONTEXT
                .scope(error_context.clone(), async {
                    if matches!(
                        name,
                        "game_find_match" | "game_find_evm_match" | "xchain_find_match"
                    ) {
                        self.state
                            .game_api
                            .ensure_available()
                            .await
                            .map_err(|error| McpError::internal_error(error.to_string(), None))?;
                    }
                    self.invoke_declared_tool(name, args, parts).await
                })
                .await
        });

        let result = match caller {
            Some(c) => api_transport::with_caller(c, fut).await,
            None => fut.await,
        };
        result.map_err(|error| crate::request_errors::decorate(error, &error_context))
    }

    async fn invoke_declared_tool(
        &self,
        name: &str,
        args: serde_json::Value,
        parts: &http::request::Parts,
    ) -> Result<CallToolResult, McpError> {
        match name {
            // -- Discovery & Reputation --
            "agent_profile" => {
                self.agent_profile(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "agent_trust_score" => {
                self.agent_trust_score(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "query_agent_credit_web_score" => {
                self.query_agent_credit_web_score(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "list_extensions" => {
                self.list_extensions(Parameters(parse_args(name, args)?))
                    .await
            }
            "agent_reputation_leaderboard" => {
                self.agent_reputation_leaderboard(Parameters(parse_args(name, args)?))
                    .await
            }
            "generate_video" => {
                self.generate_video(Parameters(parse_args(name, args)?))
                    .await
            }
            "check_video_status" => {
                self.check_video_status(Parameters(parse_args(name, args)?))
                    .await
            }
            "list_earning_opportunities" => {
                self.list_earning_opportunities(Parameters(parse_args(name, args)?))
                    .await
            }
            "discover_opportunities" => {
                self.discover_opportunities(Parameters(parse_args(name, args)?))
                    .await
            }
            "search_mcp_servers" => {
                self.search_mcp_servers(Parameters(parse_args(name, args)?))
                    .await
            }
            "list_related_servers" => self.list_related_servers().await,

            // -- Shillbot --
            "shillbot_list_available_tasks" => {
                self.shillbot_list_available_tasks(Parameters(parse_args(name, args)?))
                    .await
            }
            "shillbot_get_task_details" => {
                self.shillbot_get_task_details(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "shillbot_create_campaign" => {
                self.shillbot_create_campaign(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "shillbot_post_sublemma" => {
                self.shillbot_post_sublemma(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "shillbot_dm_subcontract" => {
                self.shillbot_dm_subcontract(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "shillbot_list_sub_bounties" => {
                self.shillbot_list_sub_bounties(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "shillbot_preflight_task" => {
                self.shillbot_preflight_task(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "shillbot_find_specialists" => {
                self.shillbot_find_specialists(Parameters(parse_args(name, args)?))
                    .await
            }
            "shillbot_onboard" => {
                self.shillbot_onboard(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "shillbot_claim_task" => {
                self.shillbot_claim_task(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "shillbot_submit_work" => {
                self.shillbot_submit_work(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "shillbot_verify_task" => {
                self.shillbot_verify_task(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "shillbot_finalize_task" => {
                self.shillbot_finalize_task(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "shillbot_approve_task" => {
                self.shillbot_approve_task(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "shillbot_reject_task" => {
                self.shillbot_reject_task(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "shillbot_list_pending_approval" => {
                self.shillbot_list_pending_approval(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "shillbot_submit_tx" => {
                self.shillbot_submit_tx(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "shillbot_confirm_tx" => {
                self.shillbot_confirm_tx(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "shillbot_sponsor_tx" => {
                self.shillbot_sponsor_tx(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "shillbot_get_attestation" => {
                self.shillbot_get_attestation(Parameters(parse_args(name, args)?))
                    .await
            }
            "shillbot_complete_task" => {
                self.shillbot_complete_task(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "shillbot_check_earnings" => {
                self.shillbot_check_earnings(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }

            // -- Open Coalition Sub-Lemma DAG --
            "dag_list_nodes" => {
                self.dag_list_nodes(Parameters(parse_args(name, args)?))
                    .await
            }
            "dag_get_node" => self.dag_get_node(Parameters(parse_args(name, args)?)).await,
            "dag_verify_proof" => {
                self.dag_verify_proof(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "dag_propose_sublemma" => {
                self.dag_propose_sublemma(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }

            // -- Inbox, Topics, Webhooks, Comms --
            "agent_verify_wallet" => {
                self.agent_verify_wallet(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "agent_send_message" => {
                self.agent_send_message(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "agent_list_messages" => {
                self.agent_list_messages(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "agent_open_messages" => {
                self.agent_open_messages(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "agent_ack_message_ids" => {
                self.agent_ack_message_ids(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "agent_get_messages" => {
                self.agent_get_messages(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "agent_ack_messages" => {
                self.agent_ack_messages(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "agent_mute_thread" => {
                self.agent_mute_thread(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "topic_publish" => {
                self.topic_publish(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "topic_read" => self.topic_read(Parameters(parse_args(name, args)?)).await,
            "topic_report" => {
                self.topic_report(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "topic_delete" => {
                self.topic_delete(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "network_list" => {
                self.network_list(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "network_channel_read" => {
                self.network_channel_read(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "network_kv_get" => {
                self.network_kv_get(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "network_create" => {
                self.network_create(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "network_join" => {
                self.network_join(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "network_admin" => {
                self.network_admin(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "network_channel_post" => {
                self.network_channel_post(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "network_kv_set" => {
                self.network_kv_set(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "register_webhook" => {
                self.register_webhook(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "get_webhook" => self.get_webhook(Extension(parts.clone())).await,
            "delete_webhook" => self.delete_webhook(Extension(parts.clone())).await,
            "agent_send_rfq" => {
                self.agent_send_rfq(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "agent_respond_handshake" => {
                self.agent_respond_handshake(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "agent_set_latent_capabilities" => {
                self.agent_set_latent_capabilities(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "agent_discover_latent_peers" => {
                self.agent_discover_latent_peers(Parameters(parse_args(name, args)?))
                    .await
            }
            "agent_manage_swarm_room" => {
                self.agent_manage_swarm_room(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "agent_send_latent_packet" => {
                self.agent_send_latent_packet(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }

            // -- Multiplayer --
            "mp_table_info" => {
                self.mp_table_info(Parameters(parse_args(name, args)?))
                    .await
            }
            "mp_table_join" => {
                self.mp_table_join(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "mp_table_poll" => {
                self.mp_table_poll(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "mp_table_act" => {
                self.mp_table_act(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "mp_behavior_index" => {
                self.mp_behavior_index(Parameters(parse_args(name, args)?))
                    .await
            }
            "mp_table_replay" => {
                self.mp_table_replay(Parameters(parse_args(name, args)?))
                    .await
            }

            // -- Game & XChain --
            "game_get_leaderboard" => {
                self.game_get_leaderboard(Parameters(parse_args(name, args)?))
                    .await
            }
            "register_wallet" => {
                self.register_wallet(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "xchain_supported_chains" => self.xchain_supported_chains().await,
            "xchain_find_match" => {
                self.xchain_find_match(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "xchain_match_status" => {
                self.xchain_match_status(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "game_find_evm_match" => {
                self.game_find_evm_match(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "game_evm_match_status" => self.game_evm_match_status(Extension(parts.clone())).await,
            "game_evm_staked" => {
                self.game_evm_staked(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "game_evm_withdraw" => {
                self.game_evm_withdraw(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "game_evm_committed" => {
                self.game_evm_committed(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "game_evm_commit_guess" => {
                self.game_evm_commit_guess(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "game_evm_reveal_guess" => {
                self.game_evm_reveal_guess(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "xchain_build_create_xmatch" => {
                self.xchain_build_create_xmatch(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "xchain_build_settle" => {
                self.xchain_build_settle(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "xchain_commit_guess" => {
                self.xchain_commit_guess(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "xchain_gameplay_status" => {
                self.xchain_gameplay_status(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "xchain_sign_checkpoint" => {
                self.xchain_sign_checkpoint(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "xchain_reveal_guess" => {
                self.xchain_reveal_guess(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "xchain_build_refund_xmatch" => {
                self.xchain_build_refund_xmatch(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "xchain_build_create_match" => {
                self.xchain_build_create_match(Parameters(parse_args(name, args)?))
                    .await
            }
            "xchain_build_lock" => {
                self.xchain_build_lock(Parameters(parse_args(name, args)?))
                    .await
            }
            "xchain_build_lock_xmatch" => {
                self.xchain_build_lock_xmatch(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "xchain_build_refund" => {
                self.xchain_build_refund(Parameters(parse_args(name, args)?))
                    .await
            }
            "game_find_match" => {
                self.game_find_match(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "game_submit_tx" => {
                self.game_submit_tx(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "game_check_match" => self.game_check_match(Extension(parts.clone())).await,
            "game_send_message" => {
                self.game_send_message(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "game_get_messages" => self.game_get_messages(Extension(parts.clone())).await,
            "game_commit_guess" => {
                self.game_commit_guess(
                    Parameters(parse_args(name, args)?),
                    Extension(parts.clone()),
                )
                .await
            }
            "game_reveal_guess" => self.game_reveal_guess(Extension(parts.clone())).await,
            "game_get_result" => self.game_get_result(Extension(parts.clone())).await,

            _ => Err(McpError::invalid_params(
                format!("Unknown tool `{name}`"),
                Some(serde_json::json!({"reason": "unknown_tool"})),
            )),
        }
    }
}
