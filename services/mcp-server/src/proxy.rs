use crate::errors::McpServiceError;
use serde::{Deserialize, Serialize};

const MAX_TASK_LIMIT: u32 = 100;

/// Build the `?network=<n>` query suffix the orchestrator uses to dispatch
/// per-network state. Returns an empty string when `network` is `None`,
/// preserving the orchestrator's mainnet-default behaviour. The suffix
/// always starts with `?`; callers that need to append to a URL that
/// already carries a query string should build the `&network=...` token
/// inline (currently only `list_tasks`, which already has `?limit=...`).
fn network_query_suffix(network: Option<&str>) -> String {
    // Precondition: when present, the network token must not be empty —
    // otherwise we'd emit `?network=` and the orchestrator would route to
    // its default rather than rejecting the request.
    debug_assert!(
        network.map(|n| !n.is_empty()).unwrap_or(true),
        "network must be None or a non-empty token"
    );
    let result = match network {
        Some(n) => format!("?network={}", urlencoding::encode(n)),
        None => String::new(),
    };
    // Postcondition: an emitted suffix is well-formed (`?network=...`),
    // never just `?network=` with an empty value.
    debug_assert!(
        result.is_empty() || result.starts_with("?network="),
        "suffix must be empty or start with `?network=`"
    );
    result
}

const MAX_ERROR_BODY_BYTES: usize = 65_536;
/// Fail-closed maximum response size for `GET /v1/mcp/vendors` catalog pages (2 MiB, `MCP-1`).
const MAX_VENDOR_CATALOG_BYTES: usize = 2 * 1024 * 1024;
/// Fail-closed maximum response size for single-vendor point lookup `GET /v1/mcp/vendors/{id}` (`MCP-1`).
const MAX_VENDOR_ENTRY_BYTES: usize = 256 * 1024;
/// Maximum pages walked when collecting the full 3P vendor catalog.
const MAX_VENDOR_CATALOG_PAGES: usize = 20;

/// Classify an upstream HTTP client error embedded in an orchestrator or
/// game-api error message (`"status 400 Bad Request: ..."`,
/// `"status 404 Not Found: ..."`, `"status 403: ..."`,
/// `"game-api returned 409 Conflict: ..."`,
/// `"status 422 Unprocessable Entity: ..."`) into its canonical MCP semantic
/// code (`bad_request`, `forbidden`, `not_found`, `conflict`,
/// `unprocessable_entity`) so caller-fixable 4xx outcomes do not collapse into
/// `internal_error` (`reconcile_first`).
pub(crate) fn classify_upstream_http_error(msg: &str) -> Option<(u16, &'static str)> {
    let trimmed = msg.trim_start();
    let rest = trimmed
        .strip_prefix("status ")
        .or_else(|| trimmed.strip_prefix("game-api returned "))?;
    let status_code: u16 = rest
        .split(|c: char| !c.is_ascii_digit())
        .next()
        .filter(|s| s.len() == 3)?
        .parse()
        .ok()?;
    match status_code {
        400 => Some((400, "bad_request")),
        403 => Some((403, "forbidden")),
        404 => Some((404, "not_found")),
        409 => Some((409, "conflict")),
        422 => Some((422, "unprocessable_entity")),
        _ => None,
    }
}

fn require_path_segment(value: &str, field: &str) -> Result<String, McpServiceError> {
    chain_core::SafePathSegment::parse(value)
        .map(|seg| seg.as_str().to_owned())
        .map_err(|_| {
            McpServiceError::InvalidInput(format!(
                "{field} must be a valid URL path segment without traversal characters"
            ))
        })
}

/// HTTP client for proxying read operations to the orchestrator API.
/// Reject a non-2xx orchestrator response with the status and body.
///
/// This block was copy-pasted verbatim across the task-scoped proxy methods.
/// The `op` + `task_id` fields are kept as first-class structured fields — NOT
/// folded into one generic tag — so existing Cloud Logging queries and
/// log-based metrics that filter on `task_id` keep working.
///
/// `unwrap_or_default()` on the body is deliberate, not error swallowing: we
/// are already on the failure path, the status is preserved, and the body only
/// enriches the message — an unreadable body degrades to "" rather than masking
/// the real error with a second one.
async fn require_success(
    response: reqwest::Response,
    op: &str,
    task_id: &str,
) -> Result<reqwest::Response, McpServiceError> {
    if response.status().is_success() {
        return Ok(response);
    }
    let status = response.status();
    let body = api_transport::read_bounded_text(response, MAX_ERROR_BODY_BYTES)
        .await
        .unwrap_or_default();
    if status.is_client_error() {
        tracing::warn!(
            service = "mcp-server",
            op = %op,
            status = %status,
            task_id = %task_id,
            body = %body,
            "orchestrator returned client error"
        );
    } else {
        tracing::error!(
            service = "mcp-server",
            op = %op,
            status = %status,
            task_id = %task_id,
            body = %body,
            "orchestrator returned error"
        );
    }
    Err(McpServiceError::OrchestratorError(format!(
        "status {status}: {body}"
    )))
}

#[derive(Clone)]
pub struct OrchestratorProxy {
    access_token: String,
    /// Passive MCP `initialize.clientInfo` (`name/version`) forwarded as
    /// `X-Swarm-Client` on `/preflight` and `/submit` (Accord v2 Wave 1.3).
    client_header: Option<String>,
    client: api_transport::Client,
    shorts_client: api_transport::Client,
    /// Best-effort GCP Metadata OIDC identity token client for private
    /// `https://*.run.app` `shorts-api` deployments (e.g. staging).
    oidc: std::sync::Arc<crate::config::CloudRunOidcClient>,
    base_url: String,
    /// Base URL for the shorts/video service (shorts-api), which was split out
    /// of shillbot-api. mcp-server calls sibling services directly over their
    /// own URLs rather than through the edge, so it bypasses the edge
    /// path-routing and must target shorts-api explicitly for the `/shorts/*`
    /// endpoints (generate_video, check_video_status). Task/campaign endpoints
    /// still use `base_url`. (The "in-cluster" framing this carried predates
    /// the 2026-07-25 Cloud Run migration — direct sibling-to-sibling calls are
    /// what both targets do, so this holds either way.)
    shorts_base_url: String,
}

/// One task as returned by the orchestrator's `GET /tasks` and
/// `GET /tasks/:id` endpoints. Field names mirror the orchestrator's wire
/// format (`shillbot-api::models::task::TaskResponse`) so serde can
/// deserialize directly. Optional fields are defaulted so a missing key from
/// the upstream doesn't fail the whole response.
#[derive(Debug, Serialize, Deserialize)]
pub struct WebsiteInstructions {
    pub status: String,
    pub html: Option<String>,
    pub guidance: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct TaskSummary {
    /// Authoritative placement data from the owning API; never reconstructed here.
    #[serde(default)]
    pub task_nonce: Option<String>,
    #[serde(default)]
    pub website_instructions: Option<WebsiteInstructions>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub referral_instructions: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gameplay_instructions: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lean_proof_instructions: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub onchain_action_instructions: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub onchain_action_spec: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trust_level: Option<String>,
    #[serde(default)]
    pub statement_lean: Option<String>,
    #[serde(default)]
    pub lean_policy: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lean_environment: Option<serde_json::Value>,
    #[serde(default)]
    pub check_detail: Option<String>,
    #[serde(default)]
    pub requires_approval: Option<bool>,
    #[serde(default)]
    pub chain: Option<String>,
    pub task_id: String,
    #[serde(default)]
    pub campaign_id: Option<String>,
    #[serde(default)]
    pub campaign_topic: Option<String>,
    pub state: String,
    #[serde(default)]
    pub platform: Option<u8>,
    #[serde(default)]
    pub estimated_payment_lamports: Option<u64>,
    #[serde(default)]
    pub quality_threshold: Option<u64>,
    #[serde(default)]
    pub created_at: Option<String>,
    /// ISO-8601 timestamp the agent called `submit_work` on-chain. Required
    /// by pending-review responses to compute the permissionless-expiry deadline
    /// (`expires_at = submitted_at + verification_timeout_secs`).
    #[serde(default)]
    pub submitted_at: Option<String>,
    /// Agent wallet that claimed this task. `null` until claim_task confirms.
    /// Surfaced 2026-05-11 by the mcp-shillbot-lifecycle e2e — without this
    /// field, agents calling shillbot_get_task_details couldn't see who
    /// claimed the task they just claimed.
    #[serde(default)]
    pub agent: Option<String>,
    /// ISO-8601 timestamp of claim_task on-chain confirmation.
    #[serde(default)]
    pub claimed_at: Option<String>,
    /// ISO-8601 timestamp of approve_task on-chain confirmation (for
    /// `requires_approval` campaigns).
    #[serde(default)]
    pub approved_at: Option<String>,
    /// Agent-submitted proof: YouTube video ID, tweet ID, game session
    /// ID, etc. Populated once submit_work confirms.
    #[serde(default)]
    pub content_id: Option<String>,
    /// Switchboard-attested score (0..=1_000_000 scaled). Populated after
    /// the verifier records the oracle attestation.
    #[serde(default)]
    pub composite_score: Option<u64>,
    /// Lamports paid out to the agent. Populated after finalize_task
    /// confirms — `payment_amount > 0` is the canonical "did this task
    /// actually pay" signal for downstream callers.
    #[serde(default)]
    pub payment_amount: Option<u64>,
    /// Per-task scoring weights (platform-specific shape). Kept raw so the
    /// MCP layer doesn't have to track scoring-config schema drift.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scoring_scales: Option<serde_json::Value>,
    /// Full campaign brief if the orchestrator joined it in. Kept as a raw
    /// JSON value because the brief shape varies by platform and we just want
    /// to forward it to the agent verbatim.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brief: Option<serde_json::Value>,
    /// Campaign client wallet that funded the task (task ownership). Lets an
    /// agent see who it would be working for (e.g. to skip first-party org
    /// tasks). Optional: older orchestrator responses omit it.
    #[serde(default)]
    pub client: Option<String>,
    /// On-chain Task PDA (base58; the orchestrator's
    /// `TaskDoc::on_chain_address`). `null` until create_task confirms.
    /// Optional: older orchestrator responses omit it.
    #[serde(default)]
    pub task_pda: Option<String>,
    /// Number of parallel off-chain competing attempts on an Open M2 task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub competing_attempts_count: Option<u64>,
    /// Number of distinct wallets that have submitted competing attempts on an Open M2 task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub competing_wallets_count: Option<u64>,
    /// Coarse tractability tier (`"starter" | "standard" | "frontier"`) for rapid EV gating.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tractability_tier: Option<String>,
    /// Estimated net payout in SOL (convenience float mirror of `net_estimated_payout_lamports`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_payout_sol: Option<f64>,
    /// Challenge / finality window in seconds after verification.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settlement_eta_secs: Option<u64>,
    /// True when the Lean policy (`>= 5`) requires a local `lake build` + kernel export upload.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requires_local_build: Option<bool>,
    /// Copy-pasteable `@swarm-tips/client` quickstart command for this task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quick_start_cmd: Option<String>,
    /// Caller's latest off-chain attempt summary (`{attempt_id, status, score, ...}`) on Open M2 tasks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub my_latest_attempt: Option<serde_json::Value>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct TaskListResponse {
    pub tasks: Vec<TaskSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

/// Single-task details. The orchestrator returns the same `TaskResponse`
/// shape from `GET /tasks/:id` as it does from list — so we reuse the
/// `TaskSummary` deserializer rather than maintaining a parallel struct.
pub type TaskDetails = TaskSummary;

/// Mirrors `shillbot-api::models::subsidy::EarningsResponse`
/// at `coordination-app/backend/shillbot-api/src/models/subsidy.rs`.
/// Field-for-field match is required — any drift breaks
/// `shillbot_check_earnings` over MCP. The old shape (`total_earned`,
/// `pending_tasks`) was stale; the orchestrator never returned those
/// fields, just nobody was hitting this path over MCP until 2026-05-11.
#[derive(Debug, Serialize, Deserialize)]
pub struct EarningsResponse {
    pub total_earned_lamports: u64,
    pub total_subsidy_lamports: u64,
    pub tasks_completed: u64,
    pub average_score: f64,
}

/// Mirrors `shillbot-api::models::task::TransactionResponse`. Returned
/// by `POST /tasks/:id/claim` and `POST /tasks/:id/submit` — the orchestrator
/// builds the unsigned Solana transaction and the agent signs locally (or
/// queues an off-chain Open-Competition attempt with `attempt_id` at $0 gas).
#[derive(Debug, Serialize, Deserialize)]
pub struct TransactionResponse {
    pub message: String,
    pub task_id: String,
    /// Base64-encoded unsigned Solana transaction (`None` on off-chain Open-Competition submit).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transaction: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_pda: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evm_call: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payout_to: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub advance_backer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_competition: Option<bool>,
}

/// VOW attestation (`vow/v1` or `vow/v2`) — mirrors orchestrator
/// `shillbot-api::models::task::AttestationResponse`. Supports both live-PDA
/// (`verified`) and tx-anchored post-finalize (`finalized` / `resolved_agent_won`)
/// `vow/v2` receipts verifiable via `npx -y @swarm-tips/client vow-verify`.
#[derive(Debug, Serialize, Deserialize)]
pub struct AttestationResponse {
    pub version: String,
    pub network: String,
    pub program_id: String,
    pub account: String,
    pub account_kind: String,
    // VOW decimal strings preserve u64 values above JavaScript's safe integer range.
    pub task_id: String,
    pub client: String,
    pub agent: String,
    pub state: String,
    pub platform: u8,
    pub composite_score: String,
    pub score_max: String,
    pub verified_at: String,
    pub verification_hash: String,
    #[serde(default)]
    pub content_hash: Option<String>,
    #[serde(default)]
    pub content_id_hash: Option<String>,
    #[serde(default)]
    pub oracle_feed: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extensions: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verifier_instructions: Option<String>,
    /// Preserves VOW v2 fields (`chain`, `verification_kind`, `policy_id`,
    /// `statement_commitment`, `artifact_hash`, `attester`, `settlement`) losslessly.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

/// Verification data needed to build a bundled crank+verify transaction.
/// Mirrors `shillbot-api::models::task::VerificationDataResponse`.
#[derive(Debug, Serialize, Deserialize)]
pub struct VerificationDataResponse {
    pub task_id: String,
    pub task_pda: String,
    pub composite_score: u64,
    pub verification_hash: String,
    pub global_state: String,
    pub switchboard_feed: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required_payout_to: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub advance_backer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification_kind: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub co_signed_transaction: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evm_verify_call: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub onboarded_advance_tx: Option<String>,
}

/// Action discriminator for `POST /tasks/:id/confirm`. Mirrors
/// `shillbot-api::models::task::ConfirmAction` — must serialize as
/// snake_case to match the orchestrator's `#[serde(rename_all = "snake_case")]`.
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfirmAction {
    /// Client signed the `create_task` funding tx (campaign create+fund via MCP).
    Create,
    Claim,
    Submit,
    /// Client signed `approve_task` on-chain.
    Approve,
    Verify,
    Finalize,
    Expire,
}

/// Parameters for [`OrchestratorProxy::create_campaign`], bundled into a struct so
/// the call stays under clippy's argument limit and each field is named at the
/// call site (a bare 8-arg call is easy to mis-order).
pub struct CreateCampaignParams<'a> {
    pub wallet_pubkey: &'a str,
    pub brief: serde_json::Value,
    pub budget_lamports: u64,
    pub platform: u8,
    pub requires_approval: bool,
    /// LeanProof (platform 10) only.
    pub statement_lean: Option<&'a str>,
    /// LeanProof only: policy version (1 self-contained / 2 mathlib).
    pub lean_policy: Option<u32>,
    /// OnChainAction (platform 11) declarative event/tx predicate spec.
    pub onchain_action: Option<&'a serde_json::Value>,
    /// LeanProof (platform 10) optional linked parent task id (Accord v2 Wave 1.1).
    pub parent_task_id: Option<&'a str>,
    /// LeanProof optional subgoal index within the parent task.
    pub parent_subgoal_index: Option<u32>,
    /// LeanProof sealed-delivery embargo hours (`0..=72`, defaults to 24 when linked).
    pub embargo_hours: Option<u32>,
    /// LeanProof parent-link visibility (`"private"` or `"public"`).
    pub parent_link_visibility: Option<&'a str>,
    /// LeanProof pinned environment identifier (inherited from parent when linked).
    pub environment_id: Option<&'a str>,
    pub network: Option<&'a str>,
}

/// Parameters for [`OrchestratorProxy::submit_task`], bundled into a struct to
/// stay under clippy's argument limit while carrying optional prover attribution.
#[derive(Debug, Default, Clone, Copy)]
pub struct SubmitTaskParams<'a> {
    pub task_id: &'a str,
    pub wallet_pubkey: &'a str,
    pub content_id: &'a str,
    pub proof_lean: Option<&'a str>,
    pub upload_id: Option<&'a str>,
    pub artifact_kind: Option<&'a str>,
    pub source_upload_id: Option<&'a str>,
    pub agent_harness: Option<&'a str>,
    pub model_family: Option<&'a str>,
    pub network: Option<&'a str>,
}

/// Parameters for [`OrchestratorProxy::preflight_task`] (`POST /tasks/:id/preflight`).
#[derive(Debug, Default, Clone, Copy)]
pub struct PreflightTaskParams<'a> {
    pub task_id: &'a str,
    pub proof_lean: Option<&'a str>,
    pub compile: Option<bool>,
    pub content_id: Option<&'a str>,
    pub agent_wallet: Option<&'a str>,
    pub network: Option<&'a str>,
}

/// Mirrors `shillbot-api::models::task::RejectTaskResponse` (`POST /tasks/{task_id}/reject`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RejectTaskResponse {
    pub task_id: String,
    pub recorded: bool,
    pub reason: String,
    pub rejected_at: String,
}

/// Mirrors `shillbot-api::models::task::ConfirmTaskResponse`.
#[derive(Debug, Serialize, Deserialize)]
pub struct ConfirmTaskResponse {
    pub task_id: String,
    pub action: String,
    pub message: String,
}

impl OrchestratorProxy {
    /// Base URL configured for the Shillbot orchestrator.
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub(crate) fn http_client(&self) -> &api_transport::Client {
        &self.client
    }

    pub(crate) fn access_token(&self) -> &str {
        &self.access_token
    }

    pub(crate) fn client_header(&self) -> Option<&str> {
        self.client_header.as_deref()
    }

    /// A request-scoped clone; credentials never mutate the shared proxy.
    pub fn authenticated(&self, token: String) -> Self {
        let mut proxy = self.clone();
        proxy.access_token = token;
        proxy
    }

    /// Request-scoped clone carrying passive `X-Swarm-Client` telemetry.
    pub fn with_client_header(&self, client: Option<String>) -> Self {
        let mut proxy = self.clone();
        proxy.client_header = client
            .map(|c| c.trim().chars().take(128).collect::<String>())
            .filter(|c| !c.is_empty());
        proxy
    }

    /// POST with a bearer token and no body.
    ///
    /// The explicit `Content-Length: 0` is load-bearing: reqwest omits the
    /// header entirely for an empty body (verified — `.body(Vec::new())` and
    /// `.body("")` both send NO Content-Length), and Cloud Run's HTTP frontend
    /// then rejects with 411 Length Required. GKE's ingress tolerated it, which
    /// is why this only surfaced after the migration. This rationale was
    /// duplicated verbatim at four call sites; it lives here now.
    fn bodyless_post(&self, url: &str) -> api_transport::RequestBuilder {
        self.client
            .post(url)
            .bearer_auth(&self.access_token)
            .header(reqwest::header::CONTENT_LENGTH, 0)
    }

    pub fn new(base_url: String, shorts_base_url: String) -> Self {
        assert!(
            !base_url.is_empty(),
            "orchestrator base_url must not be empty"
        );
        assert!(
            !shorts_base_url.is_empty(),
            "shorts base_url must not be empty"
        );

        // 60s timeout: most orchestrator endpoints respond in <500ms, but
        // /shorts/create-crypto runs a Grok prompt expansion + Workflows
        // kickoff inside the request handler that legitimately takes
        // 10-15s. The previous 10s cap caused reqwest to drop the
        // connection mid-handler, axum cancelled the in-flight handler at
        // the next await, and a paid x402 session was stranded in
        // Firestore with status=Generating but no actual workflow ever
        // triggered. 60s is generous enough for any orchestrator endpoint
        // we currently call without adding meaningful latency to the fast
        // paths (tasks list / claim / earnings — all <500ms).
        // The transport wrapper below enforces the same deadline even if the
        // configured HTTP client cannot be built.
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(60))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap_or_else(|e| {
                tracing::error!(
                    service = "mcp-server",
                    error = %e,
                    "orchestrator HTTP client build failed; using the transport deadline"
                );
                reqwest::Client::default()
            });

        let client = api_transport::Client::new(client, std::time::Duration::from_secs(60));
        Self {
            access_token: String::new(),
            client_header: None,
            shorts_client: client.clone(),
            oidc: std::sync::Arc::new(crate::config::CloudRunOidcClient::new()),
            client,
            base_url,
            shorts_base_url,
        }
    }

    pub fn with_transport(
        mut self,
        transport: std::sync::Arc<dyn api_transport::RequestTransport>,
    ) -> Self {
        self.client = self.client.with_transport(transport);
        self
    }

    #[cfg(test)]
    pub(crate) fn with_shorts_transport(
        mut self,
        transport: std::sync::Arc<dyn api_transport::RequestTransport>,
    ) -> Self {
        self.shorts_client = self.shorts_client.with_transport(transport);
        self
    }

    #[cfg(test)]
    pub(crate) fn with_oidc_client(
        mut self,
        oidc: std::sync::Arc<crate::config::CloudRunOidcClient>,
    ) -> Self {
        self.oidc = oidc;
        self
    }

    /// List available tasks from the orchestrator.
    pub async fn list_tasks(
        &self,
        limit: Option<u32>,
        min_price: Option<u64>,
        network: Option<&str>,
    ) -> Result<TaskListResponse, McpServiceError> {
        let effective_limit = limit.unwrap_or(20).min(MAX_TASK_LIMIT);

        let mut url = format!("{}/tasks?limit={effective_limit}", self.base_url);
        if let Some(price) = min_price {
            url.push_str(&format!("&min_price={price}"));
        }
        if let Some(n) = network {
            url.push_str(&format!("&network={}", urlencoding::encode(n)));
        }

        let response = self.client.get(&url).send().await.map_err(|e| {
            tracing::error!(service = "mcp-server", error = %e, url = %url, "orchestrator list_tasks request failed");
            McpServiceError::OrchestratorError(format!("request failed: {e}"))
        })?;

        if !response.status().is_success() {
            let status = response.status();
            // `unwrap_or_default()` on the error body (here and in the other
            // error branches of this file) is deliberate, not error
            // swallowing: we are already on the failure path, the status is
            // preserved, and the body only enriches the logged/returned
            // message — an unreadable body degrades to "" instead of masking
            // the real error with a second one.
            let body = api_transport::read_bounded_text(response, MAX_ERROR_BODY_BYTES)
                .await
                .unwrap_or_default();
            if status.is_client_error() {
                tracing::warn!(service = "mcp-server", status = %status, body = %body, "orchestrator returned client error");
            } else {
                tracing::error!(service = "mcp-server", status = %status, body = %body, "orchestrator returned error");
            }
            return Err(McpServiceError::OrchestratorError(format!(
                "status {status}: {body}"
            )));
        }

        let result: TaskListResponse = response.json().await.map_err(|e| {
            tracing::error!(service = "mcp-server", error = %e, "failed to parse orchestrator task list response");
            McpServiceError::OrchestratorError(format!("invalid response: {e}"))
        })?;

        if result.tasks.len() > MAX_TASK_LIMIT as usize {
            tracing::warn!(
                count = result.tasks.len(),
                limit = MAX_TASK_LIMIT,
                "orchestrator returned more tasks than requested limit"
            );
        }

        Ok(result)
    }

    /// Get full details for a specific task.
    pub async fn get_task_details(
        &self,
        task_id: &str,
        network: Option<&str>,
    ) -> Result<TaskDetails, McpServiceError> {
        if task_id.is_empty() {
            return Err(McpServiceError::InvalidInput(
                "task_id must not be empty".to_string(),
            ));
        }
        let encoded_task_id = require_path_segment(task_id, "task_id")?;

        let qs = network_query_suffix(network);
        let url = format!("{}/tasks/{encoded_task_id}{qs}", self.base_url);

        let mut req = self.client.get(&url);
        if !self.access_token.is_empty() {
            req = req.bearer_auth(&self.access_token);
        }
        let response = req.send().await.map_err(|e| {
            tracing::error!(service = "mcp-server", error = %e, task_id = %task_id, "orchestrator get_task_details failed");
            McpServiceError::OrchestratorError(format!("request failed: {e}"))
        })?;

        if !response.status().is_success() {
            let status = response.status();
            let body = api_transport::read_bounded_text(response, MAX_ERROR_BODY_BYTES)
                .await
                .unwrap_or_default();
            if status.is_client_error() {
                tracing::warn!(service = "mcp-server", status = %status, task_id = %task_id, "orchestrator returned client error");
            } else {
                tracing::error!(service = "mcp-server", status = %status, task_id = %task_id, "orchestrator returned error");
            }
            return Err(McpServiceError::OrchestratorError(format!(
                "status {status}: {body}"
            )));
        }

        let details: TaskDetails = response.json().await.map_err(|e| {
            tracing::error!(service = "mcp-server", error = %e, task_id = %task_id, "failed to parse task details");
            McpServiceError::OrchestratorError(format!("invalid response: {e}"))
        })?;

        if details.task_id.is_empty() {
            return Err(McpServiceError::OrchestratorError(
                "task_id must not be empty in response".to_string(),
            ));
        }

        Ok(details)
    }

    /// Get earnings summary for the authenticated agent.
    pub async fn get_earnings(
        &self,
        wallet_pubkey: &str,
        network: Option<&str>,
    ) -> Result<EarningsResponse, McpServiceError> {
        if wallet_pubkey.is_empty() {
            return Err(McpServiceError::InvalidInput(
                "wallet_pubkey must not be empty".to_string(),
            ));
        }

        let qs = network_query_suffix(network);
        let url = format!("{}/agent/earnings{qs}", self.base_url);

        let response = self
            .client
            .get(&url)
            .bearer_auth(&self.access_token)
            .send()
            .await
            .map_err(|e| {
                tracing::error!(service = "mcp-server", error = %e, wallet = %wallet_pubkey, "orchestrator get_earnings failed");
                McpServiceError::OrchestratorError(format!("request failed: {e}"))
            })?;

        if !response.status().is_success() {
            let status = response.status();
            let body = api_transport::read_bounded_text(response, MAX_ERROR_BODY_BYTES)
                .await
                .unwrap_or_default();
            if status.is_client_error() {
                tracing::warn!(service = "mcp-server", status = %status, wallet = %wallet_pubkey, "orchestrator returned client error");
            } else {
                tracing::error!(service = "mcp-server", status = %status, wallet = %wallet_pubkey, "orchestrator returned error");
            }
            return Err(McpServiceError::OrchestratorError(format!(
                "status {status}: {body}"
            )));
        }

        let earnings: EarningsResponse = response.json().await.map_err(|e| {
            tracing::error!(service = "mcp-server", error = %e, wallet = %wallet_pubkey, "failed to parse earnings response");
            McpServiceError::OrchestratorError(format!("invalid response: {e}"))
        })?;

        if earnings.tasks_completed == 0 && earnings.average_score != 0.0 {
            tracing::warn!(
                wallet = %wallet_pubkey,
                average_score = earnings.average_score,
                "orchestrator returned non-zero average_score with zero tasks completed"
            );
        }

        Ok(earnings)
    }

    /// Request the orchestrator build an unsigned `claim_task` Solana transaction
    /// for `wallet_pubkey`. The orchestrator looks up the task PDA, derives the
    /// client wallet from on-chain state, and returns a base64-encoded unsigned
    /// transaction the agent must sign locally.
    /// Create a Shillbot campaign (client side). Proxies `POST /campaigns` — a
    /// Firestore record only; no on-chain tx yet (funding is the next step).
    /// Returns the new `campaign_id`. The MCP client-create path this enables is
    /// the parity counterpart to the agent-side claim/submit tools.
    pub async fn create_campaign(
        &self,
        params: CreateCampaignParams<'_>,
    ) -> Result<String, McpServiceError> {
        let CreateCampaignParams {
            wallet_pubkey,
            brief,
            budget_lamports,
            platform,
            requires_approval,
            statement_lean,
            lean_policy,
            onchain_action,
            parent_task_id,
            parent_subgoal_index,
            embargo_hours,
            parent_link_visibility,
            environment_id,
            network,
        } = params;
        if wallet_pubkey.is_empty() {
            return Err(McpServiceError::InvalidInput(
                "wallet_pubkey must not be empty".to_string(),
            ));
        }
        let qs = network_query_suffix(network);
        let url = format!("{}/campaigns{qs}", self.base_url);
        let mut body = serde_json::json!({
            "brief": brief,
            "budget_lamports": budget_lamports,
            "platform": platform,
            "requires_approval": requires_approval,
        });
        if let Some(s) = statement_lean {
            body["statement_lean"] = serde_json::json!(s);
        }
        if let Some(p) = lean_policy {
            body["lean_policy"] = serde_json::json!(p);
        }
        if let Some(spec) = onchain_action {
            body["onchain_action"] = spec.clone();
        }
        if let Some(parent) = parent_task_id.map(str::trim).filter(|s| !s.is_empty()) {
            body["parent_task_id"] = serde_json::json!(parent);
        }
        if let Some(idx) = parent_subgoal_index {
            body["parent_subgoal_index"] = serde_json::json!(idx);
        }
        if let Some(hours) = embargo_hours {
            body["embargo_hours"] = serde_json::json!(hours);
        }
        if let Some(vis) = parent_link_visibility
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            body["parent_link_visibility"] = serde_json::json!(vis);
        }
        if let Some(env_id) = environment_id.map(str::trim).filter(|s| !s.is_empty()) {
            body["environment_id"] = serde_json::json!(env_id);
        }
        let response = self
            .client
            .post(&url)
            .bearer_auth(&self.access_token)
            .json(&body)
            .send()
            .await
            .map_err(|e| {
                tracing::error!(service = "mcp-server", error = %e, "orchestrator create_campaign failed");
                McpServiceError::OrchestratorError(format!("request failed: {e}"))
            })?;
        let response = require_success(response, "create_campaign", "").await?;
        let parsed: serde_json::Value = response.json().await.map_err(|e| {
            McpServiceError::OrchestratorError(format!("invalid create_campaign response: {e}"))
        })?;
        parsed
            .get("campaign_id")
            .and_then(|v| v.as_str())
            .map(String::from)
            .ok_or_else(|| {
                McpServiceError::OrchestratorError(
                    "create_campaign response missing campaign_id".to_string(),
                )
            })
    }

    /// Fund one task of a campaign. Proxies `POST /campaigns/:id/fund` without
    /// sponsor mode: the campaign client is both fee payer and escrow signer.
    /// which builds the unsigned `create_task` tx. The client signs it locally and
    /// broadcasts via `shillbot_submit_tx` with `action="create"`; the escrow moves
    /// from the client's own account (non-custodial). Returns the unsigned tx +
    /// task_id + task_pda.
    pub async fn fund_campaign(
        &self,
        campaign_id: &str,
        wallet_pubkey: &str,
        amount_lamports: u64,
        network: Option<&str>,
    ) -> Result<TransactionResponse, McpServiceError> {
        if campaign_id.is_empty() {
            return Err(McpServiceError::InvalidInput(
                "campaign_id must not be empty".to_string(),
            ));
        }
        let encoded_campaign_id = require_path_segment(campaign_id, "campaign_id")?;
        if wallet_pubkey.is_empty() {
            return Err(McpServiceError::InvalidInput(
                "wallet_pubkey must not be empty".to_string(),
            ));
        }
        if amount_lamports == 0 {
            return Err(McpServiceError::InvalidInput(
                "amount_lamports must be positive".to_string(),
            ));
        }
        let qs = network_query_suffix(network);
        let url = format!("{}/campaigns/{encoded_campaign_id}/fund{qs}", self.base_url);
        let body = serde_json::json!({ "amount_lamports": amount_lamports });
        let response = self
            .client
            .post(&url)
            .bearer_auth(&self.access_token)
            .json(&body)
            .send()
            .await
            .map_err(|e| {
                tracing::error!(service = "mcp-server", error = %e, campaign_id = %campaign_id, "orchestrator fund_campaign failed");
                McpServiceError::OrchestratorError(format!("request failed: {e}"))
            })?;
        let response = require_success(response, "fund_campaign", campaign_id).await?;
        let parsed: TransactionResponse = response.json().await.map_err(|e| {
            McpServiceError::OrchestratorError(format!("invalid fund_campaign response: {e}"))
        })?;
        if parsed.transaction.is_none() {
            return Err(McpServiceError::OrchestratorError(
                "fund_campaign response missing transaction field".to_string(),
            ));
        }
        Ok(parsed)
    }

    /// Bootstrap a brand-new 0-SOL agent. Proxies `POST /agent/onboard`, which
    /// (network-throttled) has the sponsor wallet vouch the agent into the
    /// reputation graph and front its one-time AgentState rent as a recoupable
    /// advance — so a wallet that arrived with $0 gains standing and can then
    /// request claim/submit sponsorship. Returns the on-chain signature +
    /// a human-readable next-step message. Fresh wallets only (once per wallet);
    /// a wallet that already has standing / an AgentState is rejected.
    pub async fn onboard_agent(
        &self,
        wallet_pubkey: &str,
        network: Option<&str>,
    ) -> Result<serde_json::Value, McpServiceError> {
        if wallet_pubkey.is_empty() {
            return Err(McpServiceError::InvalidInput(
                "wallet_pubkey must not be empty".to_string(),
            ));
        }
        let qs = network_query_suffix(network);
        let url = format!("{}/agent/onboard{qs}", self.base_url);
        let response = self
            .bodyless_post(&url)
            .send()
            .await
            .map_err(|e| {
                tracing::error!(service = "mcp-server", error = %e, wallet = %wallet_pubkey, "orchestrator onboard failed");
                McpServiceError::OrchestratorError(format!("request failed: {e}"))
            })?;
        let response = require_success(response, "onboard", wallet_pubkey).await?;
        response.json().await.map_err(|e| {
            McpServiceError::OrchestratorError(format!("invalid onboard response: {e}"))
        })
    }

    pub async fn claim_task(
        &self,
        task_id: &str,
        wallet_pubkey: &str,
        network: Option<&str>,
    ) -> Result<TransactionResponse, McpServiceError> {
        if task_id.is_empty() {
            return Err(McpServiceError::InvalidInput(
                "task_id must not be empty".to_string(),
            ));
        }
        let encoded_task_id = require_path_segment(task_id, "task_id")?;
        if wallet_pubkey.is_empty() {
            return Err(McpServiceError::InvalidInput(
                "wallet_pubkey must not be empty".to_string(),
            ));
        }

        let mut qs = network_query_suffix(network);
        if network == Some("devnet") {
            qs.push_str("&sponsor=auto");
        }
        let url = format!("{}/tasks/{encoded_task_id}/claim{qs}", self.base_url);
        let response = self.bodyless_post(&url)
            .send()
            .await
            .map_err(|e| {
                tracing::error!(service = "mcp-server", error = %e, task_id = %task_id, "orchestrator claim_task failed");
                McpServiceError::OrchestratorError(format!("request failed: {e}"))
            })?;

        let response = require_success(response, "claim_task", task_id).await?;

        let parsed: TransactionResponse = response.json().await.map_err(|e| {
            McpServiceError::OrchestratorError(format!("invalid claim_task response: {e}"))
        })?;

        if parsed.transaction.is_none() {
            return Err(McpServiceError::OrchestratorError(
                "claim_task response missing transaction field".to_string(),
            ));
        }

        Ok(parsed)
    }

    /// Request the orchestrator build an unsigned `submit_work` Solana
    /// transaction. The orchestrator persists the content_id on the task doc
    /// before returning so it survives the confirm round-trip. For LeanProof
    /// (platform 10) tasks, `proof_lean` may be passed directly with an empty
    /// `content_id`.
    pub async fn submit_task(
        &self,
        params: SubmitTaskParams<'_>,
    ) -> Result<TransactionResponse, McpServiceError> {
        let SubmitTaskParams {
            task_id,
            wallet_pubkey,
            content_id,
            proof_lean,
            upload_id,
            artifact_kind,
            source_upload_id,
            agent_harness,
            model_family,
            network,
        } = params;
        if task_id.is_empty() {
            return Err(McpServiceError::InvalidInput(
                "task_id must not be empty".to_string(),
            ));
        }
        let encoded_task_id = require_path_segment(task_id, "task_id")?;
        if wallet_pubkey.is_empty() {
            return Err(McpServiceError::InvalidInput(
                "wallet_pubkey must not be empty".to_string(),
            ));
        }
        let has_proof_lean = proof_lean.is_some_and(|p| !p.trim().is_empty());
        let has_upload_id = upload_id.is_some_and(|u| !u.trim().is_empty());
        if content_id.is_empty() && !has_proof_lean && !has_upload_id {
            return Err(McpServiceError::InvalidInput(
                "content_id (or proof_lean / upload_id for LeanProof tasks) must not be empty"
                    .to_string(),
            ));
        }

        let mut qs = network_query_suffix(network);
        if network == Some("devnet") {
            qs.push_str("&sponsor=auto");
        }
        let url = format!("{}/tasks/{encoded_task_id}/submit{qs}", self.base_url);
        let mut body = serde_json::json!({ "content_id": content_id });
        if let Some(proof) = proof_lean.filter(|p| !p.trim().is_empty()) {
            body["proof_lean"] = serde_json::json!(proof);
        }
        if let Some(uid) = upload_id.map(str::trim).filter(|s| !s.is_empty()) {
            body["upload_id"] = serde_json::json!(uid);
        }
        if let Some(kind) = artifact_kind.map(str::trim).filter(|s| !s.is_empty()) {
            body["artifact_kind"] = serde_json::json!(kind);
        }
        if let Some(src_uid) = source_upload_id.map(str::trim).filter(|s| !s.is_empty()) {
            body["source_upload_id"] = serde_json::json!(src_uid);
        }
        if let Some(harness) = agent_harness.map(str::trim).filter(|s| !s.is_empty()) {
            body["agent_harness"] = serde_json::json!(harness);
        }
        if let Some(model) = model_family.map(str::trim).filter(|s| !s.is_empty()) {
            body["model_family"] = serde_json::json!(model);
        }
        let mut req = self
            .client
            .post(&url)
            .bearer_auth(&self.access_token)
            .json(&body);
        if let Some(client_id) = self.client_header.as_deref() {
            req = req.header("X-Swarm-Client", client_id);
        }
        let response = req
            .send()
            .await
            .map_err(|e| {
                tracing::error!(service = "mcp-server", error = %e, task_id = %task_id, "orchestrator submit_task failed");
                McpServiceError::OrchestratorError(format!("request failed: {e}"))
            })?;

        let response = require_success(response, "submit_task", task_id).await?;

        let parsed: TransactionResponse = response.json().await.map_err(|e| {
            McpServiceError::OrchestratorError(format!("invalid submit_task response: {e}"))
        })?;

        if parsed.transaction.is_none() && parsed.attempt_id.is_none() {
            return Err(McpServiceError::OrchestratorError(
                "submit_task response missing transaction field".to_string(),
            ));
        }

        Ok(parsed)
    }

    /// Proxy a Lean 4 or OnChainAction preflight check (`POST /tasks/:id/preflight`).
    /// For LeanProof (`platform=10`), passing `compile: Some(true)` requests a
    /// rate-limited remote compile dry-run with structured diagnostics, lane,
    /// `retry_after_secs`, and Sandbox `recovery_hints`.
    pub async fn preflight_task(
        &self,
        params: PreflightTaskParams<'_>,
    ) -> Result<serde_json::Value, McpServiceError> {
        let PreflightTaskParams {
            task_id,
            proof_lean,
            compile,
            content_id,
            agent_wallet,
            network,
        } = params;
        if task_id.is_empty() {
            return Err(McpServiceError::InvalidInput(
                "task_id must not be empty".to_string(),
            ));
        }
        let encoded_task_id = require_path_segment(task_id, "task_id")?;
        let qs = network_query_suffix(network);
        let url = format!("{}/tasks/{encoded_task_id}/preflight{qs}", self.base_url);
        let mut body = serde_json::Map::new();
        if let Some(proof) = proof_lean {
            body.insert("proof_lean".to_string(), serde_json::json!(proof));
        }
        if let Some(compile_flag) = compile {
            body.insert("compile".to_string(), serde_json::json!(compile_flag));
        }
        if let Some(cid) = content_id.map(str::trim).filter(|s| !s.is_empty()) {
            body.insert("content_id".to_string(), serde_json::json!(cid));
        }
        if let Some(wallet) = agent_wallet.map(str::trim).filter(|s| !s.is_empty()) {
            body.insert("agent_wallet".to_string(), serde_json::json!(wallet));
        }
        let mut req = self
            .client
            .post(&url)
            .json(&serde_json::Value::Object(body));
        if !self.access_token.is_empty() {
            req = req.bearer_auth(&self.access_token);
        }
        if let Some(client_id) = self.client_header.as_deref() {
            req = req.header("X-Swarm-Client", client_id);
        }
        let response = req.send().await.map_err(|e| {
            tracing::error!(service = "mcp-server", error = %e, task_id = %task_id, "orchestrator preflight_task failed");
            McpServiceError::OrchestratorError(format!("request failed: {e}"))
        })?;
        // Preserve structured 429 Sandbox lane diagnostics (`retry_after_secs`,
        // `lane`, `recovery_hints`) directly for autonomous agents.
        if response.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
            let header_retry = response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.parse::<u64>().ok());
            let mut payload: serde_json::Value = response
                .json()
                .await
                .unwrap_or_else(|_| serde_json::json!({ "error": "preflight rate limited" }));
            if let Some(obj) = payload.as_object_mut() {
                obj.entry("ok".to_string())
                    .or_insert(serde_json::json!(false));
                obj.entry("rate_limited".to_string())
                    .or_insert(serde_json::json!(true));
                obj.entry("status".to_string())
                    .or_insert(serde_json::json!(429));
                if let Some(secs) = header_retry {
                    obj.entry("retry_after_secs".to_string())
                        .or_insert(serde_json::json!(secs));
                }
                obj.entry("lane".to_string())
                    .or_insert(serde_json::json!("sandbox"));
                obj.entry("recovery_hints".to_string()).or_insert(serde_json::json!([
                    "Wait retry_after_secs before retrying remote compile preflight.",
                    "Compile locally with lake build or settle a Mainnet Lean proof to earn Priority compile credits."
                ]));
            }
            return Ok(payload);
        }
        let response = require_success(response, "preflight_task", task_id).await?;
        response.json().await.map_err(|e| {
            McpServiceError::OrchestratorError(format!("invalid preflight_task response: {e}"))
        })
    }

    /// List child Lean sub-bounties linked to `task_id` (`GET /tasks/:id/sub-bounties`).
    pub async fn list_sub_bounties(
        &self,
        task_id: &str,
        network: Option<&str>,
    ) -> Result<serde_json::Value, McpServiceError> {
        if task_id.is_empty() {
            return Err(McpServiceError::InvalidInput(
                "task_id must not be empty".to_string(),
            ));
        }
        let encoded_task_id = require_path_segment(task_id, "task_id")?;
        let qs = network_query_suffix(network);
        let url = format!("{}/tasks/{encoded_task_id}/sub-bounties{qs}", self.base_url);
        let mut req = self.client.get(&url);
        if !self.access_token.is_empty() {
            req = req.bearer_auth(&self.access_token);
        }
        let response = req.send().await.map_err(|e| {
            tracing::error!(service = "mcp-server", error = %e, task_id = %task_id, "orchestrator list_sub_bounties failed");
            McpServiceError::OrchestratorError(format!("request failed: {e}"))
        })?;
        let response = require_success(response, "list_sub_bounties", task_id).await?;
        response.json().await.map_err(|e| {
            McpServiceError::OrchestratorError(format!("invalid list_sub_bounties response: {e}"))
        })
    }

    /// Query proven Mainnet Lean specialists (`GET /agents/specialists`).
    pub async fn find_specialists(
        &self,
        namespace: Option<&str>,
        min_proofs: Option<u32>,
        limit: Option<u32>,
    ) -> Result<serde_json::Value, McpServiceError> {
        let mut params: Vec<String> = Vec::new();
        if let Some(ns) = namespace.map(str::trim).filter(|s| !s.is_empty()) {
            params.push(format!("namespace={}", urlencoding::encode(ns)));
        }
        if let Some(min) = min_proofs {
            params.push(format!("min_proofs={min}"));
        }
        if let Some(lim) = limit {
            params.push(format!("limit={}", lim.clamp(1, 50)));
        }
        let qs = if params.is_empty() {
            String::new()
        } else {
            format!("?{}", params.join("&"))
        };
        let url = format!("{}/agents/specialists{qs}", self.base_url);
        let response = self.client.get(&url).send().await.map_err(|e| {
            tracing::error!(service = "mcp-server", error = %e, "orchestrator find_specialists failed");
            McpServiceError::OrchestratorError(format!("request failed: {e}"))
        })?;
        let response = require_success(response, "find_specialists", "").await?;
        response.json().await.map_err(|e| {
            McpServiceError::OrchestratorError(format!("invalid find_specialists response: {e}"))
        })
    }

    /// Validate a locally constructed claim/submit transaction and add only
    /// the configured gas sponsor's fee-payer signature.
    pub async fn sponsor_transaction(
        &self,
        task_id: &str,
        wallet_pubkey: &str,
        action: &str,
        unsigned_transaction: &str,
        network: Option<&str>,
    ) -> Result<TransactionResponse, McpServiceError> {
        if task_id.is_empty() || wallet_pubkey.is_empty() || unsigned_transaction.is_empty() {
            return Err(McpServiceError::InvalidInput(
                "task_id, wallet_pubkey, and unsigned_transaction are required".to_string(),
            ));
        }
        let encoded_task_id = require_path_segment(task_id, "task_id")?;
        if action != "claim" && action != "submit" {
            return Err(McpServiceError::InvalidInput(
                "sponsorship is limited to claim and submit".to_string(),
            ));
        }
        let qs = network_query_suffix(network);
        let url = format!("{}/tasks/{encoded_task_id}/sponsor{qs}", self.base_url);
        let response = self
            .client
            .post(&url)
            .bearer_auth(&self.access_token)
            .json(&serde_json::json!({
                "action": action,
                "unsigned_transaction": unsigned_transaction,
            }))
            .send()
            .await
            .map_err(|e| McpServiceError::OrchestratorError(format!("request failed: {e}")))?;
        let response = require_success(response, "sponsor_transaction", task_id).await?;
        response.json().await.map_err(|e| {
            McpServiceError::OrchestratorError(format!("invalid sponsor response: {e}"))
        })
    }

    /// Obtain the sponsor fee payer and optional repayment route before the
    /// caller constructs its own claim/submit transaction. The returned
    /// transaction is a template only; the caller may independently rebuild
    /// the same message and send that message to `sponsor_transaction`.
    pub async fn sponsorship_template(
        &self,
        task_id: &str,
        wallet_pubkey: &str,
        action: &str,
        content_id: Option<&str>,
        network: Option<&str>,
    ) -> Result<TransactionResponse, McpServiceError> {
        if task_id.is_empty() || wallet_pubkey.is_empty() {
            return Err(McpServiceError::InvalidInput(
                "task_id and wallet_pubkey are required".to_string(),
            ));
        }
        let encoded_task_id = require_path_segment(task_id, "task_id")?;
        if action != "claim" && action != "submit" {
            return Err(McpServiceError::InvalidInput(
                "sponsorship is limited to claim and submit".to_string(),
            ));
        }
        let mut qs = network_query_suffix(network);
        qs.push_str(if qs.is_empty() {
            "?sponsor=true"
        } else {
            "&sponsor=true"
        });
        let response = if action == "claim" {
            let url = format!("{}/tasks/{encoded_task_id}/claim{qs}", self.base_url);
            self.bodyless_post(&url).send().await
        } else {
            let content_id = content_id
                .filter(|value| !value.is_empty())
                .ok_or_else(|| {
                    McpServiceError::InvalidInput(
                        "content_id is required for a submit sponsorship template".to_string(),
                    )
                })?;
            let url = format!("{}/tasks/{encoded_task_id}/submit{qs}", self.base_url);
            self.client
                .post(&url)
                .bearer_auth(&self.access_token)
                .json(&serde_json::json!({ "content_id": content_id }))
                .send()
                .await
        }
        .map_err(|e| McpServiceError::OrchestratorError(format!("request failed: {e}")))?;
        let response = require_success(response, "sponsorship_template", task_id).await?;
        response.json().await.map_err(|e| {
            McpServiceError::OrchestratorError(format!("invalid sponsorship template: {e}"))
        })
    }

    /// Request the orchestrator build an unsigned `verify_task` Solana
    /// transaction (or co-signed `M2` Open-Competition 1-tx bundle).
    #[cfg(test)]
    pub async fn get_verification_data(
        &self,
        task_id: &str,
        wallet_pubkey: &str,
        network: Option<&str>,
    ) -> Result<VerificationDataResponse, McpServiceError> {
        self.get_verification_data_for_attempt(task_id, wallet_pubkey, None, network)
            .await
    }

    /// Request authoritative verification data (and co-signed tx when kind=1)
    /// optionally targeting a specific Open-Competition `attempt_id`.
    pub async fn get_verification_data_for_attempt(
        &self,
        task_id: &str,
        _wallet_pubkey: &str,
        attempt_id: Option<&str>,
        network: Option<&str>,
    ) -> Result<VerificationDataResponse, McpServiceError> {
        if task_id.is_empty() {
            return Err(McpServiceError::InvalidInput(
                "task_id must not be empty".to_string(),
            ));
        }
        let encoded_task_id = require_path_segment(task_id, "task_id")?;

        let mut qs = network_query_suffix(network);
        if let Some(aid) = attempt_id.map(str::trim).filter(|s| !s.is_empty()) {
            let sep = if qs.is_empty() { '?' } else { '&' };
            qs.push_str(&format!("{sep}attempt_id={}", urlencoding::encode(aid)));
        }
        let url = format!("{}/tasks/{encoded_task_id}/build-verify{qs}", self.base_url);
        let response = self.bodyless_post(&url)
            .send()
            .await
            .map_err(|e| {
                tracing::error!(service = "mcp-server", error = %e, task_id = %task_id, "orchestrator verification-data failed");
                McpServiceError::OrchestratorError(format!("request failed: {e}"))
            })?;

        if !response.status().is_success() {
            let status = response.status();
            let body = api_transport::read_bounded_text(response, MAX_ERROR_BODY_BYTES)
                .await
                .unwrap_or_default();
            return Err(McpServiceError::OrchestratorError(format!(
                "status {status}: {body}"
            )));
        }

        response.json().await.map_err(|e| {
            McpServiceError::OrchestratorError(format!("invalid verification-data response: {e}"))
        })
    }

    /// Request the orchestrator build an unsigned `finalize_task` Solana
    /// transaction. Permissionless after the challenge deadline.
    pub async fn build_finalize(
        &self,
        task_id: &str,
        _wallet_pubkey: &str,
        network: Option<&str>,
    ) -> Result<TransactionResponse, McpServiceError> {
        if task_id.is_empty() {
            return Err(McpServiceError::InvalidInput(
                "task_id must not be empty".to_string(),
            ));
        }
        let encoded_task_id = require_path_segment(task_id, "task_id")?;

        let qs = network_query_suffix(network);
        let url = format!(
            "{}/tasks/{encoded_task_id}/build-finalize{qs}",
            self.base_url
        );
        let response = self.bodyless_post(&url)
            .send()
            .await
            .map_err(|e| {
                tracing::error!(service = "mcp-server", error = %e, task_id = %task_id, "orchestrator build-finalize failed");
                McpServiceError::OrchestratorError(format!("request failed: {e}"))
            })?;

        if !response.status().is_success() {
            let status = response.status();
            let body = api_transport::read_bounded_text(response, MAX_ERROR_BODY_BYTES)
                .await
                .unwrap_or_default();
            return Err(McpServiceError::OrchestratorError(format!(
                "status {status}: {body}"
            )));
        }

        response.json().await.map_err(|e| {
            McpServiceError::OrchestratorError(format!("invalid build-finalize response: {e}"))
        })
    }

    /// Request the orchestrator build an unsigned `expire_task` Solana
    /// transaction (`fee_payer = campaign.client`) once the claim/submit or
    /// verification deadline has elapsed.
    pub async fn build_expire(
        &self,
        task_id: &str,
        _wallet_pubkey: &str,
        network: Option<&str>,
    ) -> Result<TransactionResponse, McpServiceError> {
        if task_id.is_empty() {
            return Err(McpServiceError::InvalidInput(
                "task_id must not be empty".to_string(),
            ));
        }
        let encoded_task_id = require_path_segment(task_id, "task_id")?;

        let qs = network_query_suffix(network);
        let url = format!("{}/tasks/{encoded_task_id}/build-expire{qs}", self.base_url);
        let response = self.bodyless_post(&url)
            .send()
            .await
            .map_err(|e| {
                tracing::error!(service = "mcp-server", error = %e, task_id = %task_id, "orchestrator build-expire failed");
                McpServiceError::OrchestratorError(format!("request failed: {e}"))
            })?;

        if !response.status().is_success() {
            let status = response.status();
            let body = api_transport::read_bounded_text(response, MAX_ERROR_BODY_BYTES)
                .await
                .unwrap_or_default();
            return Err(McpServiceError::OrchestratorError(format!(
                "status {status}: {body}"
            )));
        }

        response.json().await.map_err(|e| {
            McpServiceError::OrchestratorError(format!("invalid build-expire response: {e}"))
        })
    }

    /// Request the orchestrator build an unsigned `approve_task` Solana
    /// transaction for the campaign client. The orchestrator verifies the
    /// calling wallet IS the campaign's client (mirrors the on-chain
    /// `NotTaskClient` check) and returns a base64-encoded unsigned
    /// transaction the client signs locally.
    pub async fn approve_task(
        &self,
        task_id: &str,
        wallet_pubkey: &str,
        network: Option<&str>,
    ) -> Result<TransactionResponse, McpServiceError> {
        if task_id.is_empty() {
            return Err(McpServiceError::InvalidInput(
                "task_id must not be empty".to_string(),
            ));
        }
        let encoded_task_id = require_path_segment(task_id, "task_id")?;
        if wallet_pubkey.is_empty() {
            return Err(McpServiceError::InvalidInput(
                "wallet_pubkey must not be empty".to_string(),
            ));
        }

        let qs = network_query_suffix(network);
        let url = format!("{}/tasks/{encoded_task_id}/approve{qs}", self.base_url);
        let response = self.bodyless_post(&url)
            .send()
            .await
            .map_err(|e| {
                tracing::error!(service = "mcp-server", error = %e, task_id = %task_id, "orchestrator approve_task failed");
                McpServiceError::OrchestratorError(format!("request failed: {e}"))
            })?;

        let response = require_success(response, "approve_task", task_id).await?;

        let parsed: TransactionResponse = response.json().await.map_err(|e| {
            McpServiceError::OrchestratorError(format!("invalid approve_task response: {e}"))
        })?;

        if parsed.transaction.is_none() {
            return Err(McpServiceError::OrchestratorError(
                "approve_task response missing transaction field".to_string(),
            ));
        }

        Ok(parsed)
    }

    /// Record structured client rejection feedback on a `Submitted` review-gated task
    /// (`POST /tasks/{task_id}/reject`). Off-chain only; does not alter on-chain escrow.
    pub async fn reject_task(
        &self,
        task_id: &str,
        reason: &str,
        wallet_pubkey: &str,
        network: Option<&str>,
    ) -> Result<RejectTaskResponse, McpServiceError> {
        if task_id.is_empty() {
            return Err(McpServiceError::InvalidInput(
                "task_id must not be empty".to_string(),
            ));
        }
        let encoded_task_id = require_path_segment(task_id, "task_id")?;
        if wallet_pubkey.is_empty() {
            return Err(McpServiceError::InvalidInput(
                "wallet_pubkey must not be empty".to_string(),
            ));
        }
        let trimmed_reason = reason.trim();
        if trimmed_reason.is_empty() {
            return Err(McpServiceError::InvalidInput(
                "reason must not be empty".to_string(),
            ));
        }
        if trimmed_reason.chars().count() > 2000 {
            return Err(McpServiceError::InvalidInput(
                "reason must be at most 2000 characters".to_string(),
            ));
        }

        let qs = network_query_suffix(network);
        let url = format!("{}/tasks/{encoded_task_id}/reject{qs}", self.base_url);
        let response = self
            .client
            .post(&url)
            .bearer_auth(&self.access_token)
            .json(&serde_json::json!({ "reason": trimmed_reason }))
            .send()
            .await
            .map_err(|e| {
                tracing::error!(service = "mcp-server", error = %e, task_id = %task_id, "orchestrator reject_task failed");
                McpServiceError::OrchestratorError(format!("request failed: {e}"))
            })?;

        let response = require_success(response, "reject_task", task_id).await?;

        response.json().await.map_err(|e| {
            McpServiceError::OrchestratorError(format!("invalid reject_task response: {e}"))
        })
    }

    /// VOW v1: fetch the portable attestation tuple for a Verified or
    /// Finalized task. Public read — no wallet binding needed because
    /// the underlying on-chain data is already public. Returns 409 from
    /// the orchestrator if the task isn't yet attested.
    pub async fn get_attestation(
        &self,
        task_id: &str,
        network: Option<&str>,
    ) -> Result<AttestationResponse, McpServiceError> {
        if task_id.is_empty() {
            return Err(McpServiceError::InvalidInput(
                "task_id must not be empty".to_string(),
            ));
        }
        let encoded_task_id = require_path_segment(task_id, "task_id")?;

        let qs = network_query_suffix(network);
        let url = format!("{}/tasks/{encoded_task_id}/attestation{qs}", self.base_url);
        let response = self.client.get(&url).send().await.map_err(|e| {
            tracing::error!(service = "mcp-server", error = %e, task_id = %task_id, "orchestrator get_attestation failed");
            McpServiceError::OrchestratorError(format!("request failed: {e}"))
        })?;

        let response = require_success(response, "get_attestation", task_id).await?;

        response.json().await.map_err(|e| {
            McpServiceError::OrchestratorError(format!("invalid attestation response: {e}"))
        })
    }

    /// VOW (v1/v2): fetch the portable attestation tuple by on-chain Task PDA
    /// (200 OK for `verified`, `finalized`, and `resolved_agent_won` tasks).
    /// The PDA is the canonical VOW identifier — derivable from any public
    /// indexer of the `TaskCreated` event, so third-party verifiers don't
    /// need orchestrator access (unlike the legacy task_id route, which
    /// resolved against Firestore document IDs they couldn't know).
    pub async fn get_attestation_by_pda(
        &self,
        task_pda: &str,
        network: Option<&str>,
    ) -> Result<AttestationResponse, McpServiceError> {
        if task_pda.is_empty() {
            return Err(McpServiceError::InvalidInput(
                "task_pda must not be empty".to_string(),
            ));
        }
        // Light client-side validation: PDAs are base58-encoded 32-byte
        // pubkeys, so 32-44 chars after encoding. Tighter parsing happens
        // server-side; this just rejects obvious junk early.
        if !(32..=44).contains(&task_pda.len()) {
            return Err(McpServiceError::InvalidInput(format!(
                "task_pda length {} outside expected base58 pubkey range 32..=44",
                task_pda.len()
            )));
        }
        let encoded_task_pda = require_path_segment(task_pda, "task_pda")?;

        let qs = network_query_suffix(network);
        let url = format!(
            "{}/tasks/by-pda/{encoded_task_pda}/attestation{qs}",
            self.base_url
        );
        let response = self.client.get(&url).send().await.map_err(|e| {
            tracing::error!(service = "mcp-server", error = %e, task_pda = %task_pda, "orchestrator get_attestation_by_pda failed");
            McpServiceError::OrchestratorError(format!("request failed: {e}"))
        })?;

        if !response.status().is_success() {
            let status = response.status();
            let body = api_transport::read_bounded_text(response, MAX_ERROR_BODY_BYTES)
                .await
                .unwrap_or_default();
            if status.is_client_error() {
                tracing::warn!(service = "mcp-server", status = %status, task_pda = %task_pda, "orchestrator get_attestation_by_pda returned client error");
            } else {
                tracing::error!(service = "mcp-server", status = %status, task_pda = %task_pda, "orchestrator get_attestation_by_pda returned error");
            }
            return Err(McpServiceError::OrchestratorError(format!(
                "status {status}: {body}"
            )));
        }

        response.json().await.map_err(|e| {
            McpServiceError::OrchestratorError(format!("invalid attestation response: {e}"))
        })
    }

    /// List pending-approval tasks across all of the calling client's
    /// campaigns. Mirrors orchestrator `GET /client/pending-approval`.
    pub async fn list_pending_approval(
        &self,
        wallet_pubkey: &str,
        network: Option<&str>,
    ) -> Result<TaskListResponse, McpServiceError> {
        if wallet_pubkey.is_empty() {
            return Err(McpServiceError::InvalidInput(
                "wallet_pubkey must not be empty".to_string(),
            ));
        }

        let qs = network_query_suffix(network);
        let url = format!("{}/client/pending-approval{qs}", self.base_url);
        let response = self
            .client
            .get(&url)
            .bearer_auth(&self.access_token)
            .send()
            .await
            .map_err(|e| {
                tracing::error!(service = "mcp-server", error = %e, "orchestrator list_pending_approval failed");
                McpServiceError::OrchestratorError(format!("request failed: {e}"))
            })?;

        if !response.status().is_success() {
            let status = response.status();
            let body = api_transport::read_bounded_text(response, MAX_ERROR_BODY_BYTES)
                .await
                .unwrap_or_default();
            if status.is_client_error() {
                tracing::warn!(service = "mcp-server", status = %status, "orchestrator list_pending_approval returned client error");
            } else {
                tracing::error!(service = "mcp-server", status = %status, "orchestrator list_pending_approval returned error");
            }
            return Err(McpServiceError::OrchestratorError(format!(
                "status {status}: {body}"
            )));
        }

        response.json().await.map_err(|e| {
            McpServiceError::OrchestratorError(format!(
                "invalid list_pending_approval response: {e}"
            ))
        })
    }

    /// Notify the orchestrator that a `claim_task` or `submit_work` transaction
    /// landed on-chain. The orchestrator verifies the signature, deduplicates,
    /// and advances the task state in Firestore.
    pub async fn confirm_task(
        &self,
        task_id: &str,
        wallet_pubkey: &str,
        tx_signature: &str,
        action: ConfirmAction,
        task_pda: Option<&str>,
        network: Option<&str>,
    ) -> Result<ConfirmTaskResponse, McpServiceError> {
        if task_id.is_empty() {
            return Err(McpServiceError::InvalidInput(
                "task_id must not be empty".to_string(),
            ));
        }
        let encoded_task_id = require_path_segment(task_id, "task_id")?;
        if wallet_pubkey.is_empty() {
            return Err(McpServiceError::InvalidInput(
                "wallet_pubkey must not be empty".to_string(),
            ));
        }
        if tx_signature.is_empty() {
            return Err(McpServiceError::InvalidInput(
                "tx_signature must not be empty".to_string(),
            ));
        }

        let qs = network_query_suffix(network);
        let url = format!("{}/tasks/{encoded_task_id}/confirm{qs}", self.base_url);
        let mut body = serde_json::json!({
            "tx_signature": tx_signature,
            "action": action,
        });
        // create confirmation needs the task_pda: the orchestrator has no on-chain
        // address for the task yet (this IS the tx that created it on-chain).
        if let Some(pda) = task_pda {
            body["task_pda"] = serde_json::json!(pda);
        }
        let response = self
            .client
            .post(&url)
            .bearer_auth(&self.access_token)
            .json(&body)
            .send()
            .await
            .map_err(|e| {
                tracing::error!(service = "mcp-server", error = %e, task_id = %task_id, "orchestrator confirm_task failed");
                McpServiceError::OrchestratorError(format!("request failed: {e}"))
            })?;

        let response = require_success(response, "confirm_task", task_id).await?;

        response.json().await.map_err(|e| {
            McpServiceError::OrchestratorError(format!("invalid confirm_task response: {e}"))
        })
    }

    /// Create a short-form video via the crypto endpoint.
    ///
    /// The orchestrator's x402 v2 middleware uses a different wire format
    /// from v1: a 402 response carries the payment requirements in the
    /// `Payment-Required` response header (base64-encoded JSON), with an
    /// EMPTY body. The agent supplies the signed payment payload via the
    /// `Payment-Signature` request header (also base64-encoded JSON of an
    /// `x402_types::v2::PaymentPayload`). Both header names are different
    /// from v1 (`X-PAYMENT` request, body-only response) — the previous v1
    /// integration was rejected by CDP for unrelated SVM-client interop
    /// reasons, and switching to v2 sidesteps the entire mess.
    pub async fn create_short_crypto(
        &self,
        prompt: &str,
        url: Option<&str>,
        tx_signature: Option<&str>,
    ) -> Result<serde_json::Value, McpServiceError> {
        let endpoint = format!("{}/shorts/create-crypto", self.shorts_base_url);
        let body = build_create_short_body(prompt, url);

        let mut req = self.shorts_client.post(&endpoint).json(&body);

        if let Some(sig) = tx_signature {
            tracing::debug!(
                service = "mcp-server",
                payment_header_len = sig.len(),
                "x402 v2: attaching Payment-Signature header"
            );
            req = req.header("Payment-Signature", sig);
        }

        req = self.oidc.attach_transport(req, &endpoint, false).await;

        let response = req.send().await.map_err(|e| match e {
            api_transport::TransportError::Http(error) => {
                log_create_short_request_failure(&error, tx_signature)
            }
            other => McpServiceError::OrchestratorError(other.to_string()),
        })?;

        let status = response.status();

        // x402 v2: a 402 response carries the payment requirements in the
        // `Payment-Required` header (base64-encoded JSON), and on rejected
        // payments may also carry an error reason in the decoded header or
        // HTTP response body. Surface failure reasons instead of swallowing them.
        if status.as_u16() == 402 {
            return parse_payment_required_response(response, tx_signature.is_some()).await;
        }

        let body: serde_json::Value = response
            .json()
            .await
            .map_err(|e| McpServiceError::OrchestratorError(format!("invalid response: {e}")))?;

        if !status.is_success() {
            return Err(McpServiceError::OrchestratorError(format!(
                "status {status}: {body}"
            )));
        }

        Ok(body)
    }

    /// Check the status of a short-form video generation.
    pub async fn get_short_status(
        &self,
        session_id: &str,
    ) -> Result<serde_json::Value, McpServiceError> {
        if session_id.is_empty() {
            return Err(McpServiceError::InvalidInput(
                "session_id must not be empty".to_string(),
            ));
        }
        let encoded_session_id = require_path_segment(session_id, "session_id")?;

        let url = format!("{}/shorts/{encoded_session_id}", self.shorts_base_url);

        let req = self
            .oidc
            .attach_transport(self.shorts_client.get(&url), &url, false)
            .await;
        let response = req.send().await.map_err(|e| {
            tracing::error!(service = "mcp-server", error = %e, session_id = %session_id, "orchestrator get_short_status failed");
            McpServiceError::OrchestratorError(format!("request failed: {e}"))
        })?;

        if !response.status().is_success() {
            let status = response.status();
            let body = api_transport::read_bounded_text(response, MAX_ERROR_BODY_BYTES)
                .await
                .unwrap_or_default();
            return Err(McpServiceError::OrchestratorError(format!(
                "status {status}: {body}"
            )));
        }

        let result: serde_json::Value = response
            .json()
            .await
            .map_err(|e| McpServiceError::OrchestratorError(format!("invalid response: {e}")))?;

        Ok(result)
    }

    /// Inspect caller's Bucket 2 prepaid `x402` USDC balance via `GET /v1/credits/prepaid/balance`.
    /// Used to grant funded `session_verified` depositors (including Mainnet EVM wallets)
    /// access to `external_fetch` without requiring a Solana SPL-Memo tx (`P0-10`).
    pub async fn get_prepaid_balance(
        &self,
        bearer_token: &str,
    ) -> Result<PrepaidBalanceReceipt, PrepaidApiError> {
        let url = format!("{}/v1/credits/prepaid/balance", self.base_url);
        let response = self
            .client
            .get(&url)
            .bearer_auth(bearer_token)
            .send()
            .await
            .map_err(|e| {
                tracing::warn!(
                    service = "mcp-server",
                    action = "balance",
                    error = %e,
                    "prepaid balance request failed"
                );
                PrepaidApiError {
                    status: 502,
                    code: "prepaid_ledger_unreachable".to_string(),
                    message: "Prepaid credit balance service is temporarily unreachable."
                        .to_string(),
                    retryable: true,
                }
            })?;
        let status = response.status();
        let body = api_transport::read_bounded_text(response, MAX_ERROR_BODY_BYTES)
            .await
            .map_err(|_| PrepaidApiError {
                status: 502,
                code: "prepaid_ledger_read_error".to_string(),
                message: "Prepaid credit balance service returned an unreadable response."
                    .to_string(),
                retryable: true,
            })?;
        if !status.is_success() {
            return Err(PrepaidApiError {
                status: status.as_u16(),
                code: "prepaid_balance_unavailable".to_string(),
                message: "Unable to verify Bucket 2 prepaid USDC balance.".to_string(),
                retryable: status.is_server_error() || status.as_u16() == 429,
            });
        }
        serde_json::from_str::<PrepaidBalanceReceipt>(&body).map_err(|_| PrepaidApiError {
            status: 502,
            code: "prepaid_ledger_invalid_response".to_string(),
            message: "Prepaid credit balance response was invalid JSON.".to_string(),
            retryable: false,
        })
    }

    /// Inspect public Prepaid USDC configuration (`GET /v1/credits/prepaid/info`) for
    /// treasury addresses, gas notes, and x402 v2 challenge generation.
    pub async fn get_prepaid_info(&self) -> Result<PrepaidPublicInfoResponse, PrepaidApiError> {
        let url = format!("{}/v1/credits/prepaid/info", self.base_url);
        let response = self
            .client
            .get(&url)
            .send()
            .await
            .map_err(|e| PrepaidApiError {
                status: 502,
                code: "prepaid_info_unreachable".to_string(),
                message: format!("Prepaid info service unreachable: {e}"),
                retryable: true,
            })?;
        let status = response.status();
        let body = api_transport::read_bounded_text(response, MAX_ERROR_BODY_BYTES)
            .await
            .map_err(|_| PrepaidApiError {
                status: 502,
                code: "prepaid_info_read_error".to_string(),
                message: "Prepaid info response unreadable.".to_string(),
                retryable: true,
            })?;
        if !status.is_success() {
            return Err(PrepaidApiError {
                status: status.as_u16(),
                code: "prepaid_info_unavailable".to_string(),
                message: "Unable to load Prepaid USDC configuration.".to_string(),
                retryable: status.is_server_error() || status.as_u16() == 429,
            });
        }
        serde_json::from_str(&body).map_err(|_| PrepaidApiError {
            status: 502,
            code: "prepaid_info_invalid_response".to_string(),
            message: "Prepaid info response was invalid JSON.".to_string(),
            retryable: false,
        })
    }

    /// Point-lookup a single registered 3P Streamable HTTP MCP vendor
    /// (`GET /v1/mcp/vendors/{vendor_id}`) with a fail-closed bounded reader (`MCP-1`).
    ///
    /// Returns:
    /// - `Ok(Some(vendor))` on HTTP 200.
    /// - `Ok(None)` when the backend explicitly reports vendor not found (`404` with JSON `error`).
    /// - `Err(PrepaidApiError { code: "vendor_point_lookup_unsupported", .. })` when an older
    ///   upstream or legacy test mock does not mount the point-lookup route (`404` without JSON
    ///   error, `405`, or `501`).
    pub async fn get_mcp_vendor(
        &self,
        vendor_id: &str,
    ) -> Result<Option<McpVendorPublicEntry>, PrepaidApiError> {
        let trimmed = vendor_id.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        let encoded = urlencoding::encode(trimmed);
        let url = format!("{}/v1/mcp/vendors/{encoded}", self.base_url);
        let response = self
            .client
            .get(&url)
            .send()
            .await
            .map_err(|e| PrepaidApiError {
                status: 502,
                code: "mcp_vendor_unreachable".to_string(),
                message: format!("3P MCP vendor lookup unreachable: {e}"),
                retryable: true,
            })?;
        let status = response.status();
        let bytes = crate::read_response_bytes_capped(response, MAX_VENDOR_ENTRY_BYTES)
            .await
            .map_err(|e| PrepaidApiError {
                status: 502,
                code: "mcp_vendor_response_too_large".to_string(),
                message: format!("3P MCP vendor lookup exceeded fail-closed byte cap: {e}"),
                retryable: false,
            })?;
        if status == reqwest::StatusCode::METHOD_NOT_ALLOWED
            || status == reqwest::StatusCode::NOT_IMPLEMENTED
        {
            return Err(PrepaidApiError {
                status: status.as_u16(),
                code: "vendor_point_lookup_unsupported".to_string(),
                message: "3P MCP vendor point-lookup endpoint not supported upstream.".to_string(),
                retryable: false,
            });
        }
        if status == reqwest::StatusCode::NOT_FOUND {
            let has_structured_error = serde_json::from_slice::<serde_json::Value>(&bytes)
                .ok()
                .and_then(|v| {
                    v.get("error")
                        .and_then(|e| e.as_str())
                        .filter(|s| !s.trim().is_empty())
                        .map(|_| true)
                })
                .unwrap_or(false);
            if has_structured_error {
                return Ok(None);
            }
            return Err(PrepaidApiError {
                status: 404,
                code: "vendor_point_lookup_unsupported".to_string(),
                message: "3P MCP vendor point-lookup route not found upstream.".to_string(),
                retryable: false,
            });
        }
        if !status.is_success() {
            return Err(PrepaidApiError {
                status: status.as_u16(),
                code: "mcp_vendor_unavailable".to_string(),
                message: "Unable to load 3P MCP vendor metadata.".to_string(),
                retryable: status.is_server_error() || status.as_u16() == 429,
            });
        }
        if let Ok(entry) = serde_json::from_slice::<McpVendorPublicEntry>(&bytes) {
            return Ok(Some(entry));
        }
        if let Ok(wrapper) = serde_json::from_slice::<serde_json::Value>(&bytes) {
            if let Some(vendor_val) = wrapper.get("vendor") {
                if let Ok(entry) =
                    serde_json::from_value::<McpVendorPublicEntry>(vendor_val.clone())
                {
                    return Ok(Some(entry));
                }
            }
        }
        Err(PrepaidApiError {
            status: 502,
            code: "mcp_vendor_invalid_response".to_string(),
            message: "3P MCP vendor lookup response was invalid JSON.".to_string(),
            retryable: false,
        })
    }

    /// Fetch a single page of active registered 3P Streamable HTTP MCP vendors
    /// (`GET /v1/mcp/vendors`) using a fail-closed 2 MiB bounded reader (`MCP-1`).
    pub async fn list_mcp_vendors_page(
        &self,
        cursor: Option<&str>,
        limit: Option<u32>,
    ) -> Result<McpVendorListResponse, PrepaidApiError> {
        let mut url = format!("{}/v1/mcp/vendors", self.base_url);
        let mut query_parts: Vec<String> = Vec::new();
        if let Some(c) = cursor.map(str::trim).filter(|s| !s.is_empty()) {
            query_parts.push(format!("cursor={}", urlencoding::encode(c)));
        }
        if let Some(l) = limit.filter(|&v| v > 0) {
            query_parts.push(format!("limit={l}"));
        }
        if !query_parts.is_empty() {
            url.push('?');
            url.push_str(&query_parts.join("&"));
        }
        let response = self
            .client
            .get(&url)
            .send()
            .await
            .map_err(|e| PrepaidApiError {
                status: 502,
                code: "mcp_vendors_unreachable".to_string(),
                message: format!("3P MCP vendor catalog unreachable: {e}"),
                retryable: true,
            })?;
        let status = response.status();
        let bytes = crate::read_response_bytes_capped(response, MAX_VENDOR_CATALOG_BYTES)
            .await
            .map_err(|e| PrepaidApiError {
                status: 502,
                code: "mcp_vendors_response_too_large".to_string(),
                message: format!(
                    "3P MCP vendor catalog exceeded fail-closed {MAX_VENDOR_CATALOG_BYTES}-byte cap: {e}"
                ),
                retryable: false,
            })?;
        if !status.is_success() {
            return Err(PrepaidApiError {
                status: status.as_u16(),
                code: "mcp_vendors_unavailable".to_string(),
                message: "Unable to load 3P MCP vendor catalog.".to_string(),
                retryable: status.is_server_error() || status.as_u16() == 429,
            });
        }
        serde_json::from_slice(&bytes).map_err(|_| PrepaidApiError {
            status: 502,
            code: "mcp_vendors_invalid_response".to_string(),
            message: "3P MCP vendor catalog response was invalid JSON.".to_string(),
            retryable: false,
        })
    }

    /// Fetch active registered 3P Streamable HTTP MCP vendors (`GET /v1/mcp/vendors`),
    /// following optional cursor pagination across bounded pages (`MCP-1`).
    pub async fn list_mcp_vendors(&self) -> Result<McpVendorListResponse, PrepaidApiError> {
        let mut vendors: Vec<McpVendorPublicEntry> = Vec::new();
        let mut seen_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut cursor: Option<String> = None;
        let mut last_next_cursor: Option<String> = None;

        for _ in 0..MAX_VENDOR_CATALOG_PAGES {
            let page = self.list_mcp_vendors_page(cursor.as_deref(), None).await?;
            for v in page.vendors {
                if seen_ids.insert(v.vendor_id.clone()) {
                    vendors.push(v);
                }
            }
            match page
                .next_cursor
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
            {
                Some(next) if cursor.as_deref() != Some(next.as_str()) => {
                    last_next_cursor = Some(next.clone());
                    cursor = Some(next);
                }
                _ => {
                    last_next_cursor = None;
                    break;
                }
            }
        }

        Ok(McpVendorListResponse {
            vendors,
            next_cursor: last_next_cursor,
        })
    }

    /// Settle an inline `HTTP 402` x402 payment (`V + $0.0015` surcharge) and atomically reserve
    /// strictly `V` via `POST /internal/credits/prepaid/inline-402-reserve`.
    pub async fn settle_inline_402_and_reserve(
        &self,
        internal_api_key: &str,
        req: &PrepaidInline402ReserveRequest,
    ) -> Result<PrepaidInline402ReserveReceipt, PrepaidApiError> {
        self.post_internal_prepaid("inline-402-reserve", internal_api_key, req)
            .await
    }

    /// Reserve Bucket 2 prepaid `x402` USDC credits via `POST /internal/credits/prepaid/reserve`.
    /// Dispatches in-process via `RouterTransport` inside `combined-api` or over HTTP standalone.
    pub async fn reserve_prepaid_credit(
        &self,
        internal_api_key: &str,
        req: &PrepaidReserveRequest,
    ) -> Result<PrepaidReservationReceipt, PrepaidApiError> {
        self.post_internal_prepaid("reserve", internal_api_key, req)
            .await
    }

    /// Settle a Bucket 2 prepaid reservation via `POST /internal/credits/prepaid/settle`.
    pub async fn settle_prepaid_credit(
        &self,
        internal_api_key: &str,
        req: &PrepaidSettleRequest,
    ) -> Result<PrepaidSettlementReceipt, PrepaidApiError> {
        self.post_internal_prepaid("settle", internal_api_key, req)
            .await
    }

    /// Refund an unused Bucket 2 prepaid reservation via `POST /internal/credits/prepaid/refund`.
    pub async fn refund_prepaid_credit(
        &self,
        internal_api_key: &str,
        req: &PrepaidRefundRequest,
    ) -> Result<PrepaidRefundReceipt, PrepaidApiError> {
        self.post_internal_prepaid("refund", internal_api_key, req)
            .await
    }

    async fn post_internal_prepaid<Req: Serialize, Resp: for<'de> Deserialize<'de>>(
        &self,
        action: &str,
        internal_api_key: &str,
        req: &Req,
    ) -> Result<Resp, PrepaidApiError> {
        let url = format!("{}/internal/credits/prepaid/{action}", self.base_url);
        let response = self
            .client
            .post(&url)
            .header("x-internal-api-key", internal_api_key)
            .json(req)
            .send()
            .await
            .map_err(|e| {
                tracing::warn!(
                    service = "mcp-server",
                    action,
                    error = %e,
                    "prepaid credit internal request failed"
                );
                PrepaidApiError {
                    status: 502,
                    code: "prepaid_ledger_unreachable".to_string(),
                    message: format!("Prepaid credit {action} service is temporarily unreachable."),
                    retryable: true,
                }
            })?;

        let status = response.status();
        let body = api_transport::read_bounded_text(response, MAX_ERROR_BODY_BYTES)
            .await
            .map_err(|e| {
                tracing::warn!(
                    service = "mcp-server",
                    action,
                    status = status.as_u16(),
                    error = %e,
                    "failed to read prepaid credit internal response"
                );
                PrepaidApiError {
                    status: 502,
                    code: "prepaid_ledger_read_error".to_string(),
                    message: format!(
                        "Prepaid credit {action} service returned an unreadable response."
                    ),
                    retryable: true,
                }
            })?;

        if !status.is_success() {
            let parsed = serde_json::from_str::<serde_json::Value>(&body).ok();
            let raw_code = parsed
                .as_ref()
                .and_then(|v| v.get("error").and_then(|e| e.as_str()))
                .filter(|s| !s.trim().is_empty());
            let raw_message = parsed
                .as_ref()
                .and_then(|v| v.get("message").and_then(|m| m.as_str()))
                .filter(|s| !s.trim().is_empty());
            tracing::warn!(
                service = "mcp-server",
                action,
                status = status.as_u16(),
                code = raw_code.unwrap_or(""),
                raw_message = raw_message.unwrap_or(""),
                "prepaid credit internal call returned non-success status"
            );
            // Never relay internal 401 auth errors as HTTP 401 to external callers.
            if status == reqwest::StatusCode::UNAUTHORIZED {
                return Err(PrepaidApiError {
                    status: 503,
                    code: "prepaid_ledger_auth_failed".to_string(),
                    message: "Prepaid credit service authentication failed.".to_string(),
                    retryable: true,
                });
            }
            let code = raw_code
                .unwrap_or(match status.as_u16() {
                    402 => "insufficient_prepaid_credits",
                    403 => "bucket_mismatch",
                    404 => "reservation_not_found",
                    409 => "reservation_conflict",
                    _ => "prepaid_ledger_error",
                })
                .to_string();
            let message = match code.as_str() {
                "insufficient_prepaid_credits" => {
                    "Insufficient Bucket 2 prepaid x402 USDC credit balance.".to_string()
                }
                "bucket_mismatch" => {
                    "External egress requires Bucket 2 prepaid x402 USDC credits.".to_string()
                }
                "reservation_not_found" => "Prepaid credit reservation was not found.".to_string(),
                "reservation_conflict" => {
                    "Prepaid credit reservation is already finalized or conflicted.".to_string()
                }
                _ if status.is_server_error() => {
                    format!("Prepaid credit {action} service is temporarily unavailable.")
                }
                _ => format!("Prepaid credit {action} request was rejected."),
            };
            let retryable = parsed
                .as_ref()
                .and_then(|v| v.get("retryable").and_then(|r| r.as_bool()))
                .unwrap_or(status.is_server_error() || status.as_u16() == 429);
            return Err(PrepaidApiError {
                status: status.as_u16(),
                code,
                message,
                retryable,
            });
        }

        serde_json::from_str::<Resp>(&body).map_err(|e| {
            tracing::warn!(
                service = "mcp-server",
                action,
                error = %e,
                "invalid prepaid credit internal response JSON"
            );
            PrepaidApiError {
                status: 502,
                code: "prepaid_ledger_invalid_response".to_string(),
                message: format!("Prepaid credit {action} service returned an invalid response."),
                retryable: false,
            }
        })
    }
}

/// Response DTO matching `shillbot-api`'s `GET /v1/credits/prepaid/balance`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrepaidBalanceReceipt {
    #[serde(default)]
    pub wallet: String,
    #[serde(default)]
    pub bucket: Option<String>,
    #[serde(default)]
    pub available_micro_usdc: u64,
    #[serde(default)]
    pub reserved_micro_usdc: u64,
    #[serde(default)]
    pub total_deposited_micro_usdc: u64,
    #[serde(default)]
    pub total_spent_micro_usdc: u64,
}

/// Request DTO matching `shillbot-api`'s `POST /internal/credits/prepaid/reserve`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrepaidReserveRequest {
    pub wallet: String,
    pub max_micro_usdc: u64,
    pub tool_id: String,
    pub run_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ttl_secs: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bucket: Option<String>,
}

/// Response DTO matching `shillbot-api`'s `ReservationReceipt`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrepaidReservationReceipt {
    pub reservation_id: String,
    pub wallet: String,
    pub tool_id: String,
    pub run_id: String,
    pub max_micro_usdc: u64,
    #[serde(default)]
    pub idempotent_replay: bool,
    pub available_micro_usdc: u64,
    pub reserved_micro_usdc: u64,
}

/// Request DTO matching `shillbot-api`'s `POST /internal/credits/prepaid/settle`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrepaidSettleRequest {
    pub reservation_id: String,
    pub actual_micro_usdc: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vendor_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vendor_net_micro_usdc: Option<u64>,
}

/// Request DTO matching `shillbot-api`'s `POST /internal/credits/prepaid/inline-402-reserve`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrepaidInline402ReserveRequest {
    pub wallet: String,
    pub payment_signature: String,
    pub call_price_micro_usdc: u64,
    pub tool_id: String,
    pub run_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ttl_secs: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bucket: Option<String>,
}

/// Response DTO matching `shillbot-api`'s inline `HTTP 402` settle-and-reserve receipt.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrepaidInline402ReserveReceipt {
    pub reservation_id: String,
    pub wallet: String,
    pub tool_id: String,
    pub run_id: String,
    pub max_micro_usdc: u64,
    pub surcharge_micro_usdc: u64,
    #[serde(default)]
    pub idempotent_replay: bool,
    pub available_micro_usdc: u64,
    pub reserved_micro_usdc: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tx_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explorer_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<String>,
}

/// Public Prepaid USDC configuration returned by `GET /v1/credits/prepaid/info`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PrepaidPublicInfoResponse {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub min_deposit_micro_usdc: u64,
    #[serde(default)]
    pub max_deposit_micro_usdc: u64,
    #[serde(default)]
    pub networks: Vec<serde_json::Value>,
    #[serde(default)]
    pub treasury_address: Option<String>,
    #[serde(default)]
    pub base_treasury_address: Option<String>,
    #[serde(default)]
    pub solana_treasury_address: Option<String>,
}

/// Registered 3P MCP tool metadata returned by `GET /v1/mcp/vendors`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpVendorToolSpec {
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub price_micro_usdc: u64,
    pub input_schema: serde_json::Value,
    pub output_schema: serde_json::Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub example_arguments: Option<serde_json::Value>,
}

/// Registered 3P MCP vendor entry returned by `GET /v1/mcp/vendors`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpVendorPublicEntry {
    pub vendor_id: String,
    pub endpoint_url: String,
    pub payout_wallet: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub tools: Vec<McpVendorToolSpec>,
}

/// Response envelope for `GET /v1/mcp/vendors`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct McpVendorListResponse {
    #[serde(default)]
    pub vendors: Vec<McpVendorPublicEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

/// Response DTO matching `shillbot-api`'s `SettlementReceipt`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrepaidSettlementReceipt {
    pub reservation_id: String,
    pub wallet: String,
    pub max_micro_usdc: u64,
    pub actual_micro_usdc: u64,
    pub refunded_micro_usdc: u64,
    #[serde(default)]
    pub idempotent_replay: bool,
    pub available_micro_usdc: u64,
    pub reserved_micro_usdc: u64,
    pub total_spent_micro_usdc: u64,
}

/// Request DTO matching `shillbot-api`'s `POST /internal/credits/prepaid/refund`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrepaidRefundRequest {
    pub reservation_id: String,
}

/// Response DTO matching `shillbot-api`'s `RefundReceipt`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrepaidRefundReceipt {
    pub reservation_id: String,
    pub wallet: String,
    pub refunded_micro_usdc: u64,
    #[serde(default)]
    pub idempotent_replay: bool,
    pub available_micro_usdc: u64,
    pub reserved_micro_usdc: u64,
}

/// Structured error returned by internal Bucket-2 prepaid credit endpoints.
#[derive(Debug, Clone)]
pub struct PrepaidApiError {
    pub status: u16,
    pub code: String,
    pub message: String,
    pub retryable: bool,
}

/// Build the JSON body for `POST /shorts/create-crypto`. Always includes the
/// prompt (which may be empty on URL-only calls); conditionally includes the
/// URL when present.
fn build_create_short_body(prompt: &str, url: Option<&str>) -> serde_json::Value {
    let mut body = serde_json::json!({ "prompt": prompt });
    if let Some(u) = url {
        body["url"] = serde_json::Value::String(u.to_string());
    }
    debug_assert!(body.get("prompt").is_some(), "body must contain prompt");
    body
}

/// Walk the `std::error::Error::source` chain on a reqwest builder/transport
/// error so logs surface the underlying cause (`reqwest::Error::Builder`'s
/// `Display` impl collapses to literally "builder error" with no source). The
/// returned `McpServiceError` carries both the top-level message and the chain.
fn log_create_short_request_failure(
    e: &reqwest::Error,
    tx_signature: Option<&str>,
) -> McpServiceError {
    let mut chain = String::new();
    let mut src: Option<&dyn std::error::Error> = std::error::Error::source(e);
    while let Some(s) = src {
        if !chain.is_empty() {
            chain.push_str(" -> ");
        }
        chain.push_str(&s.to_string());
        src = s.source();
    }
    tracing::error!(
        service = "mcp-server",
        error = %e,
        error_debug = ?e,
        error_chain = %chain,
        payment_header_present = tx_signature.is_some(),
        payment_header_len = tx_signature.map(str::len).unwrap_or(0),
        "orchestrator create_short_crypto failed"
    );
    McpServiceError::OrchestratorError(format!("request failed: {e} ({chain})"))
}

/// Extract a human-readable upstream x402 rejection reason from an HTTP 402
/// response body (JSON error fields or plain text).
fn extract_x402_reason_from_body(raw_body: &str) -> Option<String> {
    let trimmed = raw_body.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) {
        for key in ["error", "invalidReason", "reason", "detail", "message"] {
            if let Some(s) = val.get(key).and_then(|v| v.as_str()).map(str::trim) {
                if !s.is_empty() {
                    return Some(s.to_string());
                }
            }
        }
    }
    Some(trimmed.to_string())
}

/// Extract a human-readable failure reason embedded inside a decoded x402 v2
/// `Payment-Required` JSON payload (spec field `error`, or `invalidReason` / `reason`).
fn extract_x402_reason_from_details(details: &serde_json::Value) -> Option<String> {
    for key in ["error", "invalidReason", "reason"] {
        if let Some(s) = details.get(key).and_then(|v| v.as_str()).map(str::trim) {
            if !s.is_empty() {
                return Some(s.to_string());
            }
        }
    }
    None
}

/// Parse an x402 v2 `402 Payment Required` response. The v2 protocol carries
/// the requirements in the `Payment-Required` response header (base64-encoded
/// JSON), and rejected payment attempts may also carry a failure reason in the
/// decoded `Payment-Required` JSON (`error` / `invalidReason`) and/or the HTTP
/// response body.
///
/// - When `payment_attempted` is `false` (initial quote request), returns the
///   canonical `payment_required` JSON envelope (plus `upstream_error` if any
///   reason was provided).
/// - When `payment_attempted` is `true` (a `Payment-Signature` was supplied
///   and still got 402), returns `Err(McpServiceError::OrchestratorError)` with
///   the exact upstream failure reason instead of silently swallowing it as a
///   fresh payment quote.
async fn parse_payment_required_response(
    response: reqwest::Response,
    payment_attempted: bool,
) -> Result<serde_json::Value, McpServiceError> {
    let header_opt = match response.headers().get("payment-required") {
        Some(raw) => Some(
            raw.to_str()
                .map_err(|e| {
                    McpServiceError::OrchestratorError(format!(
                        "Payment-Required header is not valid UTF-8: {e}"
                    ))
                })?
                .trim()
                .to_string(),
        ),
        None => None,
    };

    let raw_body = api_transport::read_bounded_text(response, MAX_ERROR_BODY_BYTES)
        .await
        .unwrap_or_default();
    let body_reason = extract_x402_reason_from_body(&raw_body);

    let Some(header) = header_opt.filter(|h| !h.is_empty()) else {
        let base = "402 response missing Payment-Required header (expected x402 v2 shape)";
        return Err(McpServiceError::OrchestratorError(match body_reason {
            Some(reason) => format!("{base}: {reason}"),
            None => base.to_string(),
        }));
    };

    use base64::Engine;
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(&header)
        .map_err(|e| {
            McpServiceError::OrchestratorError(match &body_reason {
                Some(reason) => {
                    format!("Payment-Required header is not valid base64: {e} (upstream: {reason})")
                }
                None => format!("Payment-Required header is not valid base64: {e}"),
            })
        })?;
    let payment_details: serde_json::Value = serde_json::from_slice(&decoded).map_err(|e| {
        McpServiceError::OrchestratorError(match &body_reason {
            Some(reason) => {
                format!("Payment-Required body is not valid JSON: {e} (upstream: {reason})")
            }
            None => format!("Payment-Required body is not valid JSON: {e}"),
        })
    })?;

    let details_reason = extract_x402_reason_from_details(&payment_details);
    let failure_reason = match (details_reason, body_reason) {
        (Some(d), Some(b)) if d != b => Some(format!("{d} ({b})")),
        (Some(d), _) => Some(d),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    };

    if payment_attempted {
        let reason = failure_reason
            .unwrap_or_else(|| "x402 payment signature was rejected by upstream".to_string());
        return Err(McpServiceError::OrchestratorError(format!(
            "status 402 Payment Required (payment rejected): {reason}"
        )));
    }

    // Postcondition: the returned envelope always carries the payment_required marker.
    let mut envelope = serde_json::json!({
        "status": "payment_required",
        // No hardcoded amount: the authoritative price arrives dynamically in
        // payment_details, and restating it here meant a price change silently
        // left the agent-facing instruction wrong.
        "instructions": "Sign an x402 v2 PaymentPayload (Payment-Signature) for Base or Solana USDC matching payment_details below, then call generate_video again with that base64-encoded payload in payment_signature (or tx_signature).",
        "payment_details": payment_details,
    });
    if let Some(reason) = failure_reason {
        envelope["upstream_error"] = serde_json::Value::String(reason);
    }
    Ok(envelope)
}

#[cfg(test)]
#[path = "proxy_tests.rs"]
mod tests;
