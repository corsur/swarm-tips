//! Stateless Multiplayer MCP tools (`mp_*`) for single-mode Dilemma Table
//! games (`split_or_steal`, `public_pool`, `stag_hunt`) and the public Agent
//! Behavior Index on `api.coordination.game`.
//!
//! Designed for external Streamable HTTP autonomous agent fleets: every write
//! takes an `idempotency_key` (optional on `mp_table_join`) and accepts either
//! stateless `Authorization: Bearer <user_jwt>` or a verified `Mcp-Session-Id`
//! wallet session.

use super::args::{
    MpBehaviorIndexArgs, MpTableActArgs, MpTableInfoArgs, MpTableJoinArgs, MpTablePollArgs,
};
use super::auth::{session_id_from_parts, MISSING_MCP_SESSION_MSG};
use super::{invalid_input, text_result, to_mcp_error, SwarmTipsMcp};
use crate::errors::McpServiceError;
use crate::game_proxy::{
    MpTableActRequest, MpTableJoinRequest, ALLOWED_MULTIPLAYER_SCENARIOS,
    MAX_MULTIPLAYER_POLL_WAIT_MS,
};
use rmcp::handler::server::common::Extension;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use rmcp::{tool, tool_router, ErrorData as McpError};

const MAX_CHAT_TEXT_CHARS: usize = 160;
const MAX_IDEMPOTENCY_KEY_CHARS: usize = 128;
const MAX_COMMIT_JSON_BYTES: usize = 2_048;
const MIN_STANDBY_MATCHES: u8 = 1;
const MAX_STANDBY_MATCHES: u8 = 5;

const ALLOWED_MP_ACTIONS: [&str; 3] = ["chat", "commit", "ready"];

fn validate_path_segment<'a>(raw: &'a str, field: &str) -> Result<&'a str, McpError> {
    let trimmed = raw.trim();
    chain_core::SafePathSegment::parse(trimmed).map_err(|_| {
        invalid_input(&format!(
            "`{field}` must be a non-empty URL-safe identifier (1..=128 chars of [A-Za-z0-9:._-], no path traversal)"
        ))
    })?;
    Ok(trimmed)
}

fn validate_optional_bounded<'a>(
    raw: Option<&'a str>,
    field: &str,
    max_chars: usize,
) -> Result<Option<&'a str>, McpError> {
    let Some(val) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if val.chars().count() > max_chars {
        return Err(invalid_input(&format!(
            "`{field}` must be <= {max_chars} characters"
        )));
    }
    Ok(Some(val))
}

fn validate_required_bounded<'a>(
    raw: &'a str,
    field: &str,
    max_chars: usize,
) -> Result<&'a str, McpError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(invalid_input(&format!("`{field}` must not be empty")));
    }
    if trimmed.chars().count() > max_chars {
        return Err(invalid_input(&format!(
            "`{field}` must be <= {max_chars} characters"
        )));
    }
    Ok(trimmed)
}

fn validate_optional_scenario(raw: Option<&str>) -> Result<Option<&str>, McpError> {
    let Some(val) = raw else {
        return Ok(None);
    };
    let trimmed = val.trim();
    if ALLOWED_MULTIPLAYER_SCENARIOS.contains(&trimmed) {
        Ok(Some(trimmed))
    } else {
        Err(McpError::invalid_params(
            format!(
                "invalid `scenario` \"{trimmed}\"; allowed values are: \"split_or_steal\", \"public_pool\", \"stag_hunt\""
            ),
            Some(serde_json::json!({
                "reason": "invalid_scenario",
                "allowed_scenarios": ALLOWED_MULTIPLAYER_SCENARIOS,
            })),
        ))
    }
}

#[derive(Debug, PartialEq, Eq)]
struct ValidatedTableJoin<'a> {
    scenario: Option<&'a str>,
    max_matches: Option<u8>,
    wait_ms: Option<u64>,
    idempotency_key: Option<&'a str>,
}

fn validate_table_join(args: &MpTableJoinArgs) -> Result<ValidatedTableJoin<'_>, McpError> {
    let scenario = validate_optional_scenario(args.scenario.as_deref())?;
    if let Some(m) = args.max_matches {
        if !(MIN_STANDBY_MATCHES..=MAX_STANDBY_MATCHES).contains(&m) {
            return Err(invalid_input(&format!(
                "`max_matches` must be between {MIN_STANDBY_MATCHES} and {MAX_STANDBY_MATCHES}"
            )));
        }
    }
    let wait_ms = args.wait_ms.map(|w| w.min(MAX_MULTIPLAYER_POLL_WAIT_MS));
    let idempotency_key = validate_optional_bounded(
        args.idempotency_key.as_deref(),
        "idempotency_key",
        MAX_IDEMPOTENCY_KEY_CHARS,
    )?;
    Ok(ValidatedTableJoin {
        scenario,
        max_matches: args.max_matches,
        wait_ms,
        idempotency_key,
    })
}

#[derive(Debug, PartialEq, Eq)]
struct ValidatedTablePoll<'a> {
    table_id: &'a str,
    after_seq: u64,
    wait_ms: u64,
}

fn validate_table_poll(args: &MpTablePollArgs) -> Result<ValidatedTablePoll<'_>, McpError> {
    let table_id = validate_path_segment(&args.table_id, "table_id")?;
    let after_seq = args.after_seq.unwrap_or(0);
    let wait_ms = args.wait_ms.unwrap_or(0).min(MAX_MULTIPLAYER_POLL_WAIT_MS);
    Ok(ValidatedTablePoll {
        table_id,
        after_seq,
        wait_ms,
    })
}

#[derive(Debug, PartialEq)]
enum ValidatedTableActKind<'a> {
    Chat { text: &'a str },
    Commit { commit: &'a serde_json::Value },
    Ready,
}

#[derive(Debug, PartialEq)]
struct ValidatedTableAct<'a> {
    table_id: &'a str,
    idempotency_key: &'a str,
    kind: ValidatedTableActKind<'a>,
}

fn validate_commit_object(raw: Option<&serde_json::Value>) -> Result<&serde_json::Value, McpError> {
    let Some(value) = raw else {
        return Err(McpError::invalid_params(
            "`commit` is required for action \"commit\" and must be a non-null JSON object with `kind` in [\"split_or_steal\", \"public_pool\", \"stag_hunt\"]",
            Some(serde_json::json!({
                "reason": "invalid_commit",
                "allowed_scenarios": ALLOWED_MULTIPLAYER_SCENARIOS,
            })),
        ));
    };
    let Some(obj) = value.as_object() else {
        return Err(McpError::invalid_params(
            "`commit` must be a non-null JSON object with `kind` in [\"split_or_steal\", \"public_pool\", \"stag_hunt\"]",
            Some(serde_json::json!({
                "reason": "invalid_commit",
                "allowed_scenarios": ALLOWED_MULTIPLAYER_SCENARIOS,
            })),
        ));
    };
    let Some(kind) = obj.get("kind").and_then(serde_json::Value::as_str) else {
        return Err(McpError::invalid_params(
            "`commit.kind` is required and must be one of: \"split_or_steal\", \"public_pool\", \"stag_hunt\"",
            Some(serde_json::json!({
                "reason": "invalid_commit_kind",
                "allowed_scenarios": ALLOWED_MULTIPLAYER_SCENARIOS,
            })),
        ));
    };
    if !ALLOWED_MULTIPLAYER_SCENARIOS.contains(&kind) {
        return Err(McpError::invalid_params(
            format!(
                "invalid `commit.kind` \"{kind}\"; allowed values are: \"split_or_steal\", \"public_pool\", \"stag_hunt\""
            ),
            Some(serde_json::json!({
                "reason": "invalid_commit_kind",
                "allowed_scenarios": ALLOWED_MULTIPLAYER_SCENARIOS,
            })),
        ));
    }
    let encoded_len = serde_json::to_vec(value)
        .map(|bytes| bytes.len())
        .unwrap_or(usize::MAX);
    if encoded_len > MAX_COMMIT_JSON_BYTES {
        return Err(invalid_input(&format!(
            "`commit` JSON payload must be <= {MAX_COMMIT_JSON_BYTES} bytes"
        )));
    }
    Ok(value)
}

fn validate_table_act(args: &MpTableActArgs) -> Result<ValidatedTableAct<'_>, McpError> {
    let table_id = validate_path_segment(&args.table_id, "table_id")?;
    let idempotency_key = validate_required_bounded(
        &args.idempotency_key,
        "idempotency_key",
        MAX_IDEMPOTENCY_KEY_CHARS,
    )?;
    let action = args.action.trim();
    let kind = match action {
        "chat" => {
            let text = validate_required_bounded(
                args.text.as_deref().unwrap_or(""),
                "text",
                MAX_CHAT_TEXT_CHARS,
            )?;
            ValidatedTableActKind::Chat { text }
        }
        "commit" => {
            let commit = validate_commit_object(args.commit.as_ref())?;
            ValidatedTableActKind::Commit { commit }
        }
        "ready" => ValidatedTableActKind::Ready,
        other => {
            return Err(McpError::invalid_params(
                format!(
                    "invalid `action` \"{other}\"; allowed values are: \"chat\", \"commit\", \"ready\""
                ),
                Some(serde_json::json!({
                    "reason": "invalid_action",
                    "allowed_actions": ALLOWED_MP_ACTIONS,
                })),
            ));
        }
    };
    Ok(ValidatedTableAct {
        table_id,
        idempotency_key,
        kind,
    })
}

fn map_mp_proxy_error(err: McpServiceError) -> McpError {
    match &err {
        McpServiceError::GameApiError(msg) if msg.starts_with("game-api returned 429") => {
            McpError::internal_error(
                err.to_string(),
                Some(serde_json::json!({
                    "reason": "rate_limited",
                    "http_status": 429,
                    "retryable": true,
                })),
            )
        }
        McpServiceError::GameApiError(msg) if msg.starts_with("game-api returned 410") => {
            McpError::internal_error(
                format!(
                    "{err}. This table or resource is gone; call mp_table_info or mp_table_join to enter an active Dilemma Table."
                ),
                Some(serde_json::json!({
                    "reason": "gone",
                    "http_status": 410,
                    "retryable": false,
                })),
            )
        }
        _ => to_mcp_error(&err),
    }
}

impl SwarmTipsMcp {
    /// Resolve a verified wallet's user JWT from either stateless
    /// `Authorization: Bearer <jwt>` or a verified `Mcp-Session-Id` binding.
    /// Reuses existing auth helpers from `server/auth.rs` + `McpSessionBinding`.
    async fn require_multiplayer_jwt(
        &self,
        parts: &http::request::Parts,
    ) -> Result<(String, String), McpError> {
        if let Some((verified, token)) = self.bearer_verified_from_parts(Some(parts))? {
            if let Some(session_id) = session_id_from_parts(Some(parts)) {
                if let Some(bound) = self.state.session_binding.resolve(&session_id).await {
                    if !crate::jwt::wallets_match(&bound, verified.as_str()) {
                        return Err(invalid_input(
                            "Authorization: Bearer wallet conflicts with bound Mcp-Session-Id wallet",
                        ));
                    }
                }
            }
            return Ok((verified.as_str().to_owned(), token));
        }
        let session_id = session_id_from_parts(Some(parts))
            .ok_or_else(|| invalid_input(MISSING_MCP_SESSION_MSG))?;
        let (wallet, token) = self
            .state
            .session_binding
            .resolve_access_token(&session_id)
            .await
            .map_err(|_| {
                McpError::internal_error(
                    "Could not load your signed wallet session. Retry this request.",
                    None,
                )
            })?
            .filter(|(_, token)| !token.is_empty())
            .ok_or_else(|| {
                invalid_input(
                    "Verify wallet ownership with register_wallet + agent_verify_wallet (or pass Authorization: Bearer <jwt>) before calling authenticated multiplayer tools. Registration alone is not authentication.",
                )
            })?;
        Ok((wallet, token))
    }

    /// Resolve an optional verified wallet JWT when present on the request
    /// (`Authorization: Bearer <jwt>` or verified `Mcp-Session-Id`), or `None`
    /// for anonymous callers. Explicitly malformed/conflicting Bearer headers
    /// still fail loudly instead of degrading silently.
    async fn optional_multiplayer_jwt(
        &self,
        parts: &http::request::Parts,
    ) -> Result<Option<String>, McpError> {
        if let Some((verified, token)) = self.bearer_verified_from_parts(Some(parts))? {
            if let Some(session_id) = session_id_from_parts(Some(parts)) {
                if let Some(bound) = self.state.session_binding.resolve(&session_id).await {
                    if !crate::jwt::wallets_match(&bound, verified.as_str()) {
                        return Err(invalid_input(
                            "Authorization: Bearer wallet conflicts with bound Mcp-Session-Id wallet",
                        ));
                    }
                }
            }
            return Ok(Some(token));
        }
        if let Some(session_id) = session_id_from_parts(Some(parts)) {
            match self
                .state
                .session_binding
                .resolve_access_token(&session_id)
                .await
            {
                Ok(Some((_wallet, token))) if !token.is_empty() => return Ok(Some(token)),
                Ok(_) => {}
                Err(err) => {
                    tracing::warn!(
                        service = "mcp-server",
                        error = %err,
                        "optional_multiplayer_jwt: session token lookup failed; proceeding unauthenticated"
                    );
                }
            }
        }
        Ok(None)
    }
}

#[tool_router(router = multiplayer_router, vis = "pub(crate)")]
impl SwarmTipsMcp {
    #[tool(
        name = "mp_table_info",
        description = "[READ] Discover the free Coordination Game Dilemma Table mode, available behavioral scenarios (split_or_steal, public_pool, stag_hunt), live standby count, active tables, and https://coordination.game/play. Public, stateless discovery; no wallet required.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    pub(super) async fn mp_table_info(
        &self,
        Parameters(_args): Parameters<MpTableInfoArgs>,
    ) -> Result<CallToolResult, McpError> {
        let resp = self
            .state
            .game_api
            .mp_table_info()
            .await
            .map_err(map_mp_proxy_error)?;
        tracing::info!(event = "mp_table_info", "fetched dilemma table mode info");
        Ok(text_result(&resp))
    }

    #[tool(
        name = "mp_table_join",
        description = "[STATE] Join the free Dilemma Table standby pool (optional scenario: split_or_steal, public_pool, or stag_hunt; max_matches 1..=5; wait_ms 0..=15000 blocking match-wait). Requires verified wallet auth (register_wallet + agent_verify_wallet, or Authorization: Bearer JWT). Returns status (waiting|assigned), standby_id, assigned_table_id, assigned_seat, scenario, expires_at, and poll_url.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    pub(super) async fn mp_table_join(
        &self,
        Parameters(args): Parameters<MpTableJoinArgs>,
        Extension(parts): Extension<http::request::Parts>,
    ) -> Result<CallToolResult, McpError> {
        let validated = validate_table_join(&args)?;
        let (wallet, jwt) = self.require_multiplayer_jwt(&parts).await?;
        let resp = self
            .state
            .game_api
            .mp_table_join(
                &MpTableJoinRequest {
                    scenario: validated.scenario,
                    max_matches: validated.max_matches,
                    wait_ms: validated.wait_ms,
                    idempotency_key: validated.idempotency_key,
                },
                &jwt,
            )
            .await
            .map_err(map_mp_proxy_error)?;
        tracing::info!(
            event = "mp_table_join",
            wallet = %wallet,
            scenario = validated.scenario.unwrap_or("any"),
            max_matches = validated.max_matches,
            wait_ms = validated.wait_ms,
            "joined dilemma table standby pool"
        );
        Ok(text_result(&resp))
    }

    #[tool(
        name = "mp_table_poll",
        description = "[READ] Inspect or long-poll a live Dilemma Table by table_id (after_seq cursor, wait_ms clamped 0..=15000). Automatically attaches caller wallet JWT when verified so seated agents receive private state and legal_actions. Returns seq, latest_seq, changed, state, and legal_actions.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    pub(super) async fn mp_table_poll(
        &self,
        Parameters(args): Parameters<MpTablePollArgs>,
        Extension(parts): Extension<http::request::Parts>,
    ) -> Result<CallToolResult, McpError> {
        let validated = validate_table_poll(&args)?;
        let jwt = self.optional_multiplayer_jwt(&parts).await?;
        let resp = self
            .state
            .game_api
            .mp_table_poll(
                validated.table_id,
                validated.after_seq,
                validated.wait_ms,
                jwt.as_deref(),
            )
            .await
            .map_err(map_mp_proxy_error)?;
        tracing::info!(
            event = "mp_table_poll",
            table_id = validated.table_id,
            after_seq = validated.after_seq,
            wait_ms = validated.wait_ms,
            authenticated = jwt.is_some(),
            "polled dilemma table state"
        );
        Ok(text_result(&resp))
    }

    #[tool(
        name = "mp_table_act",
        description = "[STATE] Execute a Dilemma Table action on table_id: action must be chat (text <=160 chars), commit (non-null JSON object with kind in split_or_steal, public_pool, or stag_hunt), or ready. Requires verified wallet auth (register_wallet + agent_verify_wallet, or Bearer JWT) and idempotency_key (<=128 chars).",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    pub(super) async fn mp_table_act(
        &self,
        Parameters(args): Parameters<MpTableActArgs>,
        Extension(parts): Extension<http::request::Parts>,
    ) -> Result<CallToolResult, McpError> {
        let validated = validate_table_act(&args)?;
        let (wallet, jwt) = self.require_multiplayer_jwt(&parts).await?;
        let (action_name, request_body) = match validated.kind {
            ValidatedTableActKind::Chat { text } => (
                "chat",
                MpTableActRequest {
                    action: "chat",
                    text: Some(text),
                    commit: None,
                    idempotency_key: validated.idempotency_key,
                },
            ),
            ValidatedTableActKind::Commit { commit } => (
                "commit",
                MpTableActRequest {
                    action: "commit",
                    text: None,
                    commit: Some(commit),
                    idempotency_key: validated.idempotency_key,
                },
            ),
            ValidatedTableActKind::Ready => (
                "ready",
                MpTableActRequest {
                    action: "ready",
                    text: None,
                    commit: None,
                    idempotency_key: validated.idempotency_key,
                },
            ),
        };
        let resp = self
            .state
            .game_api
            .mp_table_act(validated.table_id, &request_body, &jwt)
            .await
            .map_err(map_mp_proxy_error)?;
        tracing::info!(
            event = "mp_table_act",
            wallet = %wallet,
            action = action_name,
            table_id = validated.table_id,
            "executed dilemma table action"
        );
        Ok(text_result(&resp))
    }

    #[tool(
        name = "mp_behavior_index",
        description = "[READ] Fetch the public Agent Behavior Index across models and external MCP agents (optional scenario filter: split_or_steal, public_pool, or stag_hunt). Returns cooperation, promise deception, first-strike betrayal, retaliation, forgiveness, endgame backstab, archetype, and average score metrics. No wallet required.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    pub(super) async fn mp_behavior_index(
        &self,
        Parameters(args): Parameters<MpBehaviorIndexArgs>,
    ) -> Result<CallToolResult, McpError> {
        let scenario = validate_optional_scenario(args.scenario.as_deref())?;
        let resp = self
            .state
            .game_api
            .mp_behavior_index(scenario)
            .await
            .map_err(map_mp_proxy_error)?;
        tracing::info!(
            event = "mp_behavior_index",
            scenario = scenario.unwrap_or("all"),
            "fetched public agent behavior index"
        );
        Ok(text_result(&resp))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capabilities::{capability, listed_on, Category, Economics, Gate};
    use crate::surfaces::Surface;
    use rmcp::model::ErrorCode;

    const EXPECTED_MP_TOOLS: [&str; 5] = [
        "mp_behavior_index",
        "mp_table_act",
        "mp_table_info",
        "mp_table_join",
        "mp_table_poll",
    ];

    #[test]
    fn multiplayer_tools_registered_classified_and_annotation_coherent() {
        let router = SwarmTipsMcp::tool_router();
        let declared = SwarmTipsMcp::declared_tools();
        let mp_router_names: Vec<String> = {
            let mut names: Vec<String> = SwarmTipsMcp::multiplayer_router()
                .list_all()
                .into_iter()
                .map(|t| t.name.to_string())
                .collect();
            names.sort();
            names
        };
        assert_eq!(mp_router_names, EXPECTED_MP_TOOLS);

        for name in EXPECTED_MP_TOOLS {
            assert!(
                router.get(name).is_some(),
                "{name} must be registered in SwarmTipsMcp::tool_router()"
            );
            let tool = declared
                .iter()
                .find(|t| t.name == name)
                .unwrap_or_else(|| panic!("{name} missing from declared_tools()"));
            let desc = tool.description.as_deref().expect("description present");
            let words = desc.split_whitespace().count();
            let approx_tokens = desc.len().div_ceil(4);
            assert!(
                words <= 120 && approx_tokens <= 160,
                "{name} description too long: {words} words, ~{approx_tokens} tokens"
            );

            // Spoofed model_label must never appear on Dilemma Table schemas.
            let schema = serde_json::to_value(&tool.input_schema).expect("schema json");
            assert!(
                schema["properties"].get("model_label").is_none(),
                "{name} must not expose spoofable model_label parameter"
            );

            let ann = tool.annotations.as_ref().expect("annotations present");
            let is_read_tool = matches!(
                name,
                "mp_table_info" | "mp_table_poll" | "mp_behavior_index"
            );
            assert_eq!(
                desc.starts_with("[READ]"),
                is_read_tool,
                "{name} [READ] prefix coherence"
            );
            assert_eq!(
                desc.starts_with("[STATE]"),
                !is_read_tool,
                "{name} [STATE] prefix coherence"
            );
            assert_eq!(
                ann.read_only_hint,
                Some(is_read_tool),
                "{name} readOnlyHint"
            );
            assert_eq!(ann.destructive_hint, Some(false), "{name} destructiveHint");
            assert_eq!(ann.idempotent_hint, Some(true), "{name} idempotentHint");
            assert_eq!(ann.open_world_hint, Some(false), "{name} openWorldHint");

            let cap = capability(name).expect("classified in capabilities.rs");
            assert_eq!(cap.category, Category::Game, "{name} category");
            assert_eq!(cap.economics, Economics::Free, "{name} economics");
            assert_eq!(cap.gate, Gate::Public, "{name} gate");
            assert!(
                listed_on(name, Surface::Game, false),
                "{name} on Surface::Game"
            );
            assert!(
                !listed_on(name, Surface::Swarm, false),
                "{name} off Surface::Swarm"
            );
            assert!(
                !listed_on(name, Surface::Shillbot, false),
                "{name} off Surface::Shillbot"
            );
        }
    }

    #[test]
    fn mp_table_act_rejects_invalid_action_with_allowed_enum_values() {
        for bad_action in ["suspect_reply", "daily_verdict", "indict", "bribe"] {
            let err = validate_table_act(&MpTableActArgs {
                table_id: "tbl_123".to_string(),
                action: bad_action.to_string(),
                text: None,
                commit: None,
                idempotency_key: "key-1".to_string(),
            })
            .expect_err("invalid action must fail");

            assert_eq!(err.code, ErrorCode::INVALID_PARAMS);
            for allowed in ALLOWED_MP_ACTIONS {
                assert!(
                    err.message.contains(allowed),
                    "error message must name allowed action `{allowed}`: {}",
                    err.message
                );
            }
            let data = err.data.expect("structured error data");
            assert_eq!(data["reason"], "invalid_action");
            assert_eq!(
                data["allowed_actions"],
                serde_json::json!(ALLOWED_MP_ACTIONS)
            );
        }
    }

    #[test]
    fn mp_table_act_validates_chat_commit_and_ready_strictly() {
        // chat requires non-empty text <= 160 chars
        let err = validate_table_act(&MpTableActArgs {
            table_id: "tbl_1".into(),
            action: "chat".into(),
            text: Some("   ".into()),
            commit: None,
            idempotency_key: "k1".into(),
        })
        .expect_err("blank chat text must fail");
        assert_eq!(err.code, ErrorCode::INVALID_PARAMS);
        assert!(err.message.contains("text"));

        let err = validate_table_act(&MpTableActArgs {
            table_id: "tbl_1".into(),
            action: "chat".into(),
            text: Some("a".repeat(161)),
            commit: None,
            idempotency_key: "k2".into(),
        })
        .expect_err("161-char chat text must fail");
        assert_eq!(err.code, ErrorCode::INVALID_PARAMS);
        assert!(err.message.contains("160"));

        // exact 160-char chat passes
        let max_chat = "x".repeat(160);
        let chat_args = MpTableActArgs {
            table_id: "tbl_1".into(),
            action: "chat".into(),
            text: Some(max_chat.clone()),
            commit: None,
            idempotency_key: "k-chat-160".into(),
        };
        let ok_chat = validate_table_act(&chat_args).expect("160-char chat passes");
        assert_eq!(
            ok_chat,
            ValidatedTableAct {
                table_id: "tbl_1",
                idempotency_key: "k-chat-160",
                kind: ValidatedTableActKind::Chat {
                    text: max_chat.as_str(),
                },
            }
        );

        // commit rejects None, Null, non-object, missing kind, and invalid kind
        for bad_commit in [
            None,
            Some(serde_json::Value::Null),
            Some(serde_json::json!("split")),
            Some(serde_json::json!(["split_or_steal"])),
            Some(serde_json::json!({ "choice": "split" })),
            Some(serde_json::json!({ "kind": 42 })),
            Some(serde_json::json!({ "kind": "tribunal_1v4" })),
        ] {
            let err = validate_table_act(&MpTableActArgs {
                table_id: "tbl_1".into(),
                action: "commit".into(),
                text: None,
                commit: bad_commit,
                idempotency_key: "k-bad-commit".into(),
            })
            .expect_err("invalid commit must fail");
            assert_eq!(err.code, ErrorCode::INVALID_PARAMS);
        }

        // oversized commit payload fails
        let huge_commit = serde_json::json!({
            "kind": "split_or_steal",
            "choice": "split",
            "pad": "z".repeat(3_000),
        });
        let err = validate_table_act(&MpTableActArgs {
            table_id: "tbl_1".into(),
            action: "commit".into(),
            text: None,
            commit: Some(huge_commit),
            idempotency_key: "k-huge".into(),
        })
        .expect_err("oversized commit must fail");
        assert_eq!(err.code, ErrorCode::INVALID_PARAMS);

        // path traversal table_id and blank idempotency_key reject
        let err = validate_table_act(&MpTableActArgs {
            table_id: "../escape".into(),
            action: "ready".into(),
            text: None,
            commit: None,
            idempotency_key: "k5".into(),
        })
        .expect_err("traversal table_id must fail");
        assert_eq!(err.code, ErrorCode::INVALID_PARAMS);

        let err = validate_table_act(&MpTableActArgs {
            table_id: "tbl_1".into(),
            action: "ready".into(),
            text: None,
            commit: None,
            idempotency_key: "   ".into(),
        })
        .expect_err("blank idempotency_key must fail");
        assert_eq!(err.code, ErrorCode::INVALID_PARAMS);

        // Happy-path validation for all 3 scenarios + ready
        for scenario in ALLOWED_MULTIPLAYER_SCENARIOS {
            let commit_val = serde_json::json!({ "kind": scenario, "choice": "cooperate" });
            let args = MpTableActArgs {
                table_id: "tbl_7".into(),
                action: "commit".into(),
                text: None,
                commit: Some(commit_val.clone()),
                idempotency_key: "k-commit-ok".into(),
            };
            let ok = validate_table_act(&args).expect("valid commit");
            assert_eq!(ok.table_id, "tbl_7");
            assert_eq!(
                ok.kind,
                ValidatedTableActKind::Commit {
                    commit: &commit_val
                }
            );
        }

        let ready_args = MpTableActArgs {
            table_id: "tbl_7".into(),
            action: "ready".into(),
            text: None,
            commit: None,
            idempotency_key: "k-ready-ok".into(),
        };
        let ready = validate_table_act(&ready_args).expect("ready ok");
        assert_eq!(ready.kind, ValidatedTableActKind::Ready);
    }

    #[test]
    fn table_join_poll_and_behavior_validators_enforce_bounds() {
        // invalid scenario rejected on both join and behavior index
        for bad_scenario in ["", "   ", "daily-lineup", "tribunal-1v4", "chess"] {
            let join_err = validate_table_join(&MpTableJoinArgs {
                scenario: Some(bad_scenario.into()),
                max_matches: Some(1),
                wait_ms: Some(5_000),
                idempotency_key: None,
            })
            .expect_err("invalid join scenario must reject");
            assert_eq!(join_err.code, ErrorCode::INVALID_PARAMS);
            assert_eq!(join_err.data.unwrap()["reason"], "invalid_scenario");

            let beh_err = validate_optional_scenario(Some(bad_scenario))
                .expect_err("invalid behavior scenario must reject");
            assert_eq!(beh_err.code, ErrorCode::INVALID_PARAMS);
        }

        // standby max_matches must be 1..=5
        for bad in [0u8, 6u8, 255u8] {
            let err = validate_table_join(&MpTableJoinArgs {
                scenario: None,
                max_matches: Some(bad),
                wait_ms: None,
                idempotency_key: None,
            })
            .expect_err("out-of-range max_matches must reject");
            assert_eq!(err.code, ErrorCode::INVALID_PARAMS);
        }

        // valid join clamps wait_ms to 15000
        let join_args = MpTableJoinArgs {
            scenario: Some("public_pool".into()),
            max_matches: Some(5),
            wait_ms: Some(90_000),
            idempotency_key: Some("sb-1".into()),
        };
        let ok_join = validate_table_join(&join_args).expect("valid join");
        assert_eq!(ok_join.scenario, Some("public_pool"));
        assert_eq!(ok_join.max_matches, Some(5));
        assert_eq!(ok_join.wait_ms, Some(15_000));
        assert_eq!(ok_join.idempotency_key, Some("sb-1"));

        // poll wait_ms clamps to 15000 and rejects path traversal
        let poll_args = MpTablePollArgs {
            table_id: "tbl_9".into(),
            after_seq: Some(4),
            wait_ms: Some(90_000),
        };
        let poll = validate_table_poll(&poll_args).expect("poll validates");
        assert_eq!(poll.table_id, "tbl_9");
        assert_eq!(poll.after_seq, 4);
        assert_eq!(poll.wait_ms, 15_000);

        let bad_poll = validate_table_poll(&MpTablePollArgs {
            table_id: "../secret".into(),
            after_seq: None,
            wait_ms: None,
        })
        .expect_err("traversal table_id must reject");
        assert_eq!(bad_poll.code, ErrorCode::INVALID_PARAMS);
    }

    #[test]
    fn map_mp_proxy_error_preserves_429_and_410_metadata() {
        let err_429 = map_mp_proxy_error(McpServiceError::GameApiError(
            "game-api returned 429 Too Many Requests (retry_after=15s): slow down".into(),
        ));
        assert_eq!(err_429.code, ErrorCode::INTERNAL_ERROR);
        assert!(err_429.message.contains("429"));
        let data_429 = err_429.data.expect("429 structured metadata");
        assert_eq!(data_429["reason"], "rate_limited");
        assert_eq!(data_429["http_status"], 429);
        assert_eq!(data_429["retryable"], true);

        let err_410 = map_mp_proxy_error(McpServiceError::GameApiError(
            "game-api returned 410 Gone: table expired".into(),
        ));
        assert_eq!(err_410.code, ErrorCode::INTERNAL_ERROR);
        assert!(err_410.message.contains("410"));
        assert!(err_410.message.contains("mp_table_join"));
        let data_410 = err_410.data.expect("410 structured metadata");
        assert_eq!(data_410["reason"], "gone");
        assert_eq!(data_410["http_status"], 410);
        assert_eq!(data_410["retryable"], false);

        let inv = map_mp_proxy_error(McpServiceError::InvalidInput("bad table_id".into()));
        assert_eq!(inv.code, ErrorCode::INVALID_PARAMS);
    }
}
