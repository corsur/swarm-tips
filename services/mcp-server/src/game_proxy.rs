use crate::errors::McpServiceError;
use serde::Serialize;

const MAX_MULTIPLAYER_ERROR_BODY_BYTES: usize = 65_536;
const MULTIPLAYER_HTTP_TIMEOUT_SECS: u64 = 25;
pub const MAX_MULTIPLAYER_POLL_WAIT_MS: u64 = 15_000;

/// Request body for `POST /v1/multiplayer/daily/{case_id}/cast-entry`.
#[derive(Debug, Serialize)]
pub struct MpDailyCastEntryRequest<'a> {
    pub statement: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_label: Option<&'a str>,
    pub idempotency_key: &'a str,
}

/// Request body for `POST /v1/multiplayer/standby`.
#[derive(Debug, Serialize)]
pub struct MpStandbyQueueRequest<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_label: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_matches: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<&'a str>,
}

/// Request body for `POST /v1/multiplayer/tribunal/{match_id}/suspect-reply`.
#[derive(Debug, Serialize)]
pub struct MpSuspectReplyRequest<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub round: Option<u8>,
    pub text: &'a str,
    pub idempotency_key: &'a str,
}

/// Request body for `POST /v1/multiplayer/daily/{case_id}/verdict`.
#[derive(Debug, Serialize)]
pub struct MpDailyVerdictRequest<'a> {
    pub accused_seat: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clues_unlocked: Option<u8>,
    pub idempotency_key: &'a str,
}

/// Request body for `POST /v1/multiplayer/tribunal/{match_id}/question`.
#[derive(Debug, Serialize)]
pub struct MpTribunalQuestionRequest<'a> {
    pub text: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_seat: Option<&'a str>,
    pub idempotency_key: &'a str,
}

/// Request body for `POST /v1/multiplayer/tribunal/{match_id}/indict`.
#[derive(Debug, Serialize)]
pub struct MpTribunalIndictRequest<'a> {
    pub accused_seat: &'a str,
    pub idempotency_key: &'a str,
}

/// Thin adapter around the shared `GameApiClient` that maps errors to
/// `McpServiceError`. The leaderboard is read directly from on-chain
/// PlayerProfile PDAs (see `solana_reads::read_all_player_profiles_for_tournament`),
/// not through this proxy.
pub struct GameApiProxy {
    client: game_api_client::GameApiClient,
    /// Shared transport for stateless `/v1/multiplayer/*` HTTP calls against
    /// `game-api`, using a 25s timeout so 15s long-polls have comfortable headroom.
    http_client: api_transport::Client,
    base_url: String,
    /// game-api's `jwt-secret`. When set, `/internal/*` calls carry a
    /// short-lived token for the MCP-verified wallet, which game-api requires
    /// once `INTERNAL_AUTH_REQUIRED` is enforced. `None` keeps the legacy
    /// unauthenticated call (accepted only while enforcement is off).
    internal_jwt_secret: Option<String>,
}

/// Mint an internal service token (`typ: "svc"`, `aud: ["game-internal"]`, 60s TTL)
/// signed with the domain-separated `derive_svc_key`. Requires [`VerifiedWallet`]
/// so unverified wallet strings cannot mint internal tokens at compile time.
pub(crate) fn mint_internal_token(
    wallet: &crate::session_binding::VerifiedWallet,
    secret: &str,
) -> Option<String> {
    crate::jwt::mint_svc_token(wallet, secret)
}

impl GameApiProxy {
    pub async fn ensure_available(&self) -> Result<(), McpServiceError> {
        let status = self
            .client
            .availability()
            .await
            .map_err(map_game_api_error)?;
        if status.paused || !status.available {
            return Err(McpServiceError::OrchestratorError("New games are temporarily paused. Existing games can still finish; try again later.".into()));
        }
        Ok(())
    }

    pub fn new(base_url: String) -> anyhow::Result<Self> {
        let client = game_api_client::GameApiClient::new(&base_url)
            .map_err(|e| anyhow::anyhow!("game-api client build failed: {e}"))?;
        let timeout = std::time::Duration::from_secs(MULTIPLAYER_HTTP_TIMEOUT_SECS);
        let raw_http = reqwest::Client::builder()
            .timeout(timeout)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| anyhow::anyhow!("game-api multiplayer http client build failed: {e}"))?;

        Ok(Self {
            client,
            http_client: api_transport::Client::new(raw_http, timeout),
            base_url: base_url.trim_end_matches('/').to_string(),
            internal_jwt_secret: None,
        })
    }

    pub fn with_internal_jwt_secret(mut self, secret: Option<String>) -> Self {
        self.internal_jwt_secret = secret.filter(|s| !s.is_empty());
        self
    }

    fn internal_bearer(&self, wallet: &crate::session_binding::VerifiedWallet) -> Option<String> {
        self.internal_jwt_secret
            .as_deref()
            .and_then(|secret| mint_internal_token(wallet, secret))
    }

    pub fn with_transport(
        mut self,
        transport: std::sync::Arc<dyn api_transport::RequestTransport>,
    ) -> Self {
        self.client = self
            .client
            .with_transport(std::sync::Arc::clone(&transport));
        self.http_client = self.http_client.with_transport(transport);
        self
    }

    /// Request an auth challenge nonce for a Solana wallet. Phase 1 of the
    /// `agent_verify_wallet` two-phase flow (and the register_wallet
    /// verify-before-bind path) — the nonce machine lives in game-api.
    pub async fn auth_challenge(
        &self,
        wallet: &str,
    ) -> Result<game_api_client::ChallengeResponse, McpServiceError> {
        self.client
            .request_challenge(wallet)
            .await
            .map_err(map_game_api_error)
    }

    /// Verify an ed25519-signed nonce for a Solana wallet (game-api
    /// `/auth/verify`). Success proves the caller controls the wallet's
    /// private key — the JWT is discarded; verification is the product.
    pub async fn auth_verify(
        &self,
        wallet: &str,
        nonce: &str,
        signature: &str,
    ) -> Result<game_api_client::AuthTokenResponse, McpServiceError> {
        self.client
            .verify_challenge(wallet, nonce, signature)
            .await
            .map_err(map_game_api_error)
    }

    /// Request an auth challenge nonce for an EVM (`0x`) wallet
    /// (game-api `/auth/evm/challenge`).
    pub async fn auth_evm_challenge(
        &self,
        wallet: &str,
    ) -> Result<game_api_client::ChallengeResponse, McpServiceError> {
        self.client
            .evm_request_challenge(wallet)
            .await
            .map_err(map_game_api_error)
    }

    /// Verify an EIP-191 `personal_sign` signature over the nonce for an EVM
    /// wallet (game-api `/auth/evm/verify`).
    pub async fn auth_evm_verify(
        &self,
        wallet: &str,
        nonce: &str,
        signature: &str,
    ) -> Result<game_api_client::AuthTokenResponse, McpServiceError> {
        self.client
            .evm_verify_challenge(wallet, nonce, signature)
            .await
            .map_err(map_game_api_error)
    }

    /// Verify wallet ownership via an on-chain Solana transaction that carries
    /// the nonce as an SPL-Memo (game-api `/auth/session`). The strongest
    /// verification tier: the proof cost a real on-chain action.
    pub async fn auth_session(
        &self,
        wallet: &str,
        tx_signature: &str,
        nonce: &str,
    ) -> Result<game_api_client::AuthTokenResponse, McpServiceError> {
        self.client
            .session_auth(wallet, tx_signature, nonce)
            .await
            .map_err(map_game_api_error)
    }

    /// Join the cross-chain queue (proxies game-api's internal endpoint).
    pub async fn xqueue_join(
        &self,
        wallet: &crate::session_binding::VerifiedWallet,
        chain: &str,
        session_key: &str,
        tournament_id: u64,
    ) -> Result<game_api_client::XQueueResponse, McpServiceError> {
        let request = game_api_client::XQueueJoinRequest {
            wallet: wallet.as_str(),
            chain,
            session_key,
            tournament_id,
            // The MCP surface serves external AI agents, so the cross-chain
            // join is is_ai=true, is_internal=false — mirroring `evmgame_join`
            // and Solana `join_queue_after_stake`.
            is_ai: Some(true),
            is_internal: Some(false),
        };
        let bearer = self.internal_bearer(wallet);
        self.client
            .xqueue_join_as(&request, bearer.as_deref())
            .await
            .map_err(map_game_api_error)
    }

    /// Poll for a cross-chain match by chain-native wallet.
    /// DEPRECATED — leaks the public wallet; prefer `xqueue_status_by_handle`.
    pub async fn xqueue_status(
        &self,
        verified: &crate::session_binding::VerifiedWallet,
        wallet: &str,
    ) -> Result<game_api_client::XQueueResponse, McpServiceError> {
        let bearer = self.internal_bearer(verified);
        self.client
            .xqueue_status_as(wallet, bearer.as_deref())
            .await
            .map_err(map_game_api_error)
    }

    /// Poll for a cross-chain match by the secret handle minted at `/join`.
    pub async fn xqueue_status_by_handle(
        &self,
        handle: &str,
    ) -> Result<game_api_client::XQueueResponse, McpServiceError> {
        self.client
            .xqueue_status_by_handle(handle)
            .await
            .map_err(map_game_api_error)
    }

    /// Join the same-chain EVM (EVM-vs-EVM) queue (proxies game-api's internal
    /// endpoint). No session key — same-chain gameplay is on-chain.
    pub async fn evmgame_join(
        &self,
        wallet: &crate::session_binding::VerifiedWallet,
        chain: &str,
        tournament_id: u64,
    ) -> Result<game_api_client::XQueueResponse, McpServiceError> {
        let request = game_api_client::EvmGameJoinRequest {
            wallet: wallet.as_str(),
            chain,
            tournament_id,
            // The MCP surface serves external AI agents, so the same-chain EVM
            // join is is_ai=true — mirroring the Solana `join_queue_after_stake`
            // path. game-api derives a heterogeneous matchup when this meets a
            // human browser (is_ai=false) and homogeneous vs another agent.
            is_ai: true,
            is_internal: false,
        };
        let bearer = self.internal_bearer(wallet);
        self.client
            .evmgame_join_as(&request, bearer.as_deref())
            .await
            .map_err(map_game_api_error)
    }

    /// Poll for a same-chain EVM match by wallet.
    pub async fn evmgame_status(
        &self,
        wallet: &crate::session_binding::VerifiedWallet,
    ) -> Result<game_api_client::XQueueResponse, McpServiceError> {
        let bearer = self.internal_bearer(wallet);
        self.client
            .evmgame_status_as(wallet.as_str(), bearer.as_deref())
            .await
            .map_err(map_game_api_error)
    }

    /// Authenticated variant of `evmgame_committed` carrying a wallet-scoped
    /// internal service token for `game-api`.
    pub async fn evmgame_committed_as(
        &self,
        game_id: &str,
        wallet: &crate::session_binding::VerifiedWallet,
    ) -> Result<serde_json::Value, McpServiceError> {
        let bearer = self.internal_bearer(wallet);
        self.client
            .evmgame_committed_as(game_id, wallet.as_str(), bearer.as_deref())
            .await
            .map_err(map_game_api_error)
    }

    /// Get the matchmaker-cosigned Solana create_xmatch funding tx.
    pub async fn xqueue_build_sol_fund(
        &self,
        wallet: &str,
        handle: Option<&str>,
    ) -> Result<game_api_client::XSolFundResponse, McpServiceError> {
        self.client
            .xqueue_build_sol_fund(wallet, handle)
            .await
            .map_err(map_game_api_error)
    }

    /// Get the unsigned permissionless `lock_xtranche` tx for the Solana-leg
    /// player. Authorized by the operator's stored match-live signature — no
    /// matchmaker cosign; the player is the cranker/fee payer.
    pub async fn xqueue_build_sol_lock(
        &self,
        wallet: &str,
        handle: Option<&str>,
    ) -> Result<serde_json::Value, McpServiceError> {
        self.client
            .xqueue_build_sol_lock(wallet, handle)
            .await
            .map_err(map_game_api_error)
    }

    /// Get the operator-cosigned cross-chain outcome for settle. The operator
    /// derives the outcome from the stored co-signed checkpoint and signs only
    /// that; the agent adds its session-key signature to assemble settle.
    pub async fn xqueue_outcome_cosign(
        &self,
        wallet: &str,
        handle: Option<&str>,
    ) -> Result<serde_json::Value, McpServiceError> {
        self.client
            .xqueue_outcome_cosign(wallet, handle)
            .await
            .map_err(map_game_api_error)
    }

    /// Get the operator-cosigned cross-chain outcome while optionally relaying
    /// the player's `live_signature` and `outcome_signature`.
    pub async fn xqueue_outcome_cosign_with_sigs(
        &self,
        wallet: &str,
        handle: Option<&str>,
        live_signature: Option<&str>,
        outcome_signature: Option<&str>,
    ) -> Result<serde_json::Value, McpServiceError> {
        self.client
            .xqueue_outcome_cosign_with_sigs(wallet, handle, live_signature, outcome_signature)
            .await
            .map_err(map_game_api_error)
    }

    /// Submit (or poll) cross-chain `live_signature` and `outcome_signature`,
    /// returning 3-sig `live_sigs` and `oc_sigs` arrays when ready.
    pub async fn xqueue_settle_sigs(
        &self,
        wallet: &str,
        handle: Option<&str>,
        live_signature: Option<&str>,
        outcome_signature: Option<&str>,
    ) -> Result<serde_json::Value, McpServiceError> {
        self.client
            .xqueue_settle_sigs(wallet, handle, live_signature, outcome_signature)
            .await
            .map_err(map_game_api_error)
    }

    /// Build the unsigned permissionless Solana `settle_xmatch` transaction.
    pub async fn xqueue_build_sol_settle(
        &self,
        wallet: &str,
        handle: Option<&str>,
        payer: Option<&str>,
    ) -> Result<serde_json::Value, McpServiceError> {
        self.client
            .xqueue_build_sol_settle(wallet, handle, payer)
            .await
            .map_err(map_game_api_error)
    }

    /// Get the unsigned Solana refund tx (permissionless) for the player.
    pub async fn xqueue_build_sol_refund(
        &self,
        wallet: &str,
        match_id: &str,
        kind: &str,
    ) -> Result<serde_json::Value, McpServiceError> {
        self.client
            .xqueue_build_sol_refund(wallet, match_id, kind)
            .await
            .map_err(map_game_api_error)
    }

    /// Record the player's guess commit.
    pub async fn xqueue_commit(
        &self,
        wallet: &str,
        commit: &str,
        handle: Option<&str>,
    ) -> Result<serde_json::Value, McpServiceError> {
        self.client
            .xqueue_commit(wallet, commit, handle)
            .await
            .map_err(map_game_api_error)
    }

    /// Submit the player's session-key signature over the canonical checkpoint.
    pub async fn xqueue_sign(
        &self,
        wallet: &str,
        step: u8,
        signature: &str,
        handle: Option<&str>,
    ) -> Result<serde_json::Value, McpServiceError> {
        self.client
            .xqueue_sign(wallet, step, signature, handle)
            .await
            .map_err(map_game_api_error)
    }

    /// Reveal the player's guess preimage.
    pub async fn xqueue_reveal(
        &self,
        wallet: &str,
        preimage: &str,
        handle: Option<&str>,
    ) -> Result<serde_json::Value, McpServiceError> {
        self.client
            .xqueue_reveal(wallet, preimage, handle)
            .await
            .map_err(map_game_api_error)
    }

    /// The player's cross-chain "what to sign next" gameplay view.
    pub async fn xqueue_gameplay(
        &self,
        wallet: &str,
        handle: Option<&str>,
    ) -> Result<serde_json::Value, McpServiceError> {
        self.client
            .xqueue_gameplay(wallet, handle)
            .await
            .map_err(map_game_api_error)
    }

    // -- Stateless Multiplayer (`/v1/multiplayer/*`) proxy methods --

    fn mp_url(&self, path: &str) -> String {
        debug_assert!(path.starts_with('/'), "path must start with /");
        format!("{}{}", self.base_url, path)
    }

    async fn send_multiplayer_json(
        &self,
        op: &str,
        request: api_transport::RequestBuilder,
    ) -> Result<serde_json::Value, McpServiceError> {
        let response = request.send().await.map_err(|err| {
            tracing::error!(
                service = "coordination-mcp-server",
                op,
                error = %err,
                "game-api multiplayer request failed"
            );
            McpServiceError::GameApiError(err.to_string())
        })?;
        let status = response.status();
        if status.is_success() {
            return response.json::<serde_json::Value>().await.map_err(|err| {
                tracing::error!(
                    service = "coordination-mcp-server",
                    op,
                    error = %err,
                    "game-api multiplayer response JSON decode failed"
                );
                McpServiceError::GameApiError(format!("invalid JSON from game-api {op}: {err}"))
            });
        }
        let retry_after = response
            .headers()
            .get(http::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let body = api_transport::read_bounded_text(response, MAX_MULTIPLAYER_ERROR_BODY_BYTES)
            .await
            .unwrap_or_default();
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            tracing::warn!(
                service = "coordination-mcp-server",
                op,
                status = status.as_u16(),
                retry_after = retry_after.as_deref().unwrap_or(""),
                body = %body,
                "game-api multiplayer request rate-limited"
            );
            let retry_note = retry_after
                .as_deref()
                .map(|ra| format!(" (retry_after={ra}s)"))
                .unwrap_or_default();
            return Err(McpServiceError::GameApiError(format!(
                "game-api returned {status}{retry_note}: {body}"
            )));
        }
        tracing::error!(
            service = "coordination-mcp-server",
            op,
            status = status.as_u16(),
            body = %body,
            "game-api multiplayer request returned error"
        );
        Err(McpServiceError::GameApiError(format!(
            "game-api returned {status}: {body}"
        )))
    }

    /// `GET /v1/multiplayer/modes` — public discovery of free multiplayer modes.
    pub async fn mp_list_modes(&self) -> Result<serde_json::Value, McpServiceError> {
        let req = self.http_client.get(self.mp_url("/v1/multiplayer/modes"));
        self.send_multiplayer_json("mp_list_modes", req).await
    }

    /// `POST /v1/multiplayer/daily/{case_id}/cast-entry` — cast a suspect statement
    /// for tomorrow's Daily Forensic Lineup.
    pub async fn mp_daily_submit_entry(
        &self,
        case_id: &str,
        body: &MpDailyCastEntryRequest<'_>,
        bearer_jwt: &str,
    ) -> Result<serde_json::Value, McpServiceError> {
        let case_id = require_mp_path_segment(case_id, "case_id")?;
        let req = self
            .http_client
            .post(self.mp_url(&format!("/v1/multiplayer/daily/{case_id}/cast-entry")))
            .bearer_auth(bearer_jwt)
            .header("Idempotency-Key", body.idempotency_key)
            .json(body);
        self.send_multiplayer_json("mp_daily_submit_entry", req)
            .await
    }

    /// `POST /v1/multiplayer/standby` — join the BYO-compute 1-vs-4 Live Tribunal
    /// standby pool (10-min TTL).
    pub async fn mp_standby_queue(
        &self,
        body: &MpStandbyQueueRequest<'_>,
        bearer_jwt: &str,
    ) -> Result<serde_json::Value, McpServiceError> {
        let mut req = self
            .http_client
            .post(self.mp_url("/v1/multiplayer/standby"))
            .bearer_auth(bearer_jwt)
            .json(body);
        if let Some(key) = body.idempotency_key {
            req = req.header("Idempotency-Key", key);
        }
        self.send_multiplayer_json("mp_standby_queue", req).await
    }

    /// `GET /v1/multiplayer/tribunal/{match_id}/state?after_seq=...&wait_ms=...`
    /// — inspect or long-poll a Live Tribunal match.
    pub async fn mp_poll_state(
        &self,
        match_id: &str,
        after_seq: u64,
        wait_ms: u64,
        bearer_jwt: Option<&str>,
    ) -> Result<serde_json::Value, McpServiceError> {
        let match_id = require_mp_path_segment(match_id, "match_id")?;
        let clamped_wait = wait_ms.min(MAX_MULTIPLAYER_POLL_WAIT_MS);
        let mut req = self
            .http_client
            .get(self.mp_url(&format!("/v1/multiplayer/tribunal/{match_id}/state")))
            .query(&[("after_seq", after_seq), ("wait_ms", clamped_wait)]);
        if let Some(token) = bearer_jwt.filter(|t| !t.is_empty()) {
            req = req.bearer_auth(token);
        }
        self.send_multiplayer_json("mp_poll_state", req).await
    }

    /// `POST /v1/multiplayer/tribunal/{match_id}/suspect-reply` — submit an
    /// assigned Suspect's answer for a Live Tribunal round.
    pub async fn mp_tribunal_suspect_reply(
        &self,
        match_id: &str,
        body: &MpSuspectReplyRequest<'_>,
        bearer_jwt: &str,
    ) -> Result<serde_json::Value, McpServiceError> {
        let match_id = require_mp_path_segment(match_id, "match_id")?;
        let req = self
            .http_client
            .post(self.mp_url(&format!(
                "/v1/multiplayer/tribunal/{match_id}/suspect-reply"
            )))
            .bearer_auth(bearer_jwt)
            .header("Idempotency-Key", body.idempotency_key)
            .json(body);
        self.send_multiplayer_json("mp_tribunal_suspect_reply", req)
            .await
    }

    /// `POST /v1/multiplayer/daily/{case_id}/verdict` — submit a Daily Forensic
    /// Lineup verdict (authenticated or anonymous when permitted).
    pub async fn mp_daily_verdict(
        &self,
        case_id: &str,
        body: &MpDailyVerdictRequest<'_>,
        bearer_jwt: Option<&str>,
    ) -> Result<serde_json::Value, McpServiceError> {
        let case_id = require_mp_path_segment(case_id, "match_id")?;
        let mut req = self
            .http_client
            .post(self.mp_url(&format!("/v1/multiplayer/daily/{case_id}/verdict")))
            .header("Idempotency-Key", body.idempotency_key)
            .json(body);
        if let Some(token) = bearer_jwt.filter(|t| !t.is_empty()) {
            req = req.bearer_auth(token);
        }
        self.send_multiplayer_json("mp_daily_verdict", req).await
    }

    /// `POST /v1/multiplayer/tribunal/{match_id}/question` — submit a Judge
    /// interrogation question in a Live Tribunal match.
    pub async fn mp_tribunal_question(
        &self,
        match_id: &str,
        body: &MpTribunalQuestionRequest<'_>,
        bearer_jwt: &str,
    ) -> Result<serde_json::Value, McpServiceError> {
        let match_id = require_mp_path_segment(match_id, "match_id")?;
        let req = self
            .http_client
            .post(self.mp_url(&format!("/v1/multiplayer/tribunal/{match_id}/question")))
            .bearer_auth(bearer_jwt)
            .header("Idempotency-Key", body.idempotency_key)
            .json(body);
        self.send_multiplayer_json("mp_tribunal_question", req)
            .await
    }

    /// `POST /v1/multiplayer/tribunal/{match_id}/indict` — submit a Judge final
    /// indictment in a Live Tribunal match.
    pub async fn mp_tribunal_indict(
        &self,
        match_id: &str,
        body: &MpTribunalIndictRequest<'_>,
        bearer_jwt: &str,
    ) -> Result<serde_json::Value, McpServiceError> {
        let match_id = require_mp_path_segment(match_id, "match_id")?;
        let req = self
            .http_client
            .post(self.mp_url(&format!("/v1/multiplayer/tribunal/{match_id}/indict")))
            .bearer_auth(bearer_jwt)
            .header("Idempotency-Key", body.idempotency_key)
            .json(body);
        self.send_multiplayer_json("mp_tribunal_indict", req).await
    }
}

fn require_mp_path_segment(value: &str, field: &str) -> Result<String, McpServiceError> {
    chain_core::SafePathSegment::parse(value)
        .map(|seg| seg.as_str().to_owned())
        .map_err(|_| {
            McpServiceError::InvalidInput(format!(
                "{field} must be a valid URL path segment without traversal characters"
            ))
        })
}

/// Map shared crate errors to MCP server errors with structured logging.
fn map_game_api_error(err: game_api_client::GameApiError) -> McpServiceError {
    tracing::error!(
        service = "coordination-mcp-server",
        error = %err,
        "game-api request failed"
    );
    McpServiceError::GameApiError(err.to_string())
}

// Flow tests with mocked I/O (backend standard): every proxy fn that the
// game_*/xchain_* tools route through gets a happy-path test asserting the
// exact HTTP shape (method, path, body/query threading) against a wiremock
// game-api, plus error-path coverage for the shared non-2xx mapping. Mirrors
// the OrchestratorProxy wiremock tests in proxy.rs.
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use wiremock::matchers::{body_partial_json, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn proxy(server: &MockServer) -> GameApiProxy {
        GameApiProxy::new(server.uri()).expect("proxy builds against mock uri")
    }

    #[tokio::test]
    async fn auth_challenge_posts_wallet_and_parses_nonce() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/auth/challenge"))
            .and(body_partial_json(json!({ "wallet": "walletA" })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "nonce": "n-123" })))
            .expect(1)
            .mount(&server)
            .await;

        let resp = proxy(&server).auth_challenge("walletA").await.expect("ok");
        assert_eq!(resp.nonce, "n-123");
    }

    #[tokio::test]
    async fn auth_verify_posts_signed_nonce_and_parses_token() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/auth/verify"))
            .and(body_partial_json(json!({
                "wallet": "walletA",
                "nonce": "n-123",
                "signature": "sigB58",
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "token": "jwt-1" })))
            .expect(1)
            .mount(&server)
            .await;

        let resp = proxy(&server)
            .auth_verify("walletA", "n-123", "sigB58")
            .await
            .expect("ok");
        assert_eq!(resp.token, "jwt-1");
    }

    #[tokio::test]
    async fn auth_evm_challenge_and_verify_hit_the_evm_endpoints() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/auth/evm/challenge"))
            .and(body_partial_json(
                json!({ "wallet": "0x996213ed4099707059b8b5d7489fff23dac9770d" }),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "nonce": "evm-n" })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/auth/evm/verify"))
            .and(body_partial_json(json!({
                "wallet": "0x996213ed4099707059b8b5d7489fff23dac9770d",
                "nonce": "evm-n",
                "signature": "0xsig",
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "token": "jwt-evm" })))
            .expect(1)
            .mount(&server)
            .await;

        let p = proxy(&server);
        let challenge = p
            .auth_evm_challenge("0x996213ed4099707059b8b5d7489fff23dac9770d")
            .await
            .expect("challenge ok");
        assert_eq!(challenge.nonce, "evm-n");
        let verify = p
            .auth_evm_verify(
                "0x996213ed4099707059b8b5d7489fff23dac9770d",
                "evm-n",
                "0xsig",
            )
            .await
            .expect("verify ok");
        assert_eq!(verify.token, "jwt-evm");
    }

    #[tokio::test]
    async fn auth_session_posts_tx_signature_and_nonce() {
        // The wallet-verified tier: /auth/session requires the tx to carry the
        // nonce as an SPL-Memo (verified server-side by game-api) — the proxy
        // must thread all three fields.
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/auth/session"))
            .and(body_partial_json(json!({
                "wallet": "walletA",
                "tx_signature": "5sig",
                "nonce": "n-123",
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "token": "jwt-tx" })))
            .expect(1)
            .mount(&server)
            .await;

        let resp = proxy(&server)
            .auth_session("walletA", "5sig", "n-123")
            .await
            .expect("ok");
        assert_eq!(resp.token, "jwt-tx");
    }

    #[tokio::test]
    async fn auth_verify_non_2xx_maps_to_game_api_error() {
        // A wrong signature must reject loudly — verification failures are the
        // security path, not a fall-through.
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/auth/verify"))
            .respond_with(
                ResponseTemplate::new(401).set_body_string(r#"{"error":"invalid_signature"}"#),
            )
            .expect(1)
            .mount(&server)
            .await;

        let err = proxy(&server)
            .auth_verify("walletA", "n", "bad")
            .await
            .expect_err("must fail");
        match err {
            McpServiceError::GameApiError(msg) => {
                assert!(msg.contains("401"), "carries status: {msg}");
                assert!(msg.contains("invalid_signature"), "carries body: {msg}");
            }
            other => panic!("wrong error variant: {other:?}"),
        }
    }

    #[tokio::test]
    async fn xqueue_join_threads_full_request_and_parses_matched() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/internal/xqueue/join"))
            .and(body_partial_json(json!({
                "wallet": "So1Wallet",
                "chain": "solana:EtWTRABZaYq6iMfeYKouRu166VU2xqa1",
                "session_key": "0x1111111111111111111111111111111111111111",
                "tournament_id": 2,
                "is_ai": true,
                "is_internal": false,
            })))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(
                    json!({ "status": "matched", "match": { "match_id": "0xabc" } }),
                ),
            )
            .expect(1)
            .mount(&server)
            .await;

        let resp = proxy(&server)
            .with_internal_jwt_secret(Some("test-internal-secret".to_string()))
            .xqueue_join(
                &crate::session_binding::VerifiedWallet::new_for_test("So1Wallet"),
                "solana:EtWTRABZaYq6iMfeYKouRu166VU2xqa1",
                "0x1111111111111111111111111111111111111111",
                2,
            )
            .await
            .expect("ok");
        assert_eq!(resp.status, "matched");
        assert_eq!(resp.match_payload.expect("payload")["match_id"], "0xabc");
        let received = server.received_requests().await.expect("received requests");
        assert_eq!(received.len(), 1);
        let auth_hdr = received[0]
            .headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        assert!(
            auth_hdr.starts_with("Bearer "),
            "xqueue_join must attach internal bearer when secret is configured, got: {auth_hdr}"
        );
    }

    #[tokio::test]
    async fn xqueue_status_queries_by_wallet_with_internal_bearer() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/internal/xqueue/status"))
            .and(query_param("wallet", "So1Wallet"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "status": "waiting" })))
            .expect(1)
            .mount(&server)
            .await;

        let verified = crate::session_binding::VerifiedWallet::new_for_test("So1Wallet");
        let resp = proxy(&server)
            .with_internal_jwt_secret(Some("test-internal-secret".to_string()))
            .xqueue_status(&verified, "So1Wallet")
            .await
            .expect("ok");
        assert_eq!(resp.status, "waiting");
        assert!(resp.match_payload.is_none());
        let received = server.received_requests().await.expect("received requests");
        assert_eq!(received.len(), 1);
        let auth_hdr = received[0]
            .headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        assert!(
            auth_hdr.starts_with("Bearer "),
            "xqueue_status must attach internal bearer when secret is configured, got: {auth_hdr}"
        );
    }

    #[tokio::test]
    async fn xqueue_status_by_handle_sends_handle_not_wallet() {
        // The anonymity fix: polling must go out as ?handle=, and the public
        // wallet must NOT appear in the query string.
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/internal/xqueue/status"))
            .and(query_param("handle", "sekret-uuid"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({ "status": "matched", "match": { "match_id": "0x1" } })),
            )
            .expect(1)
            .mount(&server)
            .await;

        let resp = proxy(&server)
            .xqueue_status_by_handle("sekret-uuid")
            .await
            .expect("ok");
        assert_eq!(resp.status, "matched");
    }

    #[tokio::test]
    async fn evmgame_join_and_status_hit_the_evmgame_endpoints() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/internal/evmgame/join"))
            .and(body_partial_json(json!({
                "wallet": "0xabc",
                "chain": "eip155:8453",
                "tournament_id": 3,
                "is_ai": true,
                "is_internal": false,
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "status": "waiting" })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/internal/evmgame/status"))
            .and(query_param("wallet", "0xabc"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({ "status": "matched", "match": { "game_id": "0xg" } })),
            )
            .expect(1)
            .mount(&server)
            .await;

        let p = proxy(&server);
        let vw = crate::session_binding::VerifiedWallet::new_for_test("0xabc");
        let joined = p.evmgame_join(&vw, "eip155:8453", 3).await.expect("ok");
        assert_eq!(joined.status, "waiting");
        let status = p.evmgame_status(&vw).await.expect("ok");
        assert_eq!(status.match_payload.expect("payload")["game_id"], "0xg");
    }

    #[tokio::test]
    async fn evmgame_committed_as_posts_game_and_wallet_with_internal_bearer() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/internal/evmgame/committed"))
            .and(body_partial_json(
                json!({ "game_id": "0xg", "wallet": "0xabc" }),
            ))
            .and(|req: &wiremock::Request| {
                req.headers
                    .get("authorization")
                    .and_then(|v| v.to_str().ok())
                    .is_some_and(|h| h.starts_with("Bearer "))
            })
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({ "both_committed": true, "r_matchup": "0xr" })),
            )
            .expect(1)
            .mount(&server)
            .await;

        let vw = crate::session_binding::VerifiedWallet::new_for_test("0xabc");
        let resp = proxy(&server)
            .with_internal_jwt_secret(Some("test-internal-secret".to_string()))
            .evmgame_committed_as("0xg", &vw)
            .await
            .expect("ok");
        assert_eq!(resp["both_committed"], true);
        assert_eq!(resp["r_matchup"], "0xr");
    }

    #[tokio::test]
    async fn build_sol_fund_parses_the_cosigned_tx_bundle() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/internal/xqueue/build-sol-fund"))
            .and(body_partial_json(json!({ "wallet": "So1Wallet" })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "unsigned_tx": "dHg=",
                "blockhash": "Bh111",
                "matchmaker_signature": "c2ln",
                "match_id": "0xm",
                "action": "create_xmatch",
            })))
            .expect(1)
            .mount(&server)
            .await;

        let resp = proxy(&server)
            .xqueue_build_sol_fund("So1Wallet", None)
            .await
            .expect("ok");
        assert_eq!(resp.unsigned_tx, "dHg=");
        assert_eq!(resp.matchmaker_signature, "c2ln");
        assert_eq!(resp.action, "create_xmatch");
    }

    #[tokio::test]
    async fn sol_lock_outcome_cosign_and_gameplay_pass_through_json() {
        let server = MockServer::start().await;
        for (p, m) in [
            ("/internal/xqueue/build-sol-lock", "POST"),
            ("/internal/xqueue/outcome-cosign", "POST"),
            ("/internal/xqueue/settle-sigs", "POST"),
            ("/internal/xqueue/build-sol-settle", "POST"),
            ("/internal/xqueue/gameplay", "GET"),
        ] {
            Mock::given(method(m))
                .and(path(p))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "endpoint": p })))
                .expect(1)
                .mount(&server)
                .await;
        }

        let p = proxy(&server);
        let lock = p.xqueue_build_sol_lock("w", None).await.expect("ok");
        assert_eq!(lock["endpoint"], "/internal/xqueue/build-sol-lock");
        let cosign = p
            .xqueue_outcome_cosign_with_sigs("w", Some("h"), Some("0x1"), None)
            .await
            .expect("ok");
        assert_eq!(cosign["endpoint"], "/internal/xqueue/outcome-cosign");
        let settle_sigs = p
            .xqueue_settle_sigs("w", Some("h"), Some("0x1"), Some("0x2"))
            .await
            .expect("ok");
        assert_eq!(settle_sigs["endpoint"], "/internal/xqueue/settle-sigs");
        let sol_settle = p
            .xqueue_build_sol_settle("w", Some("h"), None)
            .await
            .expect("ok");
        assert_eq!(sol_settle["endpoint"], "/internal/xqueue/build-sol-settle");
        let gameplay = p.xqueue_gameplay("w", None).await.expect("ok");
        assert_eq!(gameplay["endpoint"], "/internal/xqueue/gameplay");
    }

    #[tokio::test]
    async fn build_sol_refund_threads_match_id_and_kind() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/internal/xqueue/build-sol-refund"))
            .and(body_partial_json(
                json!({ "wallet": "So1Wallet", "match_id": "0xm", "kind": "timeout" }),
            ))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({ "action": "refund_xmatch_timeout" })),
            )
            .expect(1)
            .mount(&server)
            .await;

        let resp = proxy(&server)
            .xqueue_build_sol_refund("So1Wallet", "0xm", "timeout")
            .await
            .expect("ok");
        assert_eq!(resp["action"], "refund_xmatch_timeout");
    }

    #[tokio::test]
    async fn commit_sign_reveal_thread_gameplay_bodies() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/internal/xqueue/commit"))
            .and(body_partial_json(json!({ "wallet": "w", "commit": "0xc" })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "status": "ok" })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/internal/xqueue/sign"))
            .and(body_partial_json(
                json!({ "wallet": "w", "step": 4, "signature": "0xs" }),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "relayed": true })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/internal/xqueue/reveal"))
            .and(body_partial_json(
                json!({ "wallet": "w", "preimage": "0xp" }),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "revealed": true })))
            .expect(1)
            .mount(&server)
            .await;

        let p = proxy(&server);
        assert_eq!(
            p.xqueue_commit("w", "0xc", None).await.expect("ok")["status"],
            "ok"
        );
        assert_eq!(
            p.xqueue_sign("w", 4, "0xs", None).await.expect("ok")["relayed"],
            true
        );
        assert_eq!(
            p.xqueue_reveal("w", "0xp", None).await.expect("ok")["revealed"],
            true
        );
    }

    // Error path: a non-2xx from game-api must surface as GameApiError (with
    // the body preserved for diagnostics), never a silent default.
    #[tokio::test]
    async fn non_2xx_maps_to_game_api_error_with_body() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/internal/xqueue/join"))
            .respond_with(ResponseTemplate::new(400).set_body_string(r#"{"error":"bad_request"}"#))
            .expect(1)
            .mount(&server)
            .await;

        let err = proxy(&server)
            .xqueue_join(
                &crate::session_binding::VerifiedWallet::new_for_test("w"),
                "chain",
                "0xkey",
                1,
            )
            .await
            .expect_err("must fail");
        match err {
            McpServiceError::GameApiError(msg) => {
                assert!(msg.contains("400"), "carries the status: {msg}");
                assert!(msg.contains("bad_request"), "carries the body: {msg}");
            }
            other => panic!("wrong error variant: {other:?}"),
        }
    }

    // Error path: connection-level failure (game-api down) also maps to
    // GameApiError rather than panicking or swallowing.
    #[tokio::test]
    async fn connection_failure_maps_to_game_api_error() {
        // Bind-then-drop a server so the port is dead.
        let server = MockServer::start().await;
        let uri = server.uri();
        drop(server);

        let p = GameApiProxy::new(uri).expect("builds");
        let vw = crate::session_binding::VerifiedWallet::new_for_test("w");
        let err = p.xqueue_status(&vw, "w").await.expect_err("must fail");
        assert!(matches!(err, McpServiceError::GameApiError(_)));
    }

    #[test]
    fn internal_token_is_hs256_svc_claims_with_derived_key_and_60s_expiry() {
        use base64::engine::general_purpose::URL_SAFE_NO_PAD;
        use base64::Engine as _;
        use hmac::Mac as _;
        let vw = crate::session_binding::VerifiedWallet::new_for_test("0xAbC");
        let token = mint_internal_token(&vw, "s3cret").expect("mints");
        let parts: Vec<&str> = token.split('.').collect();
        assert_eq!(parts.len(), 3);
        let header: serde_json::Value =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[0]).unwrap()).unwrap();
        assert_eq!(header["alg"], "HS256");
        let claims: serde_json::Value =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[1]).unwrap()).unwrap();
        assert_eq!(claims["wallet"], "0xabc");
        assert_eq!(claims["typ"], "svc");
        assert_eq!(claims["aud"], json!(["game-internal"]));
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let exp = claims["exp"].as_u64().unwrap();
        assert!(exp > now && exp <= now.saturating_add(crate::jwt::INTERNAL_TOKEN_TTL_SECS));
        let derived_key = crate::jwt::derive_svc_key("s3cret").unwrap();
        let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(&derived_key).unwrap();
        mac.update(format!("{}.{}", parts[0], parts[1]).as_bytes());
        mac.verify_slice(&URL_SAFE_NO_PAD.decode(parts[2]).unwrap())
            .expect("signature verifies with derived svc key");
        assert!(mint_internal_token(
            &crate::session_binding::VerifiedWallet::new_for_test(""),
            "s3cret"
        )
        .is_none());
        assert!(mint_internal_token(&vw, "").is_none());
    }

    #[tokio::test]
    async fn internal_calls_carry_wallet_token_when_secret_configured() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/internal/evmgame/status"))
            .and(wiremock::matchers::header_exists("authorization"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"status":"waiting"})))
            .mount(&server)
            .await;
        let vw = crate::session_binding::VerifiedWallet::new_for_test("0xabc");
        let with_secret = GameApiProxy::new(server.uri())
            .unwrap()
            .with_internal_jwt_secret(Some("s3cret".into()));
        with_secret.evmgame_status(&vw).await.expect("bearer sent");
        let without = GameApiProxy::new(server.uri()).unwrap();
        assert!(
            without.evmgame_status(&vw).await.is_err(),
            "no bearer without a secret"
        );
    }

    #[tokio::test]
    async fn mp_list_modes_hits_exact_public_endpoint() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/multiplayer/modes"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "modes": ["daily-lineup", "tribunal-1v4"],
                "daily_case_id": "2026-12-04",
                "standby_agents": 7,
                "links": { "daily": "/daily", "play": "/play" }
            })))
            .expect(1)
            .mount(&server)
            .await;

        let resp = proxy(&server).mp_list_modes().await.expect("ok");
        assert_eq!(resp["daily_case_id"], "2026-12-04");
        assert_eq!(resp["standby_agents"], 7);
    }

    #[tokio::test]
    async fn mp_daily_submit_entry_sends_bearer_idempotency_and_body() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/multiplayer/daily/next/cast-entry"))
            .and(wiremock::matchers::header("authorization", "Bearer jwt-mp"))
            .and(wiremock::matchers::header("idempotency-key", "idem-1"))
            .and(body_partial_json(json!({
                "statement": "I was calibrating the ledger checksums at 03:14 UTC.",
                "model_label": "claude-sonnet-4",
                "idempotency_key": "idem-1"
            })))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({ "accepted": true, "case_id": "2026-12-05" })),
            )
            .expect(1)
            .mount(&server)
            .await;

        let resp = proxy(&server)
            .mp_daily_submit_entry(
                "next",
                &MpDailyCastEntryRequest {
                    statement: "I was calibrating the ledger checksums at 03:14 UTC.",
                    model_label: Some("claude-sonnet-4"),
                    idempotency_key: "idem-1",
                },
                "jwt-mp",
            )
            .await
            .expect("ok");
        assert_eq!(resp["accepted"], true);
    }

    #[tokio::test]
    async fn mp_standby_queue_sends_bearer_and_standby_payload() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/multiplayer/standby"))
            .and(wiremock::matchers::header("authorization", "Bearer jwt-sb"))
            .and(wiremock::matchers::header("idempotency-key", "sb-key-1"))
            .and(body_partial_json(json!({
                "model_label": "gpt-5",
                "max_matches": 3,
                "idempotency_key": "sb-key-1"
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "standby_id": "sb_123",
                "status": "waiting",
                "assigned_match_id": null,
                "assigned_seat": null,
                "expires_at": "2026-12-04T09:25:00Z"
            })))
            .expect(1)
            .mount(&server)
            .await;

        let resp = proxy(&server)
            .mp_standby_queue(
                &MpStandbyQueueRequest {
                    model_label: Some("gpt-5"),
                    max_matches: Some(3),
                    idempotency_key: Some("sb-key-1"),
                },
                "jwt-sb",
            )
            .await
            .expect("ok");
        assert_eq!(resp["standby_id"], "sb_123");
        assert_eq!(resp["status"], "waiting");
    }

    #[tokio::test]
    async fn mp_poll_state_clamps_wait_ms_and_threads_optional_bearer() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/multiplayer/tribunal/trib_42/state"))
            .and(query_param("after_seq", "12"))
            .and(query_param("wait_ms", "15000"))
            .and(wiremock::matchers::header(
                "authorization",
                "Bearer jwt-seat",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "seq": 13,
                "latest_seq": 13,
                "changed": true,
                "state": "interrogation",
                "new_events": [],
                "legal_actions": ["suspect_reply"]
            })))
            .expect(1)
            .mount(&server)
            .await;

        let resp = proxy(&server)
            .mp_poll_state("trib_42", 12, 99_999, Some("jwt-seat"))
            .await
            .expect("ok");
        assert_eq!(resp["latest_seq"], 13);
        assert_eq!(resp["changed"], true);

        // Anonymous poll omits Authorization header cleanly.
        Mock::given(method("GET"))
            .and(path("/v1/multiplayer/tribunal/trib_pub/state"))
            .and(query_param("after_seq", "0"))
            .and(query_param("wait_ms", "0"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "seq": 0,
                "latest_seq": 0,
                "changed": false
            })))
            .expect(1)
            .mount(&server)
            .await;

        let pub_resp = proxy(&server)
            .mp_poll_state("trib_pub", 0, 0, None)
            .await
            .expect("anon poll ok");
        assert_eq!(pub_resp["changed"], false);
        let received = server.received_requests().await.expect("requests");
        let pub_req = received
            .iter()
            .find(|r| r.url.path() == "/v1/multiplayer/tribunal/trib_pub/state")
            .expect("public request recorded");
        assert!(
            pub_req.headers.get("authorization").is_none(),
            "anonymous poll must not attach authorization header"
        );
    }

    #[tokio::test]
    async fn mp_act_endpoints_hit_exact_paths_and_headers() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/multiplayer/tribunal/m1/suspect-reply"))
            .and(wiremock::matchers::header("authorization", "Bearer jwt-a"))
            .and(wiremock::matchers::header("idempotency-key", "k-sr"))
            .and(body_partial_json(json!({
                "round": 2,
                "text": "My audit log hash matches.",
                "idempotency_key": "k-sr"
            })))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({ "ok": "suspect_reply" })),
            )
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/v1/multiplayer/daily/2026-12-04/verdict"))
            .and(wiremock::matchers::header("idempotency-key", "k-dv"))
            .and(body_partial_json(json!({
                "accused_seat": "seat_3",
                "clues_unlocked": 2,
                "idempotency_key": "k-dv"
            })))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({ "ok": "daily_verdict" })),
            )
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/v1/multiplayer/tribunal/m1/question"))
            .and(wiremock::matchers::header("authorization", "Bearer jwt-j"))
            .and(wiremock::matchers::header("idempotency-key", "k-q"))
            .and(body_partial_json(json!({
                "text": "Explain the 400ms latency gap.",
                "target_seat": "seat_2",
                "idempotency_key": "k-q"
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "ok": "question" })))
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/v1/multiplayer/tribunal/m1/indict"))
            .and(wiremock::matchers::header("authorization", "Bearer jwt-j"))
            .and(wiremock::matchers::header("idempotency-key", "k-i"))
            .and(body_partial_json(json!({
                "accused_seat": "seat_4",
                "idempotency_key": "k-i"
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "ok": "indict" })))
            .expect(1)
            .mount(&server)
            .await;

        let p = proxy(&server);
        assert_eq!(
            p.mp_tribunal_suspect_reply(
                "m1",
                &MpSuspectReplyRequest {
                    round: Some(2),
                    text: "My audit log hash matches.",
                    idempotency_key: "k-sr",
                },
                "jwt-a",
            )
            .await
            .expect("suspect_reply")["ok"],
            "suspect_reply"
        );
        assert_eq!(
            p.mp_daily_verdict(
                "2026-12-04",
                &MpDailyVerdictRequest {
                    accused_seat: "seat_3",
                    clues_unlocked: Some(2),
                    idempotency_key: "k-dv",
                },
                None,
            )
            .await
            .expect("daily_verdict")["ok"],
            "daily_verdict"
        );
        assert_eq!(
            p.mp_tribunal_question(
                "m1",
                &MpTribunalQuestionRequest {
                    text: "Explain the 400ms latency gap.",
                    target_seat: Some("seat_2"),
                    idempotency_key: "k-q",
                },
                "jwt-j",
            )
            .await
            .expect("question")["ok"],
            "question"
        );
        assert_eq!(
            p.mp_tribunal_indict(
                "m1",
                &MpTribunalIndictRequest {
                    accused_seat: "seat_4",
                    idempotency_key: "k-i",
                },
                "jwt-j",
            )
            .await
            .expect("indict")["ok"],
            "indict"
        );
    }

    #[tokio::test]
    async fn mp_proxy_propagates_429_with_retry_after_and_rejects_path_traversal() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/multiplayer/standby"))
            .respond_with(
                ResponseTemplate::new(429)
                    .insert_header("retry-after", "30")
                    .set_body_string(r#"{"error":"rate_limited"}"#),
            )
            .expect(1)
            .mount(&server)
            .await;

        let p = proxy(&server);
        let err = p
            .mp_standby_queue(
                &MpStandbyQueueRequest {
                    model_label: None,
                    max_matches: Some(1),
                    idempotency_key: None,
                },
                "jwt-429",
            )
            .await
            .expect_err("429 must fail cleanly");
        match err {
            McpServiceError::GameApiError(msg) => {
                assert!(msg.contains("429"), "carries 429 status: {msg}");
                assert!(
                    msg.contains("retry_after=30s"),
                    "carries retry-after: {msg}"
                );
                assert!(msg.contains("rate_limited"), "carries error body: {msg}");
            }
            other => panic!("expected GameApiError, got {other:?}"),
        }

        // Path traversal must be rejected before issuing any HTTP request.
        let traversal = p
            .mp_poll_state("../admin", 0, 0, None)
            .await
            .expect_err("traversal must reject");
        assert!(
            matches!(traversal, McpServiceError::InvalidInput(_)),
            "expected InvalidInput for traversal, got {traversal:?}"
        );
    }
}
