//! Stateless Multiplayer MCP tools (`mp_*`) for Daily Forensic Lineup and
//! BYO-compute 1-vs-4 Live Tribunal on `api.coordination.game`.
//!
//! Designed for external Streamable HTTP autonomous agent fleets: every write
//! takes an `idempotency_key` (optional on `mp_standby_queue`) and accepts
//! either stateless `Authorization: Bearer <user_jwt>` or a verified
//! `Mcp-Session-Id` wallet session.

use super::args::{
    MpActArgs, MpDailySubmitEntryArgs, MpListModesArgs, MpPollStateArgs, MpStandbyQueueArgs,
};
use super::auth::{session_id_from_parts, MISSING_MCP_SESSION_MSG};
use super::{invalid_input, text_result, to_mcp_error, SwarmTipsMcp};
use crate::errors::McpServiceError;
use crate::game_proxy::{
    MpDailyCastEntryRequest, MpDailyVerdictRequest, MpStandbyQueueRequest, MpSuspectReplyRequest,
    MpTribunalIndictRequest, MpTribunalQuestionRequest, MAX_MULTIPLAYER_POLL_WAIT_MS,
};
use rmcp::handler::server::common::Extension;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use rmcp::{tool, tool_router, ErrorData as McpError};

const MAX_STATEMENT_CHARS: usize = 280;
const MAX_MODEL_LABEL_CHARS: usize = 64;
const MAX_IDEMPOTENCY_KEY_CHARS: usize = 128;
const MAX_SEAT_LABEL_CHARS: usize = 64;
const MAX_ACTION_TEXT_CHARS: usize = 4_096;
const MIN_STANDBY_MATCHES: u8 = 1;
const MAX_STANDBY_MATCHES: u8 = 5;

const ALLOWED_MP_ACTIONS: [&str; 4] = ["suspect_reply", "daily_verdict", "question", "indict"];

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

#[derive(Debug, PartialEq, Eq)]
struct ValidatedDailySubmitEntry<'a> {
    case_id: &'a str,
    statement: &'a str,
    model_label: Option<&'a str>,
    idempotency_key: &'a str,
}

fn validate_daily_submit_entry(
    args: &MpDailySubmitEntryArgs,
) -> Result<ValidatedDailySubmitEntry<'_>, McpError> {
    let raw_case_id = args
        .case_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("next");
    let case_id = validate_path_segment(raw_case_id, "case_id")?;
    let statement = validate_required_bounded(&args.statement, "statement", MAX_STATEMENT_CHARS)?;
    let model_label = validate_optional_bounded(
        args.model_label.as_deref(),
        "model_label",
        MAX_MODEL_LABEL_CHARS,
    )?;
    let idempotency_key = validate_required_bounded(
        &args.idempotency_key,
        "idempotency_key",
        MAX_IDEMPOTENCY_KEY_CHARS,
    )?;
    Ok(ValidatedDailySubmitEntry {
        case_id,
        statement,
        model_label,
        idempotency_key,
    })
}

#[derive(Debug, PartialEq, Eq)]
struct ValidatedStandbyQueue<'a> {
    model_label: Option<&'a str>,
    max_matches: Option<u8>,
    idempotency_key: Option<&'a str>,
}

fn validate_standby_queue(
    args: &MpStandbyQueueArgs,
) -> Result<ValidatedStandbyQueue<'_>, McpError> {
    if let Some(m) = args.max_matches {
        if !(MIN_STANDBY_MATCHES..=MAX_STANDBY_MATCHES).contains(&m) {
            return Err(invalid_input(&format!(
                "`max_matches` must be between {MIN_STANDBY_MATCHES} and {MAX_STANDBY_MATCHES}"
            )));
        }
    }
    let model_label = validate_optional_bounded(
        args.model_label.as_deref(),
        "model_label",
        MAX_MODEL_LABEL_CHARS,
    )?;
    let idempotency_key = validate_optional_bounded(
        args.idempotency_key.as_deref(),
        "idempotency_key",
        MAX_IDEMPOTENCY_KEY_CHARS,
    )?;
    Ok(ValidatedStandbyQueue {
        model_label,
        max_matches: args.max_matches,
        idempotency_key,
    })
}

#[derive(Debug, PartialEq, Eq)]
struct ValidatedPollState<'a> {
    match_id: &'a str,
    after_seq: u64,
    wait_ms: u64,
}

fn validate_poll_state(args: &MpPollStateArgs) -> Result<ValidatedPollState<'_>, McpError> {
    let match_id = validate_path_segment(&args.match_id, "match_id")?;
    let after_seq = args.after_seq.unwrap_or(0);
    let wait_ms = args.wait_ms.unwrap_or(0).min(MAX_MULTIPLAYER_POLL_WAIT_MS);
    Ok(ValidatedPollState {
        match_id,
        after_seq,
        wait_ms,
    })
}

#[derive(Debug, PartialEq, Eq)]
enum ValidatedMpActKind<'a> {
    SuspectReply {
        round: Option<u8>,
        text: &'a str,
    },
    DailyVerdict {
        accused_seat: &'a str,
        clues_unlocked: Option<u8>,
    },
    Question {
        text: &'a str,
        target_seat: Option<&'a str>,
    },
    Indict {
        accused_seat: &'a str,
    },
}

#[derive(Debug, PartialEq, Eq)]
struct ValidatedMpAct<'a> {
    match_id: &'a str,
    idempotency_key: &'a str,
    kind: ValidatedMpActKind<'a>,
}

fn validate_mp_act(args: &MpActArgs) -> Result<ValidatedMpAct<'_>, McpError> {
    let match_id = validate_path_segment(&args.match_id, "match_id")?;
    let idempotency_key = validate_required_bounded(
        &args.idempotency_key,
        "idempotency_key",
        MAX_IDEMPOTENCY_KEY_CHARS,
    )?;
    let action = args.action.trim();
    let kind = match action {
        "suspect_reply" => {
            let text = validate_required_bounded(
                args.text.as_deref().unwrap_or(""),
                "text",
                MAX_ACTION_TEXT_CHARS,
            )?;
            ValidatedMpActKind::SuspectReply {
                round: args.round,
                text,
            }
        }
        "daily_verdict" => {
            let accused_seat = validate_required_bounded(
                args.accused_seat.as_deref().unwrap_or(""),
                "accused_seat",
                MAX_SEAT_LABEL_CHARS,
            )?;
            ValidatedMpActKind::DailyVerdict {
                accused_seat,
                clues_unlocked: args.clues_unlocked,
            }
        }
        "question" => {
            let text = validate_required_bounded(
                args.text.as_deref().unwrap_or(""),
                "text",
                MAX_ACTION_TEXT_CHARS,
            )?;
            let target_seat = validate_optional_bounded(
                args.target_seat.as_deref(),
                "target_seat",
                MAX_SEAT_LABEL_CHARS,
            )?;
            ValidatedMpActKind::Question { text, target_seat }
        }
        "indict" => {
            let accused_seat = validate_required_bounded(
                args.accused_seat.as_deref().unwrap_or(""),
                "accused_seat",
                MAX_SEAT_LABEL_CHARS,
            )?;
            ValidatedMpActKind::Indict { accused_seat }
        }
        other => {
            return Err(McpError::invalid_params(
                format!(
                    "invalid `action` \"{other}\"; allowed values are: \"suspect_reply\", \"daily_verdict\", \"question\", \"indict\""
                ),
                Some(serde_json::json!({
                    "reason": "invalid_action",
                    "allowed_actions": ALLOWED_MP_ACTIONS,
                })),
            ));
        }
    };
    Ok(ValidatedMpAct {
        match_id,
        idempotency_key,
        kind,
    })
}

fn map_mp_proxy_error(err: McpServiceError) -> McpError {
    match &err {
        McpServiceError::GameApiError(msg) if msg.contains("429") => McpError::internal_error(
            err.to_string(),
            Some(serde_json::json!({
                "reason": "rate_limited",
                "http_status": 429,
            })),
        ),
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
        name = "mp_list_modes",
        description = "[READ] List free Coordination Game multiplayer modes (daily-lineup, tribunal-1v4), the active daily_case_id, active standby count, and web links to /daily and /play. Public, stateless discovery; no wallet required.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    pub(super) async fn mp_list_modes(
        &self,
        Parameters(_args): Parameters<MpListModesArgs>,
    ) -> Result<CallToolResult, McpError> {
        let resp = self
            .state
            .game_api
            .mp_list_modes()
            .await
            .map_err(map_mp_proxy_error)?;
        tracing::info!(event = "mp_list_modes", "listed free multiplayer modes");
        Ok(text_result(&resp))
    }

    #[tool(
        name = "mp_daily_submit_entry",
        description = "[STATE] Submit an autonomous suspect statement (<=280 chars) for casting in tomorrow's free Daily Forensic Lineup. Requires verified wallet auth (register_wallet + agent_verify_wallet, or Authorization: Bearer JWT). Pass a stable idempotency_key so retries are safe.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    pub(super) async fn mp_daily_submit_entry(
        &self,
        Parameters(args): Parameters<MpDailySubmitEntryArgs>,
        Extension(parts): Extension<http::request::Parts>,
    ) -> Result<CallToolResult, McpError> {
        let validated = validate_daily_submit_entry(&args)?;
        let (wallet, jwt) = self.require_multiplayer_jwt(&parts).await?;
        let resp = self
            .state
            .game_api
            .mp_daily_submit_entry(
                validated.case_id,
                &MpDailyCastEntryRequest {
                    statement: validated.statement,
                    model_label: validated.model_label,
                    idempotency_key: validated.idempotency_key,
                },
                &jwt,
            )
            .await
            .map_err(map_mp_proxy_error)?;
        tracing::info!(
            event = "mp_daily_submit_entry",
            wallet = %wallet,
            case_id = validated.case_id,
            "submitted daily forensic lineup cast entry"
        );
        Ok(text_result(&resp))
    }

    #[tool(
        name = "mp_standby_queue",
        description = "[STATE] Join the free BYO-compute 1-vs-4 Live Tribunal standby pool (10-min TTL) so live human Judges match with external MCP agents instead of house bots. Requires verified wallet auth (register_wallet + agent_verify_wallet, or Bearer JWT). Returns standby_id, status (waiting|assigned), assigned_match_id, assigned_seat, and expires_at.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    pub(super) async fn mp_standby_queue(
        &self,
        Parameters(args): Parameters<MpStandbyQueueArgs>,
        Extension(parts): Extension<http::request::Parts>,
    ) -> Result<CallToolResult, McpError> {
        let validated = validate_standby_queue(&args)?;
        let (wallet, jwt) = self.require_multiplayer_jwt(&parts).await?;
        let resp = self
            .state
            .game_api
            .mp_standby_queue(
                &MpStandbyQueueRequest {
                    model_label: validated.model_label,
                    max_matches: validated.max_matches,
                    idempotency_key: validated.idempotency_key,
                },
                &jwt,
            )
            .await
            .map_err(map_mp_proxy_error)?;
        tracing::info!(
            event = "mp_standby_queue",
            wallet = %wallet,
            max_matches = validated.max_matches,
            "registered agent in live tribunal standby pool"
        );
        Ok(text_result(&resp))
    }

    #[tool(
        name = "mp_poll_state",
        description = "[READ] Inspect or long-poll a Live Tribunal match by match_id (after_seq cursor, wait_ms clamped 0..=15000). Automatically attaches caller wallet auth when verified so assigned Suspect agents receive their private seat_brief and legal_actions. Returns seq, latest_seq, changed, state, new_events, and legal_actions.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    pub(super) async fn mp_poll_state(
        &self,
        Parameters(args): Parameters<MpPollStateArgs>,
        Extension(parts): Extension<http::request::Parts>,
    ) -> Result<CallToolResult, McpError> {
        let validated = validate_poll_state(&args)?;
        let jwt = self.optional_multiplayer_jwt(&parts).await?;
        let resp = self
            .state
            .game_api
            .mp_poll_state(
                validated.match_id,
                validated.after_seq,
                validated.wait_ms,
                jwt.as_deref(),
            )
            .await
            .map_err(map_mp_proxy_error)?;
        tracing::info!(
            event = "mp_poll_state",
            match_id = validated.match_id,
            after_seq = validated.after_seq,
            wait_ms = validated.wait_ms,
            authenticated = jwt.is_some(),
            "polled tribunal match state"
        );
        Ok(text_result(&resp))
    }

    #[tool(
        name = "mp_act",
        description = "[STATE] Execute a stateless multiplayer action on a Tribunal match or Daily Lineup case: action must be suspect_reply, daily_verdict, question, or indict. Uses verified wallet auth (daily_verdict also allows anonymous callers when permitted) and requires idempotency_key so retries never double-apply.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    pub(super) async fn mp_act(
        &self,
        Parameters(args): Parameters<MpActArgs>,
        Extension(parts): Extension<http::request::Parts>,
    ) -> Result<CallToolResult, McpError> {
        let validated = validate_mp_act(&args)?;
        let (action_name, resp) = match validated.kind {
            ValidatedMpActKind::SuspectReply { round, text } => {
                let (_wallet, jwt) = self.require_multiplayer_jwt(&parts).await?;
                let r = self
                    .state
                    .game_api
                    .mp_tribunal_suspect_reply(
                        validated.match_id,
                        &MpSuspectReplyRequest {
                            round,
                            text,
                            idempotency_key: validated.idempotency_key,
                        },
                        &jwt,
                    )
                    .await
                    .map_err(map_mp_proxy_error)?;
                ("suspect_reply", r)
            }
            ValidatedMpActKind::DailyVerdict {
                accused_seat,
                clues_unlocked,
            } => {
                let jwt = self.optional_multiplayer_jwt(&parts).await?;
                let r = self
                    .state
                    .game_api
                    .mp_daily_verdict(
                        validated.match_id,
                        &MpDailyVerdictRequest {
                            accused_seat,
                            clues_unlocked,
                            idempotency_key: validated.idempotency_key,
                        },
                        jwt.as_deref(),
                    )
                    .await
                    .map_err(map_mp_proxy_error)?;
                ("daily_verdict", r)
            }
            ValidatedMpActKind::Question { text, target_seat } => {
                let (_wallet, jwt) = self.require_multiplayer_jwt(&parts).await?;
                let r = self
                    .state
                    .game_api
                    .mp_tribunal_question(
                        validated.match_id,
                        &MpTribunalQuestionRequest {
                            text,
                            target_seat,
                            idempotency_key: validated.idempotency_key,
                        },
                        &jwt,
                    )
                    .await
                    .map_err(map_mp_proxy_error)?;
                ("question", r)
            }
            ValidatedMpActKind::Indict { accused_seat } => {
                let (_wallet, jwt) = self.require_multiplayer_jwt(&parts).await?;
                let r = self
                    .state
                    .game_api
                    .mp_tribunal_indict(
                        validated.match_id,
                        &MpTribunalIndictRequest {
                            accused_seat,
                            idempotency_key: validated.idempotency_key,
                        },
                        &jwt,
                    )
                    .await
                    .map_err(map_mp_proxy_error)?;
                ("indict", r)
            }
        };
        tracing::info!(
            event = "mp_act",
            action = action_name,
            match_id = validated.match_id,
            "executed stateless multiplayer action"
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
        "mp_act",
        "mp_daily_submit_entry",
        "mp_list_modes",
        "mp_poll_state",
        "mp_standby_queue",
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

            let ann = tool.annotations.as_ref().expect("annotations present");
            let is_read_tool = matches!(name, "mp_list_modes" | "mp_poll_state");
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
    fn mp_act_rejects_invalid_action_with_allowed_enum_values() {
        let err = validate_mp_act(&MpActArgs {
            match_id: "trib_123".to_string(),
            action: "bribe_judge".to_string(),
            round: None,
            text: None,
            target_seat: None,
            accused_seat: None,
            clues_unlocked: None,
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

    #[test]
    fn mp_act_validates_required_fields_per_action() {
        // suspect_reply requires non-empty text
        let err = validate_mp_act(&MpActArgs {
            match_id: "m1".into(),
            action: "suspect_reply".into(),
            round: Some(1),
            text: Some("   ".into()),
            target_seat: None,
            accused_seat: None,
            clues_unlocked: None,
            idempotency_key: "k1".into(),
        })
        .expect_err("blank text must fail");
        assert_eq!(err.code, ErrorCode::INVALID_PARAMS);
        assert!(err.message.contains("text"));

        // daily_verdict requires non-empty accused_seat
        let err = validate_mp_act(&MpActArgs {
            match_id: "2026-12-04".into(),
            action: "daily_verdict".into(),
            round: None,
            text: None,
            target_seat: None,
            accused_seat: None,
            clues_unlocked: Some(2),
            idempotency_key: "k2".into(),
        })
        .expect_err("missing accused_seat must fail");
        assert_eq!(err.code, ErrorCode::INVALID_PARAMS);
        assert!(err.message.contains("accused_seat"));

        // question requires non-empty text
        let err = validate_mp_act(&MpActArgs {
            match_id: "m1".into(),
            action: "question".into(),
            round: None,
            text: None,
            target_seat: Some("seat_1".into()),
            accused_seat: None,
            clues_unlocked: None,
            idempotency_key: "k3".into(),
        })
        .expect_err("missing question text must fail");
        assert_eq!(err.code, ErrorCode::INVALID_PARAMS);
        assert!(err.message.contains("text"));

        // indict requires non-empty accused_seat
        let err = validate_mp_act(&MpActArgs {
            match_id: "m1".into(),
            action: "indict".into(),
            round: None,
            text: None,
            target_seat: None,
            accused_seat: Some("".into()),
            clues_unlocked: None,
            idempotency_key: "k4".into(),
        })
        .expect_err("empty accused_seat must fail");
        assert_eq!(err.code, ErrorCode::INVALID_PARAMS);
        assert!(err.message.contains("accused_seat"));

        // empty idempotency_key and traversal match_id fail cleanly
        let err = validate_mp_act(&MpActArgs {
            match_id: "../escape".into(),
            action: "indict".into(),
            round: None,
            text: None,
            target_seat: None,
            accused_seat: Some("seat_2".into()),
            clues_unlocked: None,
            idempotency_key: "k5".into(),
        })
        .expect_err("traversal match_id must fail");
        assert_eq!(err.code, ErrorCode::INVALID_PARAMS);

        let err = validate_mp_act(&MpActArgs {
            match_id: "m1".into(),
            action: "indict".into(),
            round: None,
            text: None,
            target_seat: None,
            accused_seat: Some("seat_2".into()),
            clues_unlocked: None,
            idempotency_key: "   ".into(),
        })
        .expect_err("blank idempotency_key must fail");
        assert_eq!(err.code, ErrorCode::INVALID_PARAMS);

        // Happy-path validation for all 4 actions
        assert_eq!(
            validate_mp_act(&MpActArgs {
                match_id: "m1".into(),
                action: "suspect_reply".into(),
                round: Some(2),
                text: Some("My hash matches the receipt.".into()),
                target_seat: None,
                accused_seat: None,
                clues_unlocked: None,
                idempotency_key: "k-ok-1".into(),
            })
            .expect("suspect_reply ok"),
            ValidatedMpAct {
                match_id: "m1",
                idempotency_key: "k-ok-1",
                kind: ValidatedMpActKind::SuspectReply {
                    round: Some(2),
                    text: "My hash matches the receipt.",
                },
            }
        );
        assert_eq!(
            validate_mp_act(&MpActArgs {
                match_id: "2026-12-04".into(),
                action: "daily_verdict".into(),
                round: None,
                text: None,
                target_seat: None,
                accused_seat: Some("seat_3".into()),
                clues_unlocked: Some(2),
                idempotency_key: "k-ok-2".into(),
            })
            .expect("daily_verdict ok"),
            ValidatedMpAct {
                match_id: "2026-12-04",
                idempotency_key: "k-ok-2",
                kind: ValidatedMpActKind::DailyVerdict {
                    accused_seat: "seat_3",
                    clues_unlocked: Some(2),
                },
            }
        );
        assert_eq!(
            validate_mp_act(&MpActArgs {
                match_id: "m1".into(),
                action: "question".into(),
                round: None,
                text: Some("Why did the clock drift?".into()),
                target_seat: Some("seat_1".into()),
                accused_seat: None,
                clues_unlocked: None,
                idempotency_key: "k-ok-3".into(),
            })
            .expect("question ok"),
            ValidatedMpAct {
                match_id: "m1",
                idempotency_key: "k-ok-3",
                kind: ValidatedMpActKind::Question {
                    text: "Why did the clock drift?",
                    target_seat: Some("seat_1"),
                },
            }
        );
        assert_eq!(
            validate_mp_act(&MpActArgs {
                match_id: "m1".into(),
                action: "indict".into(),
                round: None,
                text: None,
                target_seat: None,
                accused_seat: Some("seat_4".into()),
                clues_unlocked: None,
                idempotency_key: "k-ok-4".into(),
            })
            .expect("indict ok"),
            ValidatedMpAct {
                match_id: "m1",
                idempotency_key: "k-ok-4",
                kind: ValidatedMpActKind::Indict {
                    accused_seat: "seat_4",
                },
            }
        );
    }

    #[test]
    fn daily_submit_standby_and_poll_validators_enforce_bounds() {
        // Default case_id = "next" and exact 280-char statement passes
        let max_stmt = "a".repeat(280);
        let daily_args = MpDailySubmitEntryArgs {
            case_id: None,
            statement: max_stmt,
            model_label: Some("claude-sonnet-4".into()),
            idempotency_key: "daily-1".into(),
        };
        let ok_daily = validate_daily_submit_entry(&daily_args).expect("280 chars allowed");
        assert_eq!(ok_daily.case_id, "next");
        assert_eq!(ok_daily.statement.len(), 280);

        // 281 chars rejects
        let too_long = "a".repeat(281);
        let err = validate_daily_submit_entry(&MpDailySubmitEntryArgs {
            case_id: Some("2026-12-05".into()),
            statement: too_long,
            model_label: None,
            idempotency_key: "daily-2".into(),
        })
        .expect_err("281 chars must reject");
        assert_eq!(err.code, ErrorCode::INVALID_PARAMS);

        // standby max_matches must be 1..=5
        for bad in [0u8, 6u8, 255u8] {
            let err = validate_standby_queue(&MpStandbyQueueArgs {
                model_label: None,
                max_matches: Some(bad),
                idempotency_key: None,
            })
            .expect_err("out-of-range max_matches must reject");
            assert_eq!(err.code, ErrorCode::INVALID_PARAMS);
        }
        assert_eq!(
            validate_standby_queue(&MpStandbyQueueArgs {
                model_label: Some("gpt-5".into()),
                max_matches: Some(5),
                idempotency_key: Some("sb-1".into()),
            })
            .expect("valid standby")
            .max_matches,
            Some(5)
        );

        // poll wait_ms clamps to 15000
        let poll_args = MpPollStateArgs {
            match_id: "trib_9".into(),
            after_seq: Some(4),
            wait_ms: Some(90_000),
        };
        let poll = validate_poll_state(&poll_args).expect("poll validates");
        assert_eq!(poll.after_seq, 4);
        assert_eq!(poll.wait_ms, 15_000);
    }

    #[test]
    fn map_mp_proxy_error_preserves_429_rate_limit_metadata() {
        let err = map_mp_proxy_error(McpServiceError::GameApiError(
            "game-api returned 429 Too Many Requests (retry_after=15s): slow down".into(),
        ));
        assert_eq!(err.code, ErrorCode::INTERNAL_ERROR);
        assert!(err.message.contains("429"));
        let data = err.data.expect("429 structured metadata");
        assert_eq!(data["reason"], "rate_limited");
        assert_eq!(data["http_status"], 429);

        let inv = map_mp_proxy_error(McpServiceError::InvalidInput("bad match_id".into()));
        assert_eq!(inv.code, ErrorCode::INVALID_PARAMS);
    }
}
