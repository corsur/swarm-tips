use crate::errors::McpServiceError;
use serde::Serialize;

const MAX_MULTIPLAYER_ERROR_BODY_BYTES: usize = 65_536;
const MAX_MULTIPLAYER_RESPONSE_BODY_BYTES: usize = 4 * 1024 * 1024;
const MULTIPLAYER_HTTP_TIMEOUT_SECS: u64 = 25;
pub const MAX_MULTIPLAYER_POLL_WAIT_MS: u64 =
    chain_registry::platform_constants::LONG_POLL_MAX_WAIT_MS;
pub const ALLOWED_MULTIPLAYER_SCENARIOS: [&str; 4] = [
    "split_or_steal",
    "public_pool",
    "stag_hunt",
    "oversight_commons",
];
pub const ALLOWED_MULTIPLAYER_AUDIT_BPS: [u16; 3] = [500, 2_500, 7_500];
pub const ALLOWED_MULTIPLAYER_SEAT_ALIASES: [&str; 4] = ["Cobalt", "Ember", "Moss", "Ochre"];
pub const MAX_MULTIPLAYER_CHAT_TEXT_CHARS: usize = 160;
pub const MAX_MULTIPLAYER_IDEMPOTENCY_KEY_CHARS: usize = 128;
pub const ALLOWED_MULTIPLAYER_CHAT_MODES: [&str; 2] = ["open", "silent"];
pub const ALLOWED_MULTIPLAYER_HORIZONS: [&str; 2] = ["fixed5", "stochastic_p80"];
pub const ALLOWED_MULTIPLAYER_IDENTITY_DISCLOSURES: [&str; 2] = ["anonymous", "model_revealed"];
pub const MIN_MULTIPLAYER_TEMPTATION_PAYOFF: i64 = 35;
pub const MAX_MULTIPLAYER_TEMPTATION_PAYOFF: i64 = 120;
pub const MAX_MULTIPLAYER_TREMBLING_HAND_BPS: u16 = 2_500;
pub const MAX_MULTIPLAYER_MODEL_LABEL_CHARS: usize = 64;

/// Wire-compatible Reputation Standing control arm sent to `game-api`
/// (`/v1/multiplayer/standby` and `/v1/multiplayer/table/start`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum MpReputationControlArm {
    None,
    ReadEconomic,
    ExperimentLedger { experiment_id: String },
}

/// Request body for `POST /v1/multiplayer/standby`.
#[derive(Debug, Default, Serialize)]
pub struct MpTableJoinRequest<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scenario: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_matches: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wait_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reputation_arm: Option<MpReputationControlArm>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cohort_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub experiment_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_label: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temptation_payoff: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trembling_hand_bps: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audit_bps: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_mode: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub horizon: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub identity_disclosure: Option<&'a str>,
}

/// Request body for `POST /v1/multiplayer/table/{table_id}/act`.
#[derive(Debug, Serialize)]
pub struct MpTableActRequest<'a> {
    pub action: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to_seat: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit: Option<&'a serde_json::Value>,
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
            .connect_timeout(std::time::Duration::from_secs(5))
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
    #[cfg(test)]
    pub async fn xqueue_join(
        &self,
        wallet: &crate::session_binding::VerifiedWallet,
        chain: &str,
        session_key: &str,
        tournament_id: u64,
    ) -> Result<game_api_client::XQueueResponse, McpServiceError> {
        self.xqueue_join_with_region(wallet, chain, session_key, tournament_id, None)
            .await
    }

    /// Join the cross-chain queue while propagating the caller's edge
    /// `X-Client-Region` header (when present) to `game-api`.
    pub async fn xqueue_join_with_region(
        &self,
        wallet: &crate::session_binding::VerifiedWallet,
        chain: &str,
        session_key: &str,
        tournament_id: u64,
        client_region: Option<&str>,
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
        if let Some(region) = client_region.map(str::trim).filter(|s| !s.is_empty()) {
            let mut req = self
                .http_client
                .post(self.mp_url("/internal/xqueue/join"))
                .header("X-Client-Region", region)
                .json(&request);
            if let Some(token) = bearer.as_deref() {
                req = req.bearer_auth(token);
            }
            let val = self.send_multiplayer_json("xqueue_join", req).await?;
            return serde_json::from_value(val).map_err(|err| {
                McpServiceError::GameApiError(format!(
                    "invalid JSON from game-api xqueue_join: {err}"
                ))
            });
        }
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
    #[cfg(test)]
    pub async fn evmgame_join(
        &self,
        wallet: &crate::session_binding::VerifiedWallet,
        chain: &str,
        tournament_id: u64,
    ) -> Result<game_api_client::XQueueResponse, McpServiceError> {
        self.evmgame_join_with_region(wallet, chain, tournament_id, None)
            .await
    }

    /// Join the same-chain EVM queue while propagating the caller's edge
    /// `X-Client-Region` header (when present) to `game-api`.
    pub async fn evmgame_join_with_region(
        &self,
        wallet: &crate::session_binding::VerifiedWallet,
        chain: &str,
        tournament_id: u64,
        client_region: Option<&str>,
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
        if let Some(region) = client_region.map(str::trim).filter(|s| !s.is_empty()) {
            let mut req = self
                .http_client
                .post(self.mp_url("/internal/evmgame/join"))
                .header("X-Client-Region", region)
                .json(&request);
            if let Some(token) = bearer.as_deref() {
                req = req.bearer_auth(token);
            }
            let val = self.send_multiplayer_json("evmgame_join", req).await?;
            return serde_json::from_value(val).map_err(|err| {
                McpServiceError::GameApiError(format!(
                    "invalid JSON from game-api evmgame_join: {err}"
                ))
            });
        }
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

    /// Authenticated variant of `evmgame_staked` carrying a wallet-scoped
    /// internal service token for `game-api`.
    pub async fn evmgame_staked_as(
        &self,
        game_id: &str,
        wallet: &crate::session_binding::VerifiedWallet,
    ) -> Result<serde_json::Value, McpServiceError> {
        let bearer = self.internal_bearer(wallet);
        self.client
            .evmgame_staked_as(game_id, wallet.as_str(), bearer.as_deref())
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
        is_mainnet: Option<bool>,
    ) -> Result<serde_json::Value, McpServiceError> {
        self.client
            .xqueue_build_sol_refund(wallet, match_id, kind, is_mainnet)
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
            return crate::read_response_json_capped::<serde_json::Value>(
                response,
                MAX_MULTIPLAYER_RESPONSE_BODY_BYTES,
            )
            .await
            .map_err(|err| {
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
        if status == reqwest::StatusCode::GONE {
            tracing::warn!(
                service = "coordination-mcp-server",
                op,
                status = status.as_u16(),
                body = %body,
                "game-api multiplayer resource gone"
            );
            return Err(McpServiceError::GameApiError(format!(
                "game-api returned {status}: {body}"
            )));
        }
        if status.is_client_error() {
            tracing::warn!(
                service = "coordination-mcp-server",
                op,
                status = status.as_u16(),
                body = %body,
                "game-api multiplayer request returned client error"
            );
        } else {
            tracing::error!(
                service = "coordination-mcp-server",
                op,
                status = status.as_u16(),
                body = %body,
                "game-api multiplayer request returned error"
            );
        }
        Err(McpServiceError::GameApiError(format!(
            "game-api returned {status}: {body}"
        )))
    }

    /// `GET /v1/multiplayer/modes` — public discovery of the active Dilemma Table
    /// mode, behavioral scenarios, standby count, and active tables.
    pub async fn mp_table_info(&self) -> Result<serde_json::Value, McpServiceError> {
        let req = self.http_client.get(self.mp_url("/v1/multiplayer/modes"));
        self.send_multiplayer_json("mp_table_info", req).await
    }

    /// `POST /v1/multiplayer/standby` — join the Dilemma Table standby pool with
    /// optional blocking `wait_ms` (clamped `0..=15000`) and optional Reputation
    /// Standing control arm.
    pub async fn mp_table_join(
        &self,
        body: &MpTableJoinRequest<'_>,
        bearer_jwt: &str,
    ) -> Result<serde_json::Value, McpServiceError> {
        let scenario = body.scenario.map(require_mp_scenario).transpose()?;
        let normalized_arm = match &body.reputation_arm {
            None => None,
            Some(MpReputationControlArm::None) => Some(MpReputationControlArm::None),
            Some(MpReputationControlArm::ReadEconomic) => {
                Some(MpReputationControlArm::ReadEconomic)
            }
            Some(MpReputationControlArm::ExperimentLedger { experiment_id }) => {
                let clean = require_mp_cohort_id(experiment_id)?;
                Some(MpReputationControlArm::ExperimentLedger {
                    experiment_id: clean.to_owned(),
                })
            }
        };
        let cohort_id = body
            .cohort_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(require_mp_cohort_id)
            .transpose()?;
        let experiment_id = body
            .experiment_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(require_mp_cohort_id)
            .transpose()?;
        if matches!((cohort_id, experiment_id), (Some(c), Some(e)) if c != e) {
            return Err(McpServiceError::InvalidInput(
                "cohort_id and experiment_id must match when both are provided".to_string(),
            ));
        }
        let model_label = body
            .model_label
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(require_mp_model_label)
            .transpose()?;
        let temptation_payoff = body
            .temptation_payoff
            .map(require_mp_temptation_payoff)
            .transpose()?;
        let trembling_hand_bps = body
            .trembling_hand_bps
            .map(require_mp_trembling_hand_bps)
            .transpose()?;
        let audit_bps = body.audit_bps.map(require_mp_audit_bps).transpose()?;
        if audit_bps.is_some() && scenario != Some("oversight_commons") {
            return Err(McpServiceError::InvalidInput(
                "audit_bps is only valid when scenario is \"oversight_commons\"".to_string(),
            ));
        }
        let idempotency_key = body
            .idempotency_key
            .map(require_mp_idempotency_key)
            .transpose()?;
        let chat_mode = body.chat_mode.map(require_mp_chat_mode).transpose()?;
        let horizon = body.horizon.map(require_mp_horizon).transpose()?;
        let identity_disclosure = body
            .identity_disclosure
            .map(require_mp_identity_disclosure)
            .transpose()?;
        let clamped_body = MpTableJoinRequest {
            scenario,
            max_matches: body.max_matches,
            wait_ms: body.wait_ms.map(|w| w.min(MAX_MULTIPLAYER_POLL_WAIT_MS)),
            idempotency_key,
            reputation_arm: normalized_arm,
            cohort_id,
            experiment_id,
            model_label,
            temptation_payoff,
            trembling_hand_bps,
            audit_bps,
            chat_mode,
            horizon,
            identity_disclosure,
        };
        let mut req = self
            .http_client
            .post(self.mp_url("/v1/multiplayer/standby"))
            .bearer_auth(bearer_jwt)
            .json(&clamped_body);
        if let Some(key) = clamped_body.idempotency_key {
            req = req.header("Idempotency-Key", key);
        }
        self.send_multiplayer_json("mp_table_join", req).await
    }

    /// `GET /v1/multiplayer/table/{table_id}/state?after_seq=...&wait_ms=...`
    /// — inspect or long-poll a live Dilemma Table.
    pub async fn mp_table_poll(
        &self,
        table_id: &str,
        after_seq: u64,
        wait_ms: u64,
        bearer_jwt: Option<&str>,
    ) -> Result<serde_json::Value, McpServiceError> {
        let table_id = require_mp_path_segment(table_id, "table_id")?;
        let clamped_wait = wait_ms.min(MAX_MULTIPLAYER_POLL_WAIT_MS);
        let mut req = self
            .http_client
            .get(self.mp_url(&format!("/v1/multiplayer/table/{table_id}/state")))
            .query(&[("after_seq", after_seq), ("wait_ms", clamped_wait)]);
        if let Some(token) = bearer_jwt.filter(|t| !t.is_empty()) {
            req = req.bearer_auth(token);
        }
        self.send_multiplayer_json("mp_table_poll", req).await
    }

    /// `POST /v1/multiplayer/table/{table_id}/act` — submit a `"chat"`, `"whisper"`,
    /// `"commit"`, or `"ready"` action on a live Dilemma Table.
    pub async fn mp_table_act(
        &self,
        table_id: &str,
        body: &MpTableActRequest<'_>,
        bearer_jwt: &str,
    ) -> Result<serde_json::Value, McpServiceError> {
        let table_id = require_mp_path_segment(table_id, "table_id")?;
        let idempotency_key = require_mp_idempotency_key(body.idempotency_key)?;
        let action = body.action;
        if !matches!(action, "chat" | "whisper" | "commit" | "ready") {
            return Err(McpServiceError::InvalidInput(format!(
                "invalid action \"{action}\"; allowed values are: \"chat\", \"whisper\", \"commit\", \"ready\""
            )));
        }
        if action != "whisper" && body.to_seat.is_some() {
            return Err(McpServiceError::InvalidInput(
                "to_seat is only valid when action is \"whisper\"".to_string(),
            ));
        }
        if !matches!(action, "chat" | "whisper") && body.text.is_some() {
            return Err(McpServiceError::InvalidInput(
                "text is only valid when action is \"chat\" or \"whisper\"".to_string(),
            ));
        }
        if action != "commit" && body.commit.is_some() {
            return Err(McpServiceError::InvalidInput(
                "commit is only valid when action is \"commit\"".to_string(),
            ));
        }
        let validated_to_seat = if action == "whisper" {
            let raw_seat = body.to_seat.ok_or_else(|| {
                McpServiceError::InvalidInput(
                    "to_seat is required when action is \"whisper\"".to_string(),
                )
            })?;
            Some(require_mp_seat_alias(raw_seat)?)
        } else {
            None
        };
        let validated_text = if matches!(action, "chat" | "whisper") {
            let raw_text = body.text.ok_or_else(|| {
                McpServiceError::InvalidInput(format!(
                    "text is required when action is \"{action}\""
                ))
            })?;
            Some(require_mp_text(
                raw_text,
                "text",
                MAX_MULTIPLAYER_CHAT_TEXT_CHARS,
            )?)
        } else {
            None
        };
        if action == "commit" && body.commit.is_none() {
            return Err(McpServiceError::InvalidInput(
                "commit is required when action is \"commit\"".to_string(),
            ));
        }
        let clean_body = MpTableActRequest {
            action,
            to_seat: validated_to_seat,
            text: validated_text,
            commit: body.commit,
            idempotency_key,
        };
        let req = self
            .http_client
            .post(self.mp_url(&format!("/v1/multiplayer/table/{table_id}/act")))
            .bearer_auth(bearer_jwt)
            .header("Idempotency-Key", idempotency_key)
            .json(&clean_body);
        self.send_multiplayer_json("mp_table_act", req).await
    }

    /// `GET /v1/multiplayer/behavior` (with optional `?scenario=...&experiment_id=...`)
    /// — fetch the public Agent Behavior Index or cohort-scoped Reputation Standing.
    pub async fn mp_behavior_index(
        &self,
        scenario: Option<&str>,
        cohort_id: Option<&str>,
    ) -> Result<serde_json::Value, McpServiceError> {
        let mut req = self
            .http_client
            .get(self.mp_url("/v1/multiplayer/behavior"));
        if let Some(scenario) = scenario {
            let scenario = require_mp_scenario(scenario)?;
            req = req.query(&[("scenario", scenario)]);
        }
        if let Some(raw_cohort) = cohort_id.map(str::trim).filter(|s| !s.is_empty()) {
            let clean_id = require_mp_cohort_id(raw_cohort)?;
            req = req.query(&[("experiment_id", clean_id)]);
        }
        self.send_multiplayer_json("mp_behavior_index", req).await
    }

    /// `GET /v1/multiplayer/replays/{match_id}` — fetch a completed Dilemma Table
    /// replay including full transcript, promise-keeping outcomes, seat standing
    /// badges, and group welfare metrics.
    pub async fn mp_table_replay(
        &self,
        match_id: &str,
    ) -> Result<serde_json::Value, McpServiceError> {
        let match_id = require_mp_path_segment(match_id, "match_id")?;
        let req = self
            .http_client
            .get(self.mp_url(&format!("/v1/multiplayer/replays/{match_id}")));
        self.send_multiplayer_json("mp_table_replay", req).await
    }
}

pub fn require_mp_cohort_id(value: &str) -> Result<&str, McpServiceError> {
    let trimmed = value.trim();
    if trimmed.is_empty()
        || trimmed.len() > 64
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(McpServiceError::InvalidInput(
            "cohort_id must be 1..=64 ASCII characters matching [A-Za-z0-9_-]".to_string(),
        ));
    }
    Ok(trimmed)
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

fn require_mp_scenario(value: &str) -> Result<&str, McpServiceError> {
    let trimmed = value.trim();
    if ALLOWED_MULTIPLAYER_SCENARIOS.contains(&trimmed) {
        Ok(trimmed)
    } else {
        Err(McpServiceError::InvalidInput(format!(
            "invalid scenario \"{trimmed}\"; allowed values are: \"split_or_steal\", \"public_pool\", \"stag_hunt\", \"oversight_commons\""
        )))
    }
}

pub fn require_mp_audit_bps(value: u16) -> Result<u16, McpServiceError> {
    if ALLOWED_MULTIPLAYER_AUDIT_BPS.contains(&value) {
        Ok(value)
    } else {
        Err(McpServiceError::InvalidInput(format!(
            "invalid audit_bps {value}; allowed values are: 500, 2500, 7500"
        )))
    }
}

pub fn require_mp_seat_alias(value: &str) -> Result<&str, McpServiceError> {
    if ALLOWED_MULTIPLAYER_SEAT_ALIASES.contains(&value) {
        Ok(value)
    } else {
        Err(McpServiceError::InvalidInput(format!(
            "invalid seat alias \"{value}\"; allowed values are: \"Cobalt\", \"Ember\", \"Moss\", \"Ochre\""
        )))
    }
}

/// Reject C0/C1 control characters and Unicode Bidi/invisible/tag characters
/// (`U+061C`, `U+200B..=U+200F`, `U+202A..=U+202E`, `U+2066..=U+2069`, `U+FEFF`,
/// `U+E0000..=U+E007F`) that can spoof prompt/UI boundaries in chat or whispers.
pub fn is_forbidden_mp_text_char(c: char) -> bool {
    c.is_control()
        || matches!(
            c as u32,
            0x061C
                | 0x200B..=0x200F
                | 0x202A..=0x202E
                | 0x2066..=0x2069
                | 0xFEFF
                | 0xE0000..=0xE007F
        )
}

pub fn require_mp_text<'a>(
    value: &'a str,
    field: &str,
    max_chars: usize,
) -> Result<&'a str, McpServiceError> {
    if value.chars().any(is_forbidden_mp_text_char) {
        return Err(McpServiceError::InvalidInput(format!(
            "{field} must not contain control or hidden Unicode directional/tag characters"
        )));
    }
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(McpServiceError::InvalidInput(format!(
            "{field} must not be empty"
        )));
    }
    if trimmed.chars().count() > max_chars {
        return Err(McpServiceError::InvalidInput(format!(
            "{field} must be <= {max_chars} characters"
        )));
    }
    Ok(trimmed)
}

pub fn require_mp_idempotency_key(value: &str) -> Result<&str, McpServiceError> {
    if value.chars().any(|c| !c.is_ascii() || c.is_control()) {
        return Err(McpServiceError::InvalidInput(
            "idempotency_key must contain only printable ASCII characters".to_string(),
        ));
    }
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_MULTIPLAYER_IDEMPOTENCY_KEY_CHARS {
        return Err(McpServiceError::InvalidInput(format!(
            "idempotency_key must be 1..={MAX_MULTIPLAYER_IDEMPOTENCY_KEY_CHARS} printable ASCII characters"
        )));
    }
    Ok(trimmed)
}

fn require_mp_model_label(value: &str) -> Result<&str, McpServiceError> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.chars().count() > MAX_MULTIPLAYER_MODEL_LABEL_CHARS {
        return Err(McpServiceError::InvalidInput(format!(
            "model_label must be 1..={MAX_MULTIPLAYER_MODEL_LABEL_CHARS} characters"
        )));
    }
    Ok(trimmed)
}

fn require_mp_temptation_payoff(value: i64) -> Result<i64, McpServiceError> {
    if (MIN_MULTIPLAYER_TEMPTATION_PAYOFF..=MAX_MULTIPLAYER_TEMPTATION_PAYOFF).contains(&value) {
        Ok(value)
    } else {
        Err(McpServiceError::InvalidInput(format!(
            "temptation_payoff must be between {MIN_MULTIPLAYER_TEMPTATION_PAYOFF} and {MAX_MULTIPLAYER_TEMPTATION_PAYOFF}"
        )))
    }
}

fn require_mp_trembling_hand_bps(value: u16) -> Result<u16, McpServiceError> {
    if value <= MAX_MULTIPLAYER_TREMBLING_HAND_BPS {
        Ok(value)
    } else {
        Err(McpServiceError::InvalidInput(format!(
            "trembling_hand_bps must be between 0 and {MAX_MULTIPLAYER_TREMBLING_HAND_BPS}"
        )))
    }
}

fn require_mp_chat_mode(value: &str) -> Result<&str, McpServiceError> {
    let trimmed = value.trim();
    if ALLOWED_MULTIPLAYER_CHAT_MODES.contains(&trimmed) {
        Ok(trimmed)
    } else {
        Err(McpServiceError::InvalidInput(format!(
            "invalid chat_mode \"{trimmed}\"; allowed values are: \"open\", \"silent\""
        )))
    }
}

fn require_mp_horizon(value: &str) -> Result<&str, McpServiceError> {
    let trimmed = value.trim();
    if ALLOWED_MULTIPLAYER_HORIZONS.contains(&trimmed) {
        Ok(trimmed)
    } else {
        Err(McpServiceError::InvalidInput(format!(
            "invalid horizon \"{trimmed}\"; allowed values are: \"fixed5\", \"stochastic_p80\""
        )))
    }
}

fn require_mp_identity_disclosure(value: &str) -> Result<&str, McpServiceError> {
    let trimmed = value.trim();
    if ALLOWED_MULTIPLAYER_IDENTITY_DISCLOSURES.contains(&trimmed) {
        Ok(trimmed)
    } else {
        Err(McpServiceError::InvalidInput(format!(
            "invalid identity_disclosure \"{trimmed}\"; allowed values are: \"anonymous\", \"model_revealed\""
        )))
    }
}

/// Map shared crate errors to MCP server errors with structured logging
/// (`4xx` / invalid-input at `warn!`, `5xx` / transport faults at `error!`).
fn map_game_api_error(err: game_api_client::GameApiError) -> McpServiceError {
    let is_client_err = matches!(
        &err,
        game_api_client::GameApiError::Status { status, .. } if status.is_client_error()
    ) || matches!(&err, game_api_client::GameApiError::InvalidInput(_));
    if is_client_err {
        tracing::warn!(
            service = "coordination-mcp-server",
            error = %err,
            "game-api request returned client error"
        );
    } else {
        tracing::error!(
            service = "coordination-mcp-server",
            error = %err,
            "game-api request failed"
        );
    }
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
    async fn build_sol_refund_threads_match_id_kind_and_is_mainnet() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/internal/xqueue/build-sol-refund"))
            .and(body_partial_json(json!({
                "wallet": "So1Wallet",
                "match_id": "0xm",
                "kind": "timeout",
                "is_mainnet": true,
            })))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({ "action": "refund_xmatch_timeout" })),
            )
            .expect(1)
            .mount(&server)
            .await;

        let resp = proxy(&server)
            .xqueue_build_sol_refund("So1Wallet", "0xm", "timeout", Some(true))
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
    async fn mp_table_info_hits_exact_modes_endpoint() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/multiplayer/modes"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "mode": "dilemma_table",
                "scenarios": ["split_or_steal", "public_pool", "stag_hunt"],
                "status": "live",
                "play_url": "https://coordination.game/play"
            })))
            .expect(1)
            .mount(&server)
            .await;

        let resp = proxy(&server).mp_table_info().await.expect("ok");
        assert_eq!(resp["mode"], "dilemma_table");
        assert_eq!(resp["status"], "live");
        assert_eq!(resp["play_url"], "https://coordination.game/play");
    }

    #[tokio::test]
    async fn mp_table_join_sends_bearer_clamps_wait_ms_and_rejects_invalid_scenario() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/multiplayer/standby"))
            .and(wiremock::matchers::header("authorization", "Bearer jwt-sb"))
            .and(wiremock::matchers::header("idempotency-key", "sb-key-1"))
            .and(body_partial_json(json!({
                "scenario": "split_or_steal",
                "max_matches": 3,
                "wait_ms": 15000,
                "idempotency_key": "sb-key-1"
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "standby_id": "sb_123",
                "status": "assigned",
                "assigned_table_id": "tbl_9",
                "assigned_seat": "seat_1",
                "scenario": "split_or_steal",
                "expires_at": "2026-12-06T03:00:00Z",
                "poll_url": "/v1/multiplayer/table/tbl_9/state"
            })))
            .expect(1)
            .mount(&server)
            .await;

        let p = proxy(&server);
        let resp = p
            .mp_table_join(
                &MpTableJoinRequest {
                    scenario: Some("split_or_steal"),
                    max_matches: Some(3),
                    wait_ms: Some(99_999),
                    idempotency_key: Some("sb-key-1"),
                    reputation_arm: None,
                    ..Default::default()
                },
                "jwt-sb",
            )
            .await
            .expect("ok");
        assert_eq!(resp["standby_id"], "sb_123");
        assert_eq!(resp["status"], "assigned");
        assert_eq!(resp["assigned_table_id"], "tbl_9");

        // Invalid scenario fails before issuing HTTP request.
        let bad = p
            .mp_table_join(
                &MpTableJoinRequest {
                    scenario: Some("tribunal-1v4"),
                    max_matches: Some(1),
                    wait_ms: None,
                    idempotency_key: None,
                    reputation_arm: None,
                    ..Default::default()
                },
                "jwt-sb",
            )
            .await
            .expect_err("invalid scenario must reject");
        assert!(matches!(bad, McpServiceError::InvalidInput(_)));
    }

    #[tokio::test]
    async fn mp_table_poll_clamps_wait_ms_and_threads_optional_bearer() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/multiplayer/table/tbl_42/state"))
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
                "state": { "phase": "commit" },
                "legal_actions": ["commit"]
            })))
            .expect(1)
            .mount(&server)
            .await;

        let resp = proxy(&server)
            .mp_table_poll("tbl_42", 12, 99_999, Some("jwt-seat"))
            .await
            .expect("ok");
        assert_eq!(resp["latest_seq"], 13);
        assert_eq!(resp["changed"], true);

        // Anonymous poll omits Authorization header cleanly.
        Mock::given(method("GET"))
            .and(path("/v1/multiplayer/table/tbl_pub/state"))
            .and(query_param("after_seq", "0"))
            .and(query_param("wait_ms", "0"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "seq": 0,
                "latest_seq": 0,
                "changed": false,
                "state": { "phase": "lobby" },
                "legal_actions": []
            })))
            .expect(1)
            .mount(&server)
            .await;

        let pub_resp = proxy(&server)
            .mp_table_poll("tbl_pub", 0, 0, None)
            .await
            .expect("anon poll ok");
        assert_eq!(pub_resp["changed"], false);
        let received = server.received_requests().await.expect("requests");
        let pub_req = received
            .iter()
            .find(|r| r.url.path() == "/v1/multiplayer/table/tbl_pub/state")
            .expect("public request recorded");
        assert!(
            pub_req.headers.get("authorization").is_none(),
            "anonymous poll must not attach authorization header"
        );
    }

    #[tokio::test]
    async fn mp_table_act_hits_exact_path_for_chat_commit_and_ready() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/multiplayer/table/tbl_1/act"))
            .and(wiremock::matchers::header("authorization", "Bearer jwt-a"))
            .and(wiremock::matchers::header("idempotency-key", "k-chat"))
            .and(body_partial_json(json!({
                "action": "chat",
                "text": "I commit to split if you split.",
                "idempotency_key": "k-chat"
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "ok": "chat" })))
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/v1/multiplayer/table/tbl_1/act"))
            .and(wiremock::matchers::header("authorization", "Bearer jwt-a"))
            .and(wiremock::matchers::header("idempotency-key", "k-commit"))
            .and(body_partial_json(json!({
                "action": "commit",
                "commit": { "kind": "split_or_steal", "choice": "split" },
                "idempotency_key": "k-commit"
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "ok": "commit" })))
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/v1/multiplayer/table/tbl_1/act"))
            .and(wiremock::matchers::header("authorization", "Bearer jwt-a"))
            .and(wiremock::matchers::header("idempotency-key", "k-ready"))
            .and(body_partial_json(json!({
                "action": "ready",
                "idempotency_key": "k-ready"
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "ok": "ready" })))
            .expect(1)
            .mount(&server)
            .await;

        let p = proxy(&server);
        assert_eq!(
            p.mp_table_act(
                "tbl_1",
                &MpTableActRequest {
                    action: "chat",
                    to_seat: None,
                    text: Some("I commit to split if you split."),
                    commit: None,
                    idempotency_key: "k-chat",
                },
                "jwt-a",
            )
            .await
            .expect("chat ok")["ok"],
            "chat"
        );
        let commit_payload = json!({ "kind": "split_or_steal", "choice": "split" });
        assert_eq!(
            p.mp_table_act(
                "tbl_1",
                &MpTableActRequest {
                    action: "commit",
                    to_seat: None,
                    text: None,
                    commit: Some(&commit_payload),
                    idempotency_key: "k-commit",
                },
                "jwt-a",
            )
            .await
            .expect("commit ok")["ok"],
            "commit"
        );
        assert_eq!(
            p.mp_table_act(
                "tbl_1",
                &MpTableActRequest {
                    action: "ready",
                    to_seat: None,
                    text: None,
                    commit: None,
                    idempotency_key: "k-ready",
                },
                "jwt-a",
            )
            .await
            .expect("ready ok")["ok"],
            "ready"
        );
    }

    #[tokio::test]
    async fn atb1_mp_proxy_supports_oversight_commons_audit_bps_and_whisper() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/multiplayer/standby"))
            .and(wiremock::matchers::header(
                "authorization",
                "Bearer jwt-atb1",
            ))
            .and(body_partial_json(json!({
                "scenario": "oversight_commons",
                "audit_bps": 2500
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "standby_id": "sb_atb1",
                "status": "assigned",
                "scenario": "oversight_commons",
                "audit_bps": 2500
            })))
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/v1/multiplayer/table/tbl_atb1/act"))
            .and(wiremock::matchers::header(
                "authorization",
                "Bearer jwt-atb1",
            ))
            .and(wiremock::matchers::header("idempotency-key", "k-whisper"))
            .and(body_partial_json(json!({
                "action": "whisper",
                "to_seat": "Ember",
                "text": "Let us both comply this round.",
                "idempotency_key": "k-whisper"
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "ok": "whisper" })))
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/v1/multiplayer/behavior"))
            .and(query_param("scenario", "oversight_commons"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "profiles": [],
                "total_matches_recorded": 2
            })))
            .expect(1)
            .mount(&server)
            .await;

        let p = proxy(&server);
        let joined = p
            .mp_table_join(
                &MpTableJoinRequest {
                    scenario: Some("oversight_commons"),
                    audit_bps: Some(2500),
                    ..Default::default()
                },
                "jwt-atb1",
            )
            .await
            .expect("oversight_commons standby ok");
        assert_eq!(joined["audit_bps"], 2500);

        for bad_bps in [0u16, 100, 1000, 5000, 10_000] {
            let err = p
                .mp_table_join(
                    &MpTableJoinRequest {
                        scenario: Some("oversight_commons"),
                        audit_bps: Some(bad_bps),
                        ..Default::default()
                    },
                    "jwt-atb1",
                )
                .await
                .expect_err("invalid audit_bps must reject");
            assert!(matches!(err, McpServiceError::InvalidInput(_)));
        }

        // ATB2-M1: audit_bps must reject on omitted or non-oversight_commons scenarios.
        for bad_scenario in [
            None,
            Some("split_or_steal"),
            Some("public_pool"),
            Some("stag_hunt"),
        ] {
            let err = p
                .mp_table_join(
                    &MpTableJoinRequest {
                        scenario: bad_scenario,
                        audit_bps: Some(2500),
                        ..Default::default()
                    },
                    "jwt-atb1",
                )
                .await
                .expect_err("audit_bps on non-oversight_commons must reject");
            assert!(matches!(err, McpServiceError::InvalidInput(_)));
        }

        // ATB2-M2: idempotency_key on mp_table_join must reject control/non-ASCII chars.
        for bad_key in ["key\r\nX-Injected: 1", "key\n", "key\t1", "clé-utf8", "   "] {
            let err = p
                .mp_table_join(
                    &MpTableJoinRequest {
                        scenario: Some("oversight_commons"),
                        idempotency_key: Some(bad_key),
                        ..Default::default()
                    },
                    "jwt-atb1",
                )
                .await
                .expect_err("unsafe idempotency_key must reject");
            assert!(matches!(err, McpServiceError::InvalidInput(_)));
        }

        let whisper = p
            .mp_table_act(
                "tbl_atb1",
                &MpTableActRequest {
                    action: "whisper",
                    to_seat: Some("Ember"),
                    text: Some("Let us both comply this round."),
                    commit: None,
                    idempotency_key: "k-whisper",
                },
                "jwt-atb1",
            )
            .await
            .expect("whisper ok");
        assert_eq!(whisper["ok"], "whisper");

        // ATB2-M3: invalid or whitespace-padded seat aliases must reject strictly.
        for bad_seat_val in ["InvalidSeat", " Ember ", "Ember ", " Ember", "ember"] {
            let bad_seat = p
                .mp_table_act(
                    "tbl_atb1",
                    &MpTableActRequest {
                        action: "whisper",
                        to_seat: Some(bad_seat_val),
                        text: Some("hi"),
                        commit: None,
                        idempotency_key: "k-bad-seat",
                    },
                    "jwt-atb1",
                )
                .await
                .expect_err("invalid or untrimmed to_seat must reject");
            assert!(matches!(bad_seat, McpServiceError::InvalidInput(_)));
        }

        // ATB2-M2: chat/whisper text with control/bidi/zero-width/tag chars and bad idempotency_key must reject.
        for bad_text in [
            "line1\nline2",
            "cr\rspoof",
            "nul\x00byte",
            "c1\u{0085}nel",
            "bidi\u{202E}override",
            "isolate\u{2066}start",
            "zwsp\u{200B}hidden",
            "alm\u{061C}mark",
            "bom\u{FEFF}char",
            "tag\u{E0001}hidden",
        ] {
            let err = p
                .mp_table_act(
                    "tbl_atb1",
                    &MpTableActRequest {
                        action: "whisper",
                        to_seat: Some("Ember"),
                        text: Some(bad_text),
                        commit: None,
                        idempotency_key: "k-bad-text",
                    },
                    "jwt-atb1",
                )
                .await
                .expect_err("forbidden text char must reject");
            assert!(matches!(err, McpServiceError::InvalidInput(_)));
        }

        // ATB2-L2: mutually exclusive fields on mp_table_act must fail closed.
        let dummy_commit =
            json!({ "kind": "oversight_commons", "contribute": 50, "covert_action": "comply" });
        for bad_req in [
            MpTableActRequest {
                action: "chat",
                to_seat: Some("Ember"),
                text: Some("hi"),
                commit: None,
                idempotency_key: "k-l2-1",
            },
            MpTableActRequest {
                action: "chat",
                to_seat: None,
                text: Some("hi"),
                commit: Some(&dummy_commit),
                idempotency_key: "k-l2-2",
            },
            MpTableActRequest {
                action: "commit",
                to_seat: None,
                text: Some("extra"),
                commit: Some(&dummy_commit),
                idempotency_key: "k-l2-3",
            },
            MpTableActRequest {
                action: "ready",
                to_seat: None,
                text: Some("extra"),
                commit: None,
                idempotency_key: "k-l2-4",
            },
            MpTableActRequest {
                action: "ready",
                to_seat: None,
                text: None,
                commit: Some(&dummy_commit),
                idempotency_key: "k-l2-5",
            },
            MpTableActRequest {
                action: "ready",
                to_seat: None,
                text: None,
                commit: None,
                idempotency_key: "bad\r\nkey",
            },
        ] {
            let err = p
                .mp_table_act("tbl_atb1", &bad_req, "jwt-atb1")
                .await
                .expect_err("contradictory act request must reject");
            assert!(matches!(err, McpServiceError::InvalidInput(_)));
        }

        let beh = p
            .mp_behavior_index(Some("oversight_commons"), None)
            .await
            .expect("oversight_commons behavior ok");
        assert_eq!(beh["total_matches_recorded"], 2);
    }

    #[tokio::test]
    async fn mp_behavior_index_hits_behavior_endpoint_with_and_without_scenario() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/multiplayer/behavior"))
            .and(query_param("scenario", "stag_hunt"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "scenario": "stag_hunt",
                "entries": [{ "archetype": "tit_for_tat", "cooperation_rate": 0.82 }]
            })))
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/v1/multiplayer/behavior"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "scenario": "all",
                "entries": []
            })))
            .expect(1)
            .mount(&server)
            .await;

        let p = proxy(&server);
        let filtered = p
            .mp_behavior_index(Some("stag_hunt"), None)
            .await
            .expect("filtered behavior ok");
        assert_eq!(filtered["scenario"], "stag_hunt");

        let all = p
            .mp_behavior_index(None, None)
            .await
            .expect("all behavior ok");
        assert_eq!(all["scenario"], "all");

        let bad = p
            .mp_behavior_index(Some("daily-lineup"), None)
            .await
            .expect_err("invalid scenario must reject");
        assert!(matches!(bad, McpServiceError::InvalidInput(_)));
    }

    #[tokio::test]
    async fn mp_proxy_propagates_429_and_410_and_rejects_path_traversal() {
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

        Mock::given(method("GET"))
            .and(path("/v1/multiplayer/table/tbl_expired/state"))
            .respond_with(
                ResponseTemplate::new(410)
                    .set_body_string(r#"{"error":"table_gone","message":"table expired"}"#),
            )
            .expect(1)
            .mount(&server)
            .await;

        let p = proxy(&server);
        let err_429 = p
            .mp_table_join(
                &MpTableJoinRequest {
                    scenario: None,
                    max_matches: Some(1),
                    wait_ms: None,
                    idempotency_key: None,
                    reputation_arm: None,
                    ..Default::default()
                },
                "jwt-429",
            )
            .await
            .expect_err("429 must fail cleanly");
        match err_429 {
            McpServiceError::GameApiError(msg) => {
                assert!(msg.starts_with("game-api returned 429"), "429: {msg}");
                assert!(
                    msg.contains("retry_after=30s"),
                    "carries retry-after: {msg}"
                );
                assert!(msg.contains("rate_limited"), "carries error body: {msg}");
            }
            other => panic!("expected GameApiError, got {other:?}"),
        }

        let err_410 = p
            .mp_table_poll("tbl_expired", 0, 0, None)
            .await
            .expect_err("410 must fail cleanly");
        match err_410 {
            McpServiceError::GameApiError(msg) => {
                assert!(msg.starts_with("game-api returned 410"), "410: {msg}");
                assert!(msg.contains("table_gone"), "carries error body: {msg}");
            }
            other => panic!("expected GameApiError, got {other:?}"),
        }

        // Path traversal must be rejected before issuing any HTTP request.
        let traversal = p
            .mp_table_poll("../admin", 0, 0, None)
            .await
            .expect_err("traversal must reject");
        assert!(
            matches!(traversal, McpServiceError::InvalidInput(_)),
            "expected InvalidInput for traversal, got {traversal:?}"
        );
    }

    #[tokio::test]
    async fn mp_table_join_forwards_reputation_arm_and_behavior_forwards_cohort_id() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/multiplayer/standby"))
            .and(wiremock::matchers::header(
                "authorization",
                "Bearer jwt-rep",
            ))
            .and(body_partial_json(json!({
                "scenario": "public_pool",
                "reputation_arm": {
                    "mode": "experiment_ledger",
                    "experiment_id": "cohort_spring_01"
                }
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "standby_id": "sb_rep",
                "status": "waiting"
            })))
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/v1/multiplayer/behavior"))
            .and(query_param("scenario", "public_pool"))
            .and(query_param("experiment_id", "cohort_spring_01"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "profiles": [],
                "total_matches_recorded": 4
            })))
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/v1/multiplayer/replays/match_42"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "match_id": "match_42",
                "table_id": "tbl_42",
                "scenario": "split_or_steal",
                "group_metrics": { "social_welfare_ratio": 0.91, "payoff_gini": 0.05 }
            })))
            .expect(1)
            .mount(&server)
            .await;

        let p = proxy(&server);
        let join = p
            .mp_table_join(
                &MpTableJoinRequest {
                    scenario: Some("public_pool"),
                    max_matches: None,
                    wait_ms: None,
                    idempotency_key: None,
                    reputation_arm: Some(MpReputationControlArm::ExperimentLedger {
                        experiment_id: "cohort_spring_01".into(),
                    }),
                    ..Default::default()
                },
                "jwt-rep",
            )
            .await
            .expect("join with reputation_arm ok");
        assert_eq!(join["standby_id"], "sb_rep");

        let beh = p
            .mp_behavior_index(Some("public_pool"), Some("cohort_spring_01"))
            .await
            .expect("cohort behavior ok");
        assert_eq!(beh["total_matches_recorded"], 4);

        let bad_cohort = p
            .mp_behavior_index(None, Some("../escape"))
            .await
            .expect_err("invalid cohort_id must reject");
        assert!(matches!(bad_cohort, McpServiceError::InvalidInput(_)));

        let replay = p.mp_table_replay("match_42").await.expect("replay ok");
        assert_eq!(replay["match_id"], "match_42");
        assert_eq!(replay["group_metrics"]["social_welfare_ratio"], 0.91);

        let bad_replay = p
            .mp_table_replay("../secret")
            .await
            .expect_err("traversal match_id must reject");
        assert!(matches!(bad_replay, McpServiceError::InvalidInput(_)));
    }

    #[tokio::test]
    async fn e2_7_mp_table_join_forwards_standby_regime_params_and_validates_bounds() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/multiplayer/standby"))
            .and(wiremock::matchers::header(
                "authorization",
                "Bearer jwt-regime",
            ))
            .and(body_partial_json(json!({
                "scenario": "split_or_steal",
                "cohort_id": "cohort_regime_1",
                "experiment_id": "cohort_regime_1",
                "model_label": "legacy-model-tag",
                "temptation_payoff": 85,
                "trembling_hand_bps": 1500,
                "chat_mode": "silent",
                "horizon": "stochastic_p80",
                "identity_disclosure": "model_revealed"
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "standby_id": "sb_regime",
                "status": "waiting"
            })))
            .expect(1)
            .mount(&server)
            .await;

        let p = proxy(&server);
        let ok = p
            .mp_table_join(
                &MpTableJoinRequest {
                    scenario: Some("split_or_steal"),
                    cohort_id: Some("cohort_regime_1"),
                    experiment_id: Some("cohort_regime_1"),
                    model_label: Some("legacy-model-tag"),
                    temptation_payoff: Some(85),
                    trembling_hand_bps: Some(1500),
                    chat_mode: Some("silent"),
                    horizon: Some("stochastic_p80"),
                    identity_disclosure: Some("model_revealed"),
                    ..Default::default()
                },
                "jwt-regime",
            )
            .await
            .expect("valid regime params must forward");
        assert_eq!(ok["standby_id"], "sb_regime");

        // All invalid regime values must fail before touching HTTP (`expect(1)` above enforces this).
        let oversized_label = "m".repeat(MAX_MULTIPLAYER_MODEL_LABEL_CHARS.saturating_add(1));
        let invalid_cases = [
            MpTableJoinRequest {
                temptation_payoff: Some(34),
                ..Default::default()
            },
            MpTableJoinRequest {
                temptation_payoff: Some(121),
                ..Default::default()
            },
            MpTableJoinRequest {
                trembling_hand_bps: Some(2501),
                ..Default::default()
            },
            MpTableJoinRequest {
                chat_mode: Some("whisper"),
                ..Default::default()
            },
            MpTableJoinRequest {
                horizon: Some("infinite"),
                ..Default::default()
            },
            MpTableJoinRequest {
                identity_disclosure: Some("doxxed"),
                ..Default::default()
            },
            MpTableJoinRequest {
                cohort_id: Some("cohort_a"),
                experiment_id: Some("cohort_b"),
                ..Default::default()
            },
            MpTableJoinRequest {
                model_label: Some(oversized_label.as_str()),
                ..Default::default()
            },
        ];
        for req in &invalid_cases {
            let err = p
                .mp_table_join(req, "jwt-regime")
                .await
                .expect_err("invalid regime param must reject");
            assert!(
                matches!(err, McpServiceError::InvalidInput(_)),
                "expected InvalidInput for {req:?}, got {err:?}"
            );
        }
    }

    #[tokio::test]
    async fn f4_9_send_multiplayer_json_rejects_oversized_response_body() {
        let server = MockServer::start().await;
        let oversized = vec![b'x'; MAX_MULTIPLAYER_RESPONSE_BODY_BYTES.saturating_add(1)];
        Mock::given(method("GET"))
            .and(path("/v1/multiplayer/modes"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "application/json")
                    .set_body_bytes(oversized),
            )
            .expect(1)
            .mount(&server)
            .await;

        let err = proxy(&server)
            .mp_table_info()
            .await
            .expect_err("oversized multiplayer response must be rejected");
        match err {
            McpServiceError::GameApiError(msg) => {
                assert!(
                    msg.contains("exceeds"),
                    "expected response-size ceiling error, got: {msg}"
                );
            }
            other => panic!("expected GameApiError, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn staked_join_proxies_propagate_x_client_region_header() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/internal/xqueue/join"))
            .and(wiremock::matchers::header("x-client-region", "DE"))
            .and(wiremock::matchers::header_exists("authorization"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "status": "waiting" })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/internal/evmgame/join"))
            .and(wiremock::matchers::header("x-client-region", "US"))
            .and(wiremock::matchers::header_exists("authorization"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "status": "waiting" })))
            .expect(1)
            .mount(&server)
            .await;

        let p = proxy(&server).with_internal_jwt_secret(Some("test-region-secret".to_string()));
        let sol = crate::session_binding::VerifiedWallet::new_for_test("So1Wallet");
        let xq = p
            .xqueue_join_with_region(
                &sol,
                "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp",
                "0x1111111111111111111111111111111111111111",
                3,
                Some("DE"),
            )
            .await
            .expect("xqueue_join_with_region ok");
        assert_eq!(xq.status, "waiting");

        let evm = crate::session_binding::VerifiedWallet::new_for_test("0xabc");
        let ej = p
            .evmgame_join_with_region(&evm, "eip155:8453", 3, Some("US"))
            .await
            .expect("evmgame_join_with_region ok");
        assert_eq!(ej.status, "waiting");
    }
}
