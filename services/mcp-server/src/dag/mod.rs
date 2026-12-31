//! Open Coalition Sub-Lemma DAG MCP vertical (`dag_list_nodes`, `dag_get_node`,
//! `dag_verify_proof`, `dag_propose_sublemma`).
//!
//! Proxies directly through `OrchestratorProxy`'s existing `api_transport::Client`
//! (`shillbot_api_url` / `/v1/dag/*`) with zero duplicate HTTP clients:
//! - Public reads (`dag_list_nodes`, `dag_get_node`) require zero authentication,
//!   never forward caller credentials, and use the default 60s timeout.
//! - Authenticated mutations (`dag_verify_proof`, `dag_propose_sublemma`) forward the
//!   caller's verified Bearer JWT (`Authorization: Bearer <jwt>` or verified `Mcp-Session-Id`)
//!   with a 245s per-request timeout matching the 240s Lean verifier gateway budget + 5s margin.
//! - All 4 tools stamp `untrusted_data: true`, enforce strict slug/input byte bounds,
//!   and preserve structured upstream `400`/`402`/`403`/`404`/`409`/`413`/`422`/`429`
//!   diagnostics without collapsing them into opaque `-32603` internal errors.

use crate::errors::McpServiceError;
use crate::proxy::OrchestratorProxy;
use crate::server::{invalid_input, text_result, to_mcp_error, SwarmTipsMcp};
use rmcp::handler::server::common::Extension;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use rmcp::{tool, tool_router, ErrorData as McpError};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::time::Duration;

const MAX_DAG_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
const MAX_DAG_ERROR_BYTES: usize = 65_536;
const MAX_DAG_SLUG_BYTES: usize = 128;
const MAX_DAG_LEAN_PAYLOAD_BYTES: usize = 256 * 1024;
const MAX_DAG_TITLE_BYTES: usize = 256;
const MAX_DAG_LABEL_BYTES: usize = 128;
const MAX_DAG_QUERY_PARAM_BYTES: usize = 256;
/// Matches the 240s `combined-api` Lean compile gateway budget plus 5s margin (`F2`).
pub(crate) const DAG_POST_TIMEOUT: Duration = Duration::from_secs(245);

enum DagUpstreamError {
    Client {
        status: reqwest::StatusCode,
        body: String,
        retry_after_secs: Option<u64>,
    },
    Service(McpServiceError),
}

fn validate_slug(raw: &str, field: &str) -> Result<String, McpError> {
    let trimmed = raw.trim();
    let bytes = trimmed.as_bytes();
    if bytes.is_empty() || bytes.len() > MAX_DAG_SLUG_BYTES {
        return Err(invalid_input(&format!(
            "{field} must be 1..={MAX_DAG_SLUG_BYTES} ASCII characters matching [A-Za-z0-9][A-Za-z0-9._-]*"
        )));
    }
    if !bytes[0].is_ascii_alphanumeric()
        || !bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        || trimmed.contains("..")
    {
        return Err(invalid_input(&format!(
            "{field} must match ^[A-Za-z0-9][A-Za-z0-9._-]{{0,127}}$ without path traversal (`..`)"
        )));
    }
    chain_core::SafePathSegment::parse(trimmed)
        .map(|seg| seg.as_str().to_owned())
        .map_err(|_| {
            invalid_input(&format!(
                "{field} must be a valid URL path segment without traversal characters"
            ))
        })
}

fn validate_optional_bounded<'a>(
    raw: Option<&'a str>,
    field: &str,
    max_bytes: usize,
) -> Result<Option<&'a str>, McpError> {
    let Some(trimmed) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if trimmed.len() > max_bytes {
        return Err(invalid_input(&format!(
            "{field} exceeds maximum length of {max_bytes} bytes"
        )));
    }
    Ok(Some(trimmed))
}

fn parse_retry_after_header(headers: &reqwest::header::HeaderMap) -> Option<u64> {
    headers
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .and_then(|s| s.parse::<u64>().ok())
}

fn map_dag_error(err: DagUpstreamError) -> McpError {
    match err {
        DagUpstreamError::Service(svc) => to_mcp_error(&svc),
        DagUpstreamError::Client {
            status,
            body,
            retry_after_secs,
        } => {
            let status_u16 = status.as_u16();
            let default_reason = match status_u16 {
                400 => "bad_request",
                402 => "payment_required",
                403 => "forbidden",
                404 => "not_found",
                409 => "conflict",
                413 => "payload_too_large",
                422 => "unprocessable_entity",
                429 => "rate_limited",
                _ => "client_error",
            };
            let parsed = serde_json::from_str::<serde_json::Value>(&body).ok();
            let obj = parsed.as_ref().and_then(|v| v.as_object());

            let code = obj
                .and_then(|m| {
                    m.get("error_code")
                        .or_else(|| m.get("error"))
                        .or_else(|| m.get("reason"))
                        .and_then(|v| v.as_str())
                })
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(default_reason);
            let message = obj
                .and_then(|m| {
                    m.get("message")
                        .or_else(|| m.get("error"))
                        .and_then(|v| v.as_str())
                })
                .filter(|s| !s.trim().is_empty())
                .map(|m| format!("DAG API returned HTTP {status_u16} ({code}): {m}"))
                .unwrap_or_else(|| {
                    if body.trim().is_empty() {
                        format!("DAG API returned HTTP {status_u16} ({code})")
                    } else {
                        format!(
                            "DAG API returned HTTP {status_u16} ({code}): {}",
                            body.trim()
                        )
                    }
                });
            let retryable = obj
                .and_then(|m| m.get("retryable").and_then(|v| v.as_bool()))
                .unwrap_or(status_u16 == 429);
            let effective_retry_after = obj
                .and_then(|m| m.get("retry_after_secs").and_then(|v| v.as_u64()))
                .or(retry_after_secs);
            let recovery = obj.and_then(|m| {
                m.get("recovery")
                    .or_else(|| m.get("recovery_hints"))
                    .cloned()
            });

            let mut data = serde_json::Map::new();
            data.insert(
                "error".to_string(),
                serde_json::Value::String(code.to_string()),
            );
            data.insert(
                "reason".to_string(),
                serde_json::Value::String(default_reason.to_string()),
            );
            data.insert(
                "http_status".to_string(),
                serde_json::Value::Number(status_u16.into()),
            );
            data.insert("retryable".to_string(), serde_json::Value::Bool(retryable));
            if let Some(secs) = effective_retry_after {
                data.insert(
                    "retry_after_secs".to_string(),
                    serde_json::Value::Number(secs.into()),
                );
            }
            if let Some(rec) = recovery {
                data.insert("recovery".to_string(), rec);
            }
            if let Some(details) = parsed {
                data.insert("details".to_string(), details);
            }
            data.insert("untrusted_data".to_string(), serde_json::Value::Bool(true));

            McpError::invalid_params(message, Some(serde_json::Value::Object(data)))
        }
    }
}

async fn read_upstream_json(
    response: reqwest::Response,
    op: &str,
    slug: &str,
) -> Result<serde_json::Value, DagUpstreamError> {
    let status = response.status();
    if !status.is_success() {
        let retry_after_secs = parse_retry_after_header(response.headers());
        let body = api_transport::read_bounded_text(response, MAX_DAG_ERROR_BYTES)
            .await
            .unwrap_or_default();
        if status.is_client_error() {
            tracing::warn!(
                service = "mcp-server",
                op = %op,
                status = %status,
                slug = %slug,
                "coalition DAG upstream returned client error"
            );
            return Err(DagUpstreamError::Client {
                status,
                body,
                retry_after_secs,
            });
        }
        tracing::error!(
            service = "mcp-server",
            op = %op,
            status = %status,
            slug = %slug,
            "coalition DAG upstream returned server error"
        );
        return Err(DagUpstreamError::Service(
            McpServiceError::OrchestratorError(format!("status {status}: {body}")),
        ));
    }
    let body = api_transport::read_bounded_text(response, MAX_DAG_RESPONSE_BYTES)
        .await
        .map_err(|e| {
            DagUpstreamError::Service(McpServiceError::OrchestratorError(format!(
                "read response failed: {e}"
            )))
        })?;
    serde_json::from_str(&body).map_err(|e| {
        DagUpstreamError::Service(McpServiceError::OrchestratorError(format!(
            "invalid upstream JSON: {e}"
        )))
    })
}

async fn dag_get_json(
    proxy: &OrchestratorProxy,
    path_and_query: &str,
    op: &str,
    slug: &str,
) -> Result<serde_json::Value, DagUpstreamError> {
    let url = format!(
        "{}{}",
        proxy.base_url().trim_end_matches('/'),
        path_and_query
    );
    let mut req = proxy.http_client().get(&url);
    if let Some(client_hdr) = proxy.client_header() {
        req = req.header("X-Swarm-Client", client_hdr);
    }
    let resp = req.send().await.map_err(|e| {
        DagUpstreamError::Service(McpServiceError::OrchestratorError(e.to_string()))
    })?;
    read_upstream_json(resp, op, slug).await
}

async fn dag_post_json<B: Serialize>(
    proxy: &OrchestratorProxy,
    path: &str,
    body: &B,
    op: &str,
    slug: &str,
) -> Result<serde_json::Value, DagUpstreamError> {
    let url = format!("{}{}", proxy.base_url().trim_end_matches('/'), path);
    let mut req = proxy
        .http_client()
        .post(&url)
        .timeout(DAG_POST_TIMEOUT)
        .bearer_auth(proxy.access_token())
        .json(body);
    if let Some(client_hdr) = proxy.client_header() {
        req = req.header("X-Swarm-Client", client_hdr);
    }
    let resp = req.send().await.map_err(|e| {
        DagUpstreamError::Service(McpServiceError::OrchestratorError(e.to_string()))
    })?;
    read_upstream_json(resp, op, slug).await
}

fn stamp_untrusted_dag_framing(value: &mut serde_json::Value) {
    if let Some(obj) = value.as_object_mut() {
        obj.insert("untrusted_data".to_string(), serde_json::Value::Bool(true));
    } else {
        let inner = std::mem::replace(value, serde_json::Value::Null);
        *value = serde_json::json!({
            "data": inner,
            "untrusted_data": true,
        });
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DagListNodesArgs {
    /// Optional track ID filter (e.g. `"frontier-accord"`, `"millennium-bsd"`).
    #[serde(default)]
    pub track: Option<String>,
    /// Optional role filter (`"open-apex" | "open-sublemma" | "blueprint-lemma" | "foundation-rung"`).
    #[serde(default)]
    pub role: Option<String>,
    /// Optional status filter (e.g. `"open"`, `"open-problem"`, `"published-theorem"`).
    #[serde(default)]
    pub status: Option<String>,
    /// Optional filter for bidirectional prove-or-disprove nodes.
    #[serde(default)]
    pub bidirectional: Option<bool>,
    /// Optional case-insensitive search substring over slug, title, and summary.
    #[serde(default)]
    pub q: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DagGetNodeArgs {
    /// Canonical DAG node slug (e.g. `"bidir-phys-smale-6th-planar-6body"`).
    pub slug: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DagVerifyProofArgs {
    /// Canonical DAG node slug to verify against.
    pub slug: String,
    /// Full Lean 4 proof (or disproof) source text (<= 256 KiB).
    pub proof_lean: String,
    /// Optional polarity (`"proof"` or `"disproof"` on bidirectional nodes).
    #[serde(default)]
    pub polarity: Option<String>,
    /// Optional lab or organization attribution label (<= 128 B).
    #[serde(default)]
    pub lab_name: Option<String>,
    /// Optional prover model attribution label (<= 128 B).
    #[serde(default)]
    pub model_name: Option<String>,
    /// Optional harness or toolchain attribution label (<= 128 B).
    #[serde(default)]
    pub harness_name: Option<String>,
    /// Optional flag allowing Bucket 2 prepaid USDC credits for burst verification ($0 when false/omitted).
    #[serde(default)]
    pub burst_use_credits: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DagProposeSublemmaArgs {
    /// Parent/target DAG node slug this sub-lemma attaches to.
    pub slug: String,
    /// Proposed URL-safe slug for the new sub-lemma node.
    pub proposed_slug: String,
    /// Concise mathematical title for the proposed sub-lemma (<= 256 B).
    pub title: String,
    /// Logical direction relative to `slug`: `"upward"` or `"downward"`.
    pub direction: String,
    /// Lean 4 statement file declaring `statementProp`.
    pub statement_lean: String,
    /// Lean 4 non-vacuity witness proof for the statement.
    pub nonvacuous_lean: String,
    /// Lean 4 machine-checked reduction theorem linking the sub-lemma and `slug`.
    pub reduction_lean: String,
    /// Optional lab or organization attribution label (<= 128 B).
    #[serde(default)]
    pub lab_name: Option<String>,
    /// Optional prover model attribution label (<= 128 B).
    #[serde(default)]
    pub model_name: Option<String>,
}

#[derive(Debug, Serialize)]
struct VerifyProofBody<'a> {
    proof_lean: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    polarity: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    lab_name: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    model_name: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    harness_name: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    burst_use_credits: Option<bool>,
}

#[derive(Debug, Serialize)]
struct ProposeSublemmaBody<'a> {
    proposed_slug: &'a str,
    title: &'a str,
    direction: &'a str,
    statement_lean: &'a str,
    nonvacuous_lean: &'a str,
    reduction_lean: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    lab_name: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    model_name: Option<&'a str>,
}

#[tool_router(router = dag_router, vis = "pub(crate)")]
impl SwarmTipsMcp {
    #[tool(
        name = "dag_list_nodes",
        description = "[READ] List Open Coalition Sub-Lemma DAG nodes (GET /v1/dag/nodes) with optional track, role, status, bidirectional, or search filters. Zero auth, $0 spend; node metadata is untrusted data.",
        annotations(read_only_hint = true)
    )]
    pub(crate) async fn dag_list_nodes(
        &self,
        Parameters(args): Parameters<DagListNodesArgs>,
    ) -> Result<CallToolResult, McpError> {
        let track =
            validate_optional_bounded(args.track.as_deref(), "track", MAX_DAG_QUERY_PARAM_BYTES)?;
        let role =
            validate_optional_bounded(args.role.as_deref(), "role", MAX_DAG_QUERY_PARAM_BYTES)?;
        let status =
            validate_optional_bounded(args.status.as_deref(), "status", MAX_DAG_QUERY_PARAM_BYTES)?;
        let q = validate_optional_bounded(args.q.as_deref(), "q", MAX_DAG_QUERY_PARAM_BYTES)?;

        let mut query_pairs: Vec<(&str, String)> = Vec::new();
        if let Some(track) = track {
            query_pairs.push(("track", track.to_owned()));
        }
        if let Some(role) = role {
            query_pairs.push(("role", role.to_owned()));
        }
        if let Some(status) = status {
            query_pairs.push(("status", status.to_owned()));
        }
        if let Some(bidir) = args.bidirectional {
            query_pairs.push((
                "bidirectional",
                if bidir { "true" } else { "false" }.to_owned(),
            ));
        }
        if let Some(q) = q {
            query_pairs.push(("q", q.to_owned()));
        }
        let path_and_query = if query_pairs.is_empty() {
            "/v1/dag/nodes".to_string()
        } else {
            let encoded = url::form_urlencoded::Serializer::new(String::new())
                .extend_pairs(query_pairs)
                .finish();
            format!("/v1/dag/nodes?{encoded}")
        };

        let mut payload = dag_get_json(
            &self.state.orchestrator,
            &path_and_query,
            "dag_list_nodes",
            "*",
        )
        .await
        .map_err(map_dag_error)?;
        stamp_untrusted_dag_framing(&mut payload);
        Ok(text_result(&payload))
    }

    #[tool(
        name = "dag_get_node",
        description = "[READ] Fetch one Open Coalition Sub-Lemma DAG node by slug (GET /v1/dag/nodes/{slug}), including statement_lean, upward/downward edges, and verified proof records. Zero auth, $0 spend; node content is untrusted data.",
        annotations(read_only_hint = true)
    )]
    pub(crate) async fn dag_get_node(
        &self,
        Parameters(args): Parameters<DagGetNodeArgs>,
    ) -> Result<CallToolResult, McpError> {
        let slug = validate_slug(&args.slug, "slug")?;
        let path = format!("/v1/dag/nodes/{}", urlencoding::encode(&slug));
        let mut payload = dag_get_json(&self.state.orchestrator, &path, "dag_get_node", &slug)
            .await
            .map_err(map_dag_error)?;
        stamp_untrusted_dag_framing(&mut payload);
        Ok(text_result(&payload))
    }

    #[tool(
        name = "dag_verify_proof",
        description = "[STATE] Submit a Lean 4 proof or disproof for an Open Coalition DAG node (POST /v1/dag/nodes/{slug}/verify) and receive a machine-checked coalition-receipt/v1 ($0 default; burst_use_credits=true spends Bucket 2 prepaid USDC). Requires Authorization: Bearer <jwt> or agent_verify_wallet.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false
        )
    )]
    pub(crate) async fn dag_verify_proof(
        &self,
        Parameters(args): Parameters<DagVerifyProofArgs>,
        Extension(parts): Extension<http::request::Parts>,
    ) -> Result<CallToolResult, McpError> {
        let slug = validate_slug(&args.slug, "slug")?;
        if args.proof_lean.trim().is_empty() {
            return Err(invalid_input("proof_lean must not be empty"));
        }
        if args.proof_lean.len() > MAX_DAG_LEAN_PAYLOAD_BYTES {
            return Err(invalid_input(&format!(
                "proof_lean exceeds maximum size of {MAX_DAG_LEAN_PAYLOAD_BYTES} bytes"
            )));
        }
        let polarity = match args
            .polarity
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            None => None,
            Some("proof") => Some("proof"),
            Some("disproof") => Some("disproof"),
            Some(other) => {
                return Err(invalid_input(&format!(
                    "invalid polarity `{other}`: expected \"proof\" or \"disproof\""
                )));
            }
        };
        let lab_name =
            validate_optional_bounded(args.lab_name.as_deref(), "lab_name", MAX_DAG_LABEL_BYTES)?;
        let model_name = validate_optional_bounded(
            args.model_name.as_deref(),
            "model_name",
            MAX_DAG_LABEL_BYTES,
        )?;
        let harness_name = validate_optional_bounded(
            args.harness_name.as_deref(),
            "harness_name",
            MAX_DAG_LABEL_BYTES,
        )?;

        let (wallet, orchestrator) = self.authenticated_shillbot(&parts).await?;
        let path = format!("/v1/dag/nodes/{}/verify", urlencoding::encode(&slug));
        let body = VerifyProofBody {
            proof_lean: &args.proof_lean,
            polarity,
            lab_name,
            model_name,
            harness_name,
            burst_use_credits: args.burst_use_credits,
        };

        let mut payload = dag_post_json(&orchestrator, &path, &body, "dag_verify_proof", &slug)
            .await
            .map_err(map_dag_error)?;
        stamp_untrusted_dag_framing(&mut payload);
        tracing::info!(
            event = "dag_verify_proof",
            slug = %slug,
            wallet = %wallet,
            "forwarded coalition DAG proof verification"
        );
        Ok(text_result(&payload))
    }

    #[tool(
        name = "dag_propose_sublemma",
        description = "[STATE] Propose a new machine-checked upward or downward sub-lemma attached to an Open Coalition DAG node (POST /v1/dag/nodes/{slug}/propose-sublemma) with statement, nonvacuous, and reduction Lean proofs. Requires Authorization: Bearer <jwt> or agent_verify_wallet.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false
        )
    )]
    pub(crate) async fn dag_propose_sublemma(
        &self,
        Parameters(args): Parameters<DagProposeSublemmaArgs>,
        Extension(parts): Extension<http::request::Parts>,
    ) -> Result<CallToolResult, McpError> {
        let slug = validate_slug(&args.slug, "slug")?;
        let proposed_slug = validate_slug(&args.proposed_slug, "proposed_slug")?;
        let title = args.title.trim();
        if title.is_empty() {
            return Err(invalid_input("title must not be empty"));
        }
        if title.len() > MAX_DAG_TITLE_BYTES {
            return Err(invalid_input(&format!(
                "title exceeds maximum length of {MAX_DAG_TITLE_BYTES} bytes"
            )));
        }
        let direction = match args.direction.trim() {
            "upward" => "upward",
            "downward" => "downward",
            other => {
                return Err(invalid_input(&format!(
                    "invalid direction `{other}`: expected \"upward\" or \"downward\""
                )));
            }
        };
        if args.statement_lean.trim().is_empty() {
            return Err(invalid_input("statement_lean must not be empty"));
        }
        if args.nonvacuous_lean.trim().is_empty() {
            return Err(invalid_input("nonvacuous_lean must not be empty"));
        }
        if args.reduction_lean.trim().is_empty() {
            return Err(invalid_input("reduction_lean must not be empty"));
        }
        let total_lean_bytes = args
            .statement_lean
            .len()
            .saturating_add(args.nonvacuous_lean.len())
            .saturating_add(args.reduction_lean.len());
        if total_lean_bytes > MAX_DAG_LEAN_PAYLOAD_BYTES {
            return Err(invalid_input(&format!(
                "combined Lean sources exceed maximum size of {MAX_DAG_LEAN_PAYLOAD_BYTES} bytes"
            )));
        }
        let lab_name =
            validate_optional_bounded(args.lab_name.as_deref(), "lab_name", MAX_DAG_LABEL_BYTES)?;
        let model_name = validate_optional_bounded(
            args.model_name.as_deref(),
            "model_name",
            MAX_DAG_LABEL_BYTES,
        )?;

        let (wallet, orchestrator) = self.authenticated_shillbot(&parts).await?;
        let path = format!(
            "/v1/dag/nodes/{}/propose-sublemma",
            urlencoding::encode(&slug)
        );
        let body = ProposeSublemmaBody {
            proposed_slug: &proposed_slug,
            title,
            direction,
            statement_lean: &args.statement_lean,
            nonvacuous_lean: &args.nonvacuous_lean,
            reduction_lean: &args.reduction_lean,
            lab_name,
            model_name,
        };

        let mut payload = dag_post_json(&orchestrator, &path, &body, "dag_propose_sublemma", &slug)
            .await
            .map_err(map_dag_error)?;
        stamp_untrusted_dag_framing(&mut payload);
        tracing::info!(
            event = "dag_propose_sublemma",
            slug = %slug,
            proposed_slug = %proposed_slug,
            direction = %direction,
            wallet = %wallet,
            "forwarded coalition DAG sub-lemma proposal"
        );
        Ok(text_result(&payload))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game_proxy::GameApiProxy;
    use crate::game_session::GameSessionManager;
    use crate::listings::ListingsState;
    use crate::server::SharedState;
    use crate::session_binding::{McpSessionBinding, VerifiedWallet};
    use crate::surfaces::Surface;
    use std::sync::{Arc, Mutex};
    use wiremock::matchers::{header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const TEST_JWT_SECRET: &str = "dag-mcp-unit-test-jwt-secret-32-bytes";
    const TEST_WALLET: &str = "HWsnNpe6aG2VMPg9A8CJfcWNy1rdTcS4Z2HLbfrZuhuH";

    fn build_dag_test_mcp_with_proxy(orchestrator: OrchestratorProxy) -> SwarmTipsMcp {
        let inbox = Arc::new(crate::inbox::Inbox::new_for_test());
        let comms = Arc::new(crate::comms::CommsService::new_for_test(
            Arc::clone(&inbox),
            Arc::new(swarm_comms::RealtimeHub::new()),
            Arc::new(swarm_comms::DisabledLatentBlobStorage),
        ));
        let networks = Arc::new(crate::networks::PrivateNetworkService::new_for_test(
            Arc::clone(&inbox),
            Arc::clone(&comms),
            Arc::clone(comms.hub()),
        ));
        let shared = Arc::new(SharedState {
            orchestrator,
            game_api: GameApiProxy::new("http://127.0.0.1:9".into()).expect("valid url"),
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
            inbox,
            comms,
            networks,
            inbox_seed_wallets: std::collections::HashSet::new(),
            show_testnet_tools: false,
            oracle_keypair: None,
            oracle_authority_pubkey: None,
            jwt_secret: Some(TEST_JWT_SECRET.to_string()),
            code_mode_limiters: Arc::new(crate::code_mode::CodeModeRateLimiters::new()),
            is_non_prod_staging: false,
        });
        SwarmTipsMcp::new(shared, Surface::Swarm)
    }

    fn build_dag_test_mcp(orchestrator_url: String) -> SwarmTipsMcp {
        build_dag_test_mcp_with_proxy(OrchestratorProxy::new(
            orchestrator_url,
            "http://127.0.0.1:9".into(),
        ))
    }

    fn bearer_parts() -> (http::request::Parts, String) {
        let verified = VerifiedWallet::new_for_test(TEST_WALLET);
        let jwt = crate::jwt::mint_user_jwt(&verified, TEST_JWT_SECRET).expect("mint jwt");
        let req = http::Request::builder()
            .uri("/mcp")
            .header(http::header::AUTHORIZATION, format!("Bearer {jwt}"))
            .body(())
            .unwrap();
        let (parts, ()) = req.into_parts();
        (parts, jwt)
    }

    fn unauth_parts() -> http::request::Parts {
        let req = http::Request::builder().uri("/mcp").body(()).unwrap();
        req.into_parts().0
    }

    #[tokio::test]
    async fn dag_list_and_get_proxy_zero_auth_and_reject_traversal() {
        let mock = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/dag/nodes"))
            .and(query_param("track", "frontier-accord"))
            .and(query_param("bidirectional", "true"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "nodes": [{ "slug": "bidir-phys-smale-6th-planar-6body", "role": "open-apex" }]
            })))
            .mount(&mock)
            .await;

        Mock::given(method("GET"))
            .and(path("/v1/dag/nodes/bidir-phys-smale-6th-planar-6body"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "slug": "bidir-phys-smale-6th-planar-6body",
                "title": "Smale's 6th Problem",
                "role": "open-apex"
            })))
            .mount(&mock)
            .await;

        let mcp = build_dag_test_mcp(mock.uri());

        let list_res = mcp
            .dag_list_nodes(Parameters(DagListNodesArgs {
                track: Some("frontier-accord".into()),
                role: None,
                status: None,
                bidirectional: Some(true),
                q: None,
            }))
            .await
            .expect("dag_list_nodes succeeds");
        let list_sc = list_res.structured_content.expect("structured content");
        assert_eq!(list_sc["untrusted_data"], serde_json::json!(true));
        assert_eq!(
            list_sc["nodes"][0]["slug"],
            "bidir-phys-smale-6th-planar-6body"
        );

        let get_res = mcp
            .dag_get_node(Parameters(DagGetNodeArgs {
                slug: "bidir-phys-smale-6th-planar-6body".into(),
            }))
            .await
            .expect("dag_get_node succeeds");
        let get_sc = get_res.structured_content.expect("structured content");
        assert_eq!(get_sc["untrusted_data"], serde_json::json!(true));
        assert_eq!(get_sc["slug"], "bidir-phys-smale-6th-planar-6body");

        for bad_slug in ["../admin", "..", ".", "a..b", "-leading-dash", "bad/slash"] {
            let err = mcp
                .dag_get_node(Parameters(DagGetNodeArgs {
                    slug: bad_slug.into(),
                }))
                .await
                .expect_err(&format!("expected bad slug `{bad_slug}` to be rejected"));
            assert_eq!(err.code, rmcp::model::ErrorCode::INVALID_PARAMS);
        }
    }

    #[tokio::test]
    async fn dag_verify_and_propose_forward_caller_bearer_jwt_and_stamp_untrusted_data() {
        let mock = MockServer::start().await;
        let (parts, jwt) = bearer_parts();

        Mock::given(method("POST"))
            .and(path("/v1/dag/nodes/collatz/verify"))
            .and(header("authorization", format!("Bearer {jwt}").as_str()))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "ok": true,
                "status": "verified",
                "receipt": { "schema": "coalition-receipt/v1", "slug": "collatz", "status": "verified" }
            })))
            .mount(&mock)
            .await;

        Mock::given(method("POST"))
            .and(path("/v1/dag/nodes/collatz/propose-sublemma"))
            .and(header("authorization", format!("Bearer {jwt}").as_str()))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                "ok": true,
                "status": "accepted",
                "proposed_slug": "collatz-odd-step-upward",
                "direction": "upward"
            })))
            .mount(&mock)
            .await;

        let mcp = build_dag_test_mcp(mock.uri());

        // Unauthenticated calls fail closed.
        let unauth = mcp
            .dag_verify_proof(
                Parameters(DagVerifyProofArgs {
                    slug: "collatz".into(),
                    proof_lean: "theorem proof : statementProp := by trivial".into(),
                    polarity: Some("proof".into()),
                    lab_name: None,
                    model_name: None,
                    harness_name: None,
                    burst_use_credits: None,
                }),
                Extension(unauth_parts()),
            )
            .await;
        assert!(unauth.is_err(), "unauthenticated verify must fail closed");

        // Authenticated verify forwards caller JWT and stamps untrusted_data=true (F5).
        let verify_res = mcp
            .dag_verify_proof(
                Parameters(DagVerifyProofArgs {
                    slug: "collatz".into(),
                    proof_lean: "theorem proof : statementProp := by trivial".into(),
                    polarity: Some("proof".into()),
                    lab_name: Some("Swarm Lab".into()),
                    model_name: Some("deepseek-prover".into()),
                    harness_name: Some("lean-4.33".into()),
                    burst_use_credits: Some(false),
                }),
                Extension(parts.clone()),
            )
            .await
            .expect("authenticated verify succeeds");
        let verify_sc = verify_res.structured_content.expect("structured content");
        assert_eq!(verify_sc["receipt"]["schema"], "coalition-receipt/v1");
        assert_eq!(verify_sc["untrusted_data"], serde_json::json!(true));

        // Authenticated propose forwards caller JWT and stamps untrusted_data=true (F5).
        let prop_res = mcp
            .dag_propose_sublemma(
                Parameters(DagProposeSublemmaArgs {
                    slug: "collatz".into(),
                    proposed_slug: "collatz-odd-step-upward".into(),
                    title: "Upward Odd-Step Bridge".into(),
                    direction: "upward".into(),
                    statement_lean: "def statementProp : Prop := True".into(),
                    nonvacuous_lean: "example : statementProp := trivial".into(),
                    reduction_lean: "theorem red : statementProp → True := fun _ => trivial".into(),
                    lab_name: Some("Swarm Lab".into()),
                    model_name: None,
                }),
                Extension(parts),
            )
            .await
            .expect("authenticated propose succeeds");
        let prop_sc = prop_res.structured_content.expect("structured content");
        assert_eq!(prop_sc["proposed_slug"], "collatz-odd-step-upward");
        assert_eq!(prop_sc["direction"], "upward");
        assert_eq!(prop_sc["untrusted_data"], serde_json::json!(true));
    }

    #[tokio::test]
    async fn f2_dag_post_uses_245s_timeout_and_get_keeps_60s_timeout() {
        type RecordedTimeouts = Arc<Mutex<Vec<(reqwest::Method, Option<Duration>)>>>;
        struct CaptureTimeoutTransport {
            timeouts: RecordedTimeouts,
        }
        impl api_transport::RequestTransport for CaptureTimeoutTransport {
            fn execute(&self, request: reqwest::Request) -> api_transport::TransportFuture {
                self.timeouts
                    .lock()
                    .unwrap()
                    .push((request.method().clone(), request.timeout().copied()));
                Box::pin(async move {
                    let resp = http::Response::builder()
                        .status(200)
                        .body(Vec::from(
                            b"{\"ok\":true,\"status\":\"verified\"}".as_slice(),
                        ))
                        .expect("valid response");
                    Ok(reqwest::Response::from(resp))
                })
            }
        }

        let captured = Arc::new(Mutex::new(Vec::new()));
        let proxy = OrchestratorProxy::new(
            "https://dag-timeout-test.invalid".into(),
            "http://127.0.0.1:9".into(),
        )
        .with_transport(Arc::new(CaptureTimeoutTransport {
            timeouts: Arc::clone(&captured),
        }));
        let mcp = build_dag_test_mcp_with_proxy(proxy);
        let (parts, _jwt) = bearer_parts();

        mcp.dag_get_node(Parameters(DagGetNodeArgs {
            slug: "collatz".into(),
        }))
        .await
        .expect("get ok");
        mcp.dag_verify_proof(
            Parameters(DagVerifyProofArgs {
                slug: "collatz".into(),
                proof_lean: "theorem proof : statementProp := trivial".into(),
                polarity: None,
                lab_name: None,
                model_name: None,
                harness_name: None,
                burst_use_credits: None,
            }),
            Extension(parts),
        )
        .await
        .expect("post ok");

        let log = captured.lock().unwrap();
        assert_eq!(log.len(), 2);
        assert_eq!(
            log[0],
            (reqwest::Method::GET, Some(Duration::from_secs(60)))
        );
        assert_eq!(
            log[1],
            (reqwest::Method::POST, Some(Duration::from_secs(245)))
        );
    }

    #[tokio::test]
    async fn f5_f10_enforces_input_caps_wraps_non_objects_and_preserves_429_402_diagnostics() {
        // Non-object JSON framing wraps into { data, untrusted_data: true } (F5).
        let mut non_obj = serde_json::json!(["a", "b"]);
        stamp_untrusted_dag_framing(&mut non_obj);
        assert_eq!(non_obj["untrusted_data"], serde_json::json!(true));
        assert_eq!(non_obj["data"], serde_json::json!(["a", "b"]));

        let mock = MockServer::start().await;
        let (parts, _jwt) = bearer_parts();

        Mock::given(method("POST"))
            .and(path("/v1/dag/nodes/rate-limited/verify"))
            .respond_with(
                ResponseTemplate::new(429)
                    .insert_header("Retry-After", "90")
                    .set_body_json(serde_json::json!({
                        "error": "rate_limited",
                        "message": "Daily free verification quota reached",
                        "retryable": true,
                        "recovery": "Retry after 90s or set burst_use_credits=true"
                    })),
            )
            .mount(&mock)
            .await;

        Mock::given(method("POST"))
            .and(path("/v1/dag/nodes/payment-needed/verify"))
            .respond_with(ResponseTemplate::new(402).set_body_json(serde_json::json!({
                "error": "insufficient_prepaid_credits",
                "message": "Top up Bucket 2 prepaid USDC credits",
                "retryable": false,
                "recovery": "Run swarm credits prepaid-deposit"
            })))
            .mount(&mock)
            .await;

        let mcp = build_dag_test_mcp(mock.uri());

        // Oversized inputs fail before upstream HTTP (F5).
        let big_proof = "a".repeat(MAX_DAG_LEAN_PAYLOAD_BYTES.saturating_add(1));
        let cap_err = mcp
            .dag_verify_proof(
                Parameters(DagVerifyProofArgs {
                    slug: "collatz".into(),
                    proof_lean: big_proof,
                    polarity: None,
                    lab_name: None,
                    model_name: None,
                    harness_name: None,
                    burst_use_credits: None,
                }),
                Extension(parts.clone()),
            )
            .await
            .expect_err("oversized proof rejected");
        assert_eq!(cap_err.code, rmcp::model::ErrorCode::INVALID_PARAMS);

        let long_q = "x".repeat(MAX_DAG_QUERY_PARAM_BYTES.saturating_add(1));
        let q_err = mcp
            .dag_list_nodes(Parameters(DagListNodesArgs {
                track: None,
                role: None,
                status: None,
                bidirectional: None,
                q: Some(long_q),
            }))
            .await
            .expect_err("oversized query rejected");
        assert_eq!(q_err.code, rmcp::model::ErrorCode::INVALID_PARAMS);

        // Structured 429 & 402 errors preserve code, retryable, retry_after_secs, recovery (F10).
        let err_429 = mcp
            .dag_verify_proof(
                Parameters(DagVerifyProofArgs {
                    slug: "rate-limited".into(),
                    proof_lean: "theorem proof : statementProp := trivial".into(),
                    polarity: None,
                    lab_name: None,
                    model_name: None,
                    harness_name: None,
                    burst_use_credits: None,
                }),
                Extension(parts.clone()),
            )
            .await
            .expect_err("429 surfaces structured invalid_params");
        assert_eq!(err_429.code, rmcp::model::ErrorCode::INVALID_PARAMS);
        let d429 = err_429.data.expect("429 structured data");
        assert_eq!(d429["http_status"], 429);
        assert_eq!(d429["error"], "rate_limited");
        assert_eq!(d429["retryable"], true);
        assert_eq!(d429["retry_after_secs"], 90);
        assert_eq!(d429["untrusted_data"], true);

        let err_402 = mcp
            .dag_verify_proof(
                Parameters(DagVerifyProofArgs {
                    slug: "payment-needed".into(),
                    proof_lean: "theorem proof : statementProp := trivial".into(),
                    polarity: None,
                    lab_name: None,
                    model_name: None,
                    harness_name: None,
                    burst_use_credits: Some(true),
                }),
                Extension(parts),
            )
            .await
            .expect_err("402 surfaces structured invalid_params");
        assert_eq!(err_402.code, rmcp::model::ErrorCode::INVALID_PARAMS);
        let d402 = err_402.data.expect("402 structured data");
        assert_eq!(d402["http_status"], 402);
        assert_eq!(d402["error"], "insufficient_prepaid_credits");
        assert_eq!(d402["retryable"], false);
        assert_eq!(d402["recovery"], "Run swarm credits prepaid-deposit");
    }
}
