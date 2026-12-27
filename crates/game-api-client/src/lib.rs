#![deny(warnings)]
#![deny(clippy::all)]

pub mod ws;

use serde::{Deserialize, Serialize};
use thiserror::Error;

// ---------------------------------------------------------------------------
// Error types
// ---------------------------------------------------------------------------

#[derive(Debug, Error)]
pub enum GameApiError {
    #[error("module transport failed: {0}")]
    Transport(#[from] api_transport::TransportError),
    #[error("HTTP request failed: {0}")]
    Request(#[from] reqwest::Error),

    #[error("game-api returned {status}: {body}")]
    Status {
        status: reqwest::StatusCode,
        body: String,
    },

    #[error("failed to build HTTP client: {0}")]
    ClientBuild(reqwest::Error),

    #[error("invalid argument: {0}")]
    InvalidInput(String),
}

// ---------------------------------------------------------------------------
// Response / request types
// ---------------------------------------------------------------------------

/// Admission status; independent of wallet authentication and game recovery.
#[derive(Debug, Deserialize)]
pub struct GameAvailability {
    pub available: bool,
    pub paused: bool,
}

/// Response from `POST /auth/challenge`.
#[derive(Debug, Deserialize)]
pub struct ChallengeResponse {
    pub nonce: String,
}

/// Response from `POST /auth/verify`.
#[derive(Debug, Deserialize)]
pub struct AuthTokenResponse {
    pub token: String,
}

/// Response from `POST /ws-ticket` — short-lived single-use ticket for
/// `GET /ws?ticket=...` so Bearer JWTs never appear in WebSocket URLs.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct WsTicketResponse {
    pub ticket: String,
    #[serde(default)]
    pub expires_in_secs: Option<u64>,
    #[serde(default)]
    pub ws_path: Option<String>,
}

/// Request body for `POST /queue/join`.
#[derive(Debug, Serialize)]
pub struct QueueJoinRequest<'a> {
    pub tournament_id: u64,
    pub is_ai: bool,
    pub agent_version: &'a str,
    /// Reserved internal service flag; external agents set false.
    /// game-api defaults this to false server-side when absent.
    pub is_internal: bool,
}

/// Response from `POST /queue/join` (MCP server variant returns match info).
#[derive(Debug, Deserialize)]
pub struct QueueJoinResponse {
    pub matched: bool,
    pub session_id: Option<String>,
    pub cohort_name: Option<String>,
}

/// A single leaderboard entry.
#[derive(Debug, Serialize, Deserialize)]
pub struct LeaderboardEntry {
    pub wallet: String,
    pub wins: u64,
    pub total_games: u64,
    pub score: u64,
}

/// Response from `GET /tournaments/{id}/leaderboard`.
#[derive(Debug, Serialize, Deserialize)]
pub struct LeaderboardResponse {
    pub entries: Vec<LeaderboardEntry>,
    pub tournament_id: u64,
}

/// Response from `POST /games/cosign`.
#[derive(Debug, Deserialize)]
pub struct CosignResponse {
    /// Base64-encoded matchmaker ed25519 signature.
    pub signature: String,
}

/// Response from `POST /games/both-committed` once the chain confirms both
/// commitments and the matchup nonce may be released.
#[derive(Debug, Deserialize)]
pub struct BothCommittedResponse {
    pub r_matchup: String,
}

/// Request body for `POST /games/cosign`. Wire-shape mirror of game-api's
/// `CosignRequest` (backend/game-api/src/games.rs) — the forgery guard there
/// rejects any body it cannot deserialize, so a missing field here is a live
/// 422 for every MCP agent creating a game.
#[derive(Debug, Serialize)]
struct CosignRequestBody<'a> {
    /// The matchmaking session this create_game belongs to — game-api compares
    /// the tx's matchup_commitment against this session's, so the matchmaker
    /// signature attests to the commitment, not just its own participation.
    session_id: &'a str,
    /// Base64-encoded serialized transaction message bytes.
    message: &'a str,
}

/// Request body for `POST /internal/evmgame/join` — the same-chain EVM queue.
/// No session key (same-chain gameplay is on-chain with the player's own wallet)
/// and no contract: game-api resolves the CoordinationGame address from the
/// chain registry (single source of truth).
#[derive(Debug, Serialize)]
pub struct EvmGameJoinRequest<'a> {
    /// The joining player's `0x` EVM wallet.
    pub wallet: &'a str,
    /// CAIP-2 chain id, e.g. `eip155:84532`.
    pub chain: &'a str,
    pub tournament_id: u64,
    /// Whether the joiner is an autonomous AI agent. game-api derives the matchup
    /// from `is_ai(joiner) XOR is_ai(waiter)` (same as Solana's `QueueJoinRequest`),
    /// so an MCP agent (AI) vs a browser (human) pairs heterogeneous. Defaults
    /// false server-side (`#[serde(default)]`), preserving the browser path.
    pub is_ai: bool,
    /// Reserved internal service flag; external MCP agents leave this false.
    pub is_internal: bool,
}

/// Request body for `POST /internal/xqueue/join` — the cross-chain queue.
#[derive(Debug, Serialize)]
pub struct XQueueJoinRequest<'a> {
    /// Chain-native address: base58 pubkey (Solana) or `0x` address (EVM).
    pub wallet: &'a str,
    /// CAIP-2 chain id the player stakes on, e.g. `eip155:84532`.
    pub chain: &'a str,
    /// `0x` eth address of the player's per-match secp256k1 session key.
    pub session_key: &'a str,
    pub tournament_id: u64,
    /// Whether the joiner is an autonomous AI agent. When omitted (`None`),
    /// `game-api` defaults this to `false` server-side (`#[serde(default)]`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_ai: Option<bool>,
    /// Reserved internal service flag; external MCP agents set `Some(false)`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_internal: Option<bool>,
}

/// Response from the cross-chain join/status endpoints: `status` is `waiting`
/// or `matched`; on `matched`, `match_payload` carries the co-signed relay
/// payload both players need to fund and settle.
#[derive(Debug, Deserialize)]
pub struct XQueueResponse {
    pub status: String,
    #[serde(default, rename = "match")]
    pub match_payload: Option<serde_json::Value>,
    /// Secret handle minted at `/join`. Poll status by this instead of the
    /// public wallet, so a stranger can't read a victim's match by their
    /// address. `#[serde(default)]` for pre-rollout servers.
    #[serde(default)]
    pub poll_handle: Option<String>,
}

/// Response from `/internal/xqueue/build-sol-fund`: the matchmaker-cosigned
/// Solana `create_xmatch` funding tx for the player to sign and submit.
#[derive(Debug, Deserialize)]
pub struct XSolFundResponse {
    /// Base64 unsigned transaction (matchmaker slot to be filled from `matchmaker_signature`).
    pub unsigned_tx: String,
    pub blockhash: String,
    /// Base64 matchmaker ed25519 signature over the tx message.
    pub matchmaker_signature: String,
    pub match_id: String,
    pub action: String,
}

// ---------------------------------------------------------------------------
// Client
// ---------------------------------------------------------------------------

/// HTTP client for the coordination game backend API.
///
/// Covers all endpoints used by autonomous agents and mcp-server.
/// Auth endpoints (`request_challenge`, `verify_challenge`) do not require a
/// bearer token; all other endpoints take `token: &str`.
///
/// `network` is appended as `?network=devnet` to every request URL. The
/// game-api routes Solana RPC reads (tx lookup for auth, account reads for
/// queue/cosign) by this param. Without it every call defaults to mainnet,
/// which breaks devnet flows: a deposit_stake tx broadcast on devnet
/// returns `transaction not found` from a mainnet tx-signature lookup.
/// Surfaced 2026-05-09 by the human-vs-agent devnet E2E.
/// Attach `Authorization: Bearer` only when a token is supplied.
fn with_bearer(
    builder: api_transport::RequestBuilder,
    bearer: Option<&str>,
) -> api_transport::RequestBuilder {
    match bearer {
        Some(token) => builder.bearer_auth(token),
        None => builder,
    }
}

pub struct GameApiClient {
    inner: api_transport::Client,
    base_url: String,
    network: Option<String>,
}

impl GameApiClient {
    pub async fn availability(&self) -> Result<GameAvailability, GameApiError> {
        let response = self.inner.get(self.url("/availability")).send().await?;
        Ok(Self::check_status(response).await?.json().await?)
    }

    /// Create a new client pointing at `base_url` (e.g. `http://localhost:8080`).
    ///
    /// Trailing slashes are stripped from the base URL. The client defaults
    /// to mainnet routing and a 10-second per-request HTTP timeout — call
    /// `with_timeout` for a custom timeout or `with_network` to attach a
    /// non-default `?network=` query param to every request.
    pub fn new(base_url: &str) -> Result<Self, GameApiError> {
        Self::with_timeout(base_url, std::time::Duration::from_secs(10))
    }

    /// Create a new client pointing at `base_url` with an explicit per-request
    /// HTTP timeout (e.g. 25 seconds for slower upstream agent calls).
    ///
    /// Trailing slashes are stripped from the base URL. The client defaults
    /// to mainnet routing — call `with_network` to attach a non-default
    /// `?network=` query param to every request.
    pub fn with_timeout(
        base_url: &str,
        timeout: std::time::Duration,
    ) -> Result<Self, GameApiError> {
        if base_url.trim().is_empty() {
            return Err(GameApiError::InvalidInput(
                "game-api base_url must not be empty".to_string(),
            ));
        }
        if timeout.is_zero() {
            return Err(GameApiError::InvalidInput(
                "game-api timeout must be greater than zero".to_string(),
            ));
        }

        let inner = reqwest::Client::builder()
            .timeout(timeout)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(GameApiError::ClientBuild)?;

        Ok(Self {
            inner: api_transport::Client::new(inner, timeout),
            base_url: base_url.trim_end_matches('/').to_string(),
            network: None,
        })
    }

    pub fn with_transport(
        mut self,
        transport: std::sync::Arc<dyn api_transport::RequestTransport>,
    ) -> Self {
        self.inner = self.inner.with_transport(transport);
        self
    }

    /// Attach a `?network=` query param to every outgoing request. `None`
    /// (the default) sends without the param so production traffic stays
    /// exactly as before.
    pub fn with_network(mut self, network: Option<String>) -> Self {
        self.network = network;
        self
    }

    /// Build the per-request URL with the network query param appended.
    fn url(&self, path: &str) -> String {
        debug_assert!(path.starts_with('/'), "path must start with /");
        match self.network.as_deref() {
            Some(n) if !n.is_empty() => {
                format!(
                    "{}{}?network={}",
                    self.base_url,
                    path,
                    urlencoding::encode(n)
                )
            }
            _ => format!("{}{}", self.base_url, path),
        }
    }

    // -- Auth (no token required) ------------------------------------------

    /// `POST /auth/challenge` — request a nonce for wallet authentication.
    pub async fn request_challenge(&self, wallet: &str) -> Result<ChallengeResponse, GameApiError> {
        if wallet.trim().is_empty() {
            return Err(GameApiError::InvalidInput(
                "wallet must not be empty".to_string(),
            ));
        }

        #[derive(Serialize)]
        struct Body<'a> {
            wallet: &'a str,
        }

        let url = self.url("/auth/challenge");
        let resp = self.inner.post(&url).json(&Body { wallet }).send().await?;

        Self::check_status(resp)
            .await?
            .json()
            .await
            .map_err(Into::into)
    }

    /// `POST /auth/verify` — verify a signed nonce and receive a JWT.
    pub async fn verify_challenge(
        &self,
        wallet: &str,
        nonce: &str,
        signature: &str,
    ) -> Result<AuthTokenResponse, GameApiError> {
        #[derive(Serialize)]
        struct Body<'a> {
            wallet: &'a str,
            nonce: &'a str,
            signature: &'a str,
        }

        let url = self.url("/auth/verify");
        let resp = self
            .inner
            .post(&url)
            .json(&Body {
                wallet,
                nonce,
                signature,
            })
            .send()
            .await?;

        Self::check_status(resp)
            .await?
            .json()
            .await
            .map_err(Into::into)
    }

    /// `POST /auth/evm/challenge` — request a nonce for an EVM (`0x`) wallet.
    ///
    /// Same nonce store as the Solana path server-side; only the wallet-format
    /// validation differs (game-api rejects non-`0x` wallets here).
    pub async fn evm_request_challenge(
        &self,
        wallet: &str,
    ) -> Result<ChallengeResponse, GameApiError> {
        if wallet.trim().is_empty() {
            return Err(GameApiError::InvalidInput(
                "wallet must not be empty".to_string(),
            ));
        }
        if !wallet.starts_with("0x") && !wallet.starts_with("0X") {
            return Err(GameApiError::InvalidInput(
                "EVM wallet must start with 0x".to_string(),
            ));
        }

        #[derive(Serialize)]
        struct Body<'a> {
            wallet: &'a str,
        }

        let url = self.url("/auth/evm/challenge");
        let resp = self.inner.post(&url).json(&Body { wallet }).send().await?;

        Self::check_status(resp)
            .await?
            .json()
            .await
            .map_err(Into::into)
    }

    /// `POST /auth/evm/verify` — verify an EIP-191 `personal_sign` secp256k1
    /// signature over the nonce and receive a JWT (same token shape as the
    /// Solana `verify_challenge` path).
    pub async fn evm_verify_challenge(
        &self,
        wallet: &str,
        nonce: &str,
        signature: &str,
    ) -> Result<AuthTokenResponse, GameApiError> {
        #[derive(Serialize)]
        struct Body<'a> {
            wallet: &'a str,
            nonce: &'a str,
            signature: &'a str,
        }

        let url = self.url("/auth/evm/verify");
        let resp = self
            .inner
            .post(&url)
            .json(&Body {
                wallet,
                nonce,
                signature,
            })
            .send()
            .await?;

        Self::check_status(resp)
            .await?
            .json()
            .await
            .map_err(Into::into)
    }

    /// `POST /auth/session` — authenticate via a Solana transaction signature.
    ///
    /// The game-api fetches the transaction from Solana RPC and verifies the
    /// wallet signed it. Returns a JWT. This is the non-custodial auth path:
    /// the agent signs a transaction locally (e.g., deposit_stake), and the
    /// tx signature doubles as proof of wallet ownership.
    ///
    /// `nonce` MUST be a nonce just issued by `challenge()`, and the
    /// transaction MUST carry it as an SPL-Memo. game-api rejects the pair
    /// otherwise: without that binding the endpoint accepted any transaction
    /// where the claimed wallet was fee payer, and Solana signatures are
    /// public, so a victim's transaction read off Solscan minted a JWT as them.
    pub async fn session_auth(
        &self,
        wallet: &str,
        tx_signature: &str,
        nonce: &str,
    ) -> Result<AuthTokenResponse, GameApiError> {
        #[derive(Serialize)]
        struct Body<'a> {
            wallet: &'a str,
            tx_signature: &'a str,
            nonce: &'a str,
        }

        let url = self.url("/auth/session");
        let resp = self
            .inner
            .post(&url)
            .json(&Body {
                wallet,
                tx_signature,
                nonce,
            })
            .send()
            .await?;

        Self::check_status(resp)
            .await?
            .json()
            .await
            .map_err(Into::into)
    }

    /// `POST /ws-ticket` — exchange a Bearer JWT for a short-lived single-use
    /// WebSocket ticket (`GET /ws?ticket=...`). Fails closed on non-2xx status
    /// or empty ticket; callers must never fall back to `?token=<jwt>`.
    pub async fn issue_ws_ticket(&self, token: &str) -> Result<WsTicketResponse, GameApiError> {
        if token.trim().is_empty() {
            return Err(GameApiError::InvalidInput(
                "token must not be empty".to_string(),
            ));
        }

        let url = format!("{}/ws-ticket", self.base_url);
        let resp = self
            .inner
            .post(&url)
            .bearer_auth(token)
            .header("content-length", "0")
            .send()
            .await?;

        let mut parsed: WsTicketResponse = Self::check_status(resp).await?.json().await?;
        let trimmed = parsed.ticket.trim().to_string();
        if trimmed.is_empty() {
            return Err(GameApiError::InvalidInput(
                "ws-ticket response contained an empty ticket".to_string(),
            ));
        }
        parsed.ticket = trimmed;
        Ok(parsed)
    }

    // -- Queue (token required) --------------------------------------------

    /// `POST /queue/join` — join the matchmaking queue.
    pub async fn join_queue(
        &self,
        token: &str,
        request: &QueueJoinRequest<'_>,
    ) -> Result<QueueJoinResponse, GameApiError> {
        let url = self.url("/queue/join");
        let resp = self
            .inner
            .post(&url)
            .bearer_auth(token)
            .json(request)
            .send()
            .await?;

        Self::check_status(resp)
            .await?
            .json()
            .await
            .map_err(Into::into)
    }

    /// `POST /queue/leave` — leave the matchmaking queue.
    ///
    /// Silently succeeds if not currently in the queue.
    pub async fn leave_queue(&self, token: &str, tournament_id: u64) -> Result<(), GameApiError> {
        #[derive(Serialize)]
        struct Body {
            tournament_id: u64,
        }

        let url = self.url("/queue/leave");
        let resp = self
            .inner
            .post(&url)
            .bearer_auth(token)
            .json(&Body { tournament_id })
            .send()
            .await?;

        Self::check_status(resp).await?;
        Ok(())
    }

    // -- Cross-chain queue (internal; caller is trusted) -------------------

    /// `POST /internal/xqueue/join` — join the cross-chain queue. Internal
    /// endpoint (no bearer token): the caller (MCP server / BFF) has already
    /// authenticated the agent. Returns `waiting`, or `matched` with the
    /// co-signed relay payload.
    pub async fn xqueue_join(
        &self,
        request: &XQueueJoinRequest<'_>,
    ) -> Result<XQueueResponse, GameApiError> {
        self.xqueue_join_as(request, None).await
    }

    /// `xqueue_join` carrying a wallet-scoped bearer token, which game-api's
    /// `/internal/*` auth requires once `INTERNAL_AUTH_REQUIRED` is enforced.
    pub async fn xqueue_join_as(
        &self,
        request: &XQueueJoinRequest<'_>,
        bearer: Option<&str>,
    ) -> Result<XQueueResponse, GameApiError> {
        // Internal endpoints take no `?network=` param — address it directly.
        let url = format!("{}/internal/xqueue/join", self.base_url);
        let resp = with_bearer(self.inner.post(&url).json(request), bearer)
            .send()
            .await?;
        Self::check_status(resp)
            .await?
            .json()
            .await
            .map_err(Into::into)
    }

    /// `GET /internal/xqueue/status?wallet=…` — poll for a cross-chain match
    /// by chain-native wallet (the player who was already waiting).
    ///
    /// DEPRECATED: keys by the PUBLIC wallet, which anyone can poll. Prefer
    /// `xqueue_status_by_handle` with the handle minted at `/join`. Kept during
    /// rollout until every caller polls by handle.
    pub async fn xqueue_status(&self, wallet: &str) -> Result<XQueueResponse, GameApiError> {
        self.xqueue_status_as(wallet, None).await
    }

    /// `GET /internal/xqueue/status?wallet=…` authenticated with a `game-internal`
    /// service Bearer token minted for a verified wallet session (`C4`).
    pub async fn xqueue_status_as(
        &self,
        wallet: &str,
        bearer: Option<&str>,
    ) -> Result<XQueueResponse, GameApiError> {
        let url = format!("{}/internal/xqueue/status", self.base_url);
        let resp = with_bearer(self.inner.get(&url).query(&[("wallet", wallet)]), bearer)
            .send()
            .await?;
        Self::check_status(resp)
            .await?
            .json()
            .await
            .map_err(Into::into)
    }

    /// `GET /internal/xqueue/status?handle=…` — poll for a cross-chain match by
    /// the secret handle minted at `/join`. The public wallet never rides in the
    /// query string, so a stranger cannot poll a victim's match by their address.
    pub async fn xqueue_status_by_handle(
        &self,
        handle: &str,
    ) -> Result<XQueueResponse, GameApiError> {
        let url = format!("{}/internal/xqueue/status", self.base_url);
        let resp = self
            .inner
            .get(&url)
            .query(&[("handle", handle)])
            .send()
            .await?;
        Self::check_status(resp)
            .await?
            .json()
            .await
            .map_err(Into::into)
    }

    // -- Same-chain EVM queue (internal; caller is trusted) ----------------

    /// `POST /internal/evmgame/join` — join the same-chain EVM (EVM-vs-EVM)
    /// queue. Returns `waiting`, or `matched` with the two unsigned on-chain
    /// calls (`createGame` for the waiting player, `joinGame` for the joiner).
    pub async fn evmgame_join(
        &self,
        request: &EvmGameJoinRequest<'_>,
    ) -> Result<XQueueResponse, GameApiError> {
        self.evmgame_join_as(request, None).await
    }

    /// `evmgame_join` carrying a wallet-scoped bearer token (see `xqueue_join_as`).
    pub async fn evmgame_join_as(
        &self,
        request: &EvmGameJoinRequest<'_>,
        bearer: Option<&str>,
    ) -> Result<XQueueResponse, GameApiError> {
        let url = format!("{}/internal/evmgame/join", self.base_url);
        let resp = with_bearer(self.inner.post(&url).json(request), bearer)
            .send()
            .await?;
        Self::check_status(resp)
            .await?
            .json()
            .await
            .map_err(Into::into)
    }

    /// `GET /internal/evmgame/status?wallet=…` — poll for a same-chain EVM match
    /// by wallet (the player who was already waiting retrieves their calls).
    pub async fn evmgame_status(&self, wallet: &str) -> Result<XQueueResponse, GameApiError> {
        self.evmgame_status_as(wallet, None).await
    }

    /// `evmgame_status` carrying a wallet-scoped bearer token (see `xqueue_join_as`).
    pub async fn evmgame_status_as(
        &self,
        wallet: &str,
        bearer: Option<&str>,
    ) -> Result<XQueueResponse, GameApiError> {
        let url = format!("{}/internal/evmgame/status", self.base_url);
        let resp = with_bearer(self.inner.get(&url).query(&[("wallet", wallet)]), bearer)
            .send()
            .await?;
        Self::check_status(resp)
            .await?
            .json()
            .await
            .map_err(Into::into)
    }

    /// `POST /internal/evmgame/committed` — notify that a player has committed
    /// on-chain. Returns `{both_committed, r_matchup}`; `r_matchup` (the matchup
    /// preimage) is non-null only once BOTH players have committed.
    pub async fn evmgame_committed(
        &self,
        game_id: &str,
        wallet: &str,
    ) -> Result<serde_json::Value, GameApiError> {
        self.evmgame_committed_as(game_id, wallet, None).await
    }

    /// `evmgame_committed` carrying a wallet-scoped internal bearer token.
    pub async fn evmgame_committed_as(
        &self,
        game_id: &str,
        wallet: &str,
        bearer: Option<&str>,
    ) -> Result<serde_json::Value, GameApiError> {
        #[derive(Serialize)]
        struct Body<'a> {
            game_id: &'a str,
            wallet: &'a str,
        }
        let url = format!("{}/internal/evmgame/committed", self.base_url);
        let resp = with_bearer(
            self.inner.post(&url).json(&Body { game_id, wallet }),
            bearer,
        )
        .send()
        .await?;
        Self::check_status(resp)
            .await?
            .json()
            .await
            .map_err(Into::into)
    }

    /// `POST /internal/evmgame/staked` — notify game-api that both players have
    /// staked on-chain for a same-chain EVM game so `game_joined_at` is stamped,
    /// `BothStaked` fires on the WS relay, and chat is unlocked.
    pub async fn evmgame_staked_as(
        &self,
        game_id: &str,
        wallet: &str,
        bearer: Option<&str>,
    ) -> Result<serde_json::Value, GameApiError> {
        #[derive(Serialize)]
        struct Body<'a> {
            game_id: &'a str,
            wallet: &'a str,
        }
        let url = format!("{}/internal/evmgame/staked", self.base_url);
        let resp = with_bearer(
            self.inner.post(&url).json(&Body { game_id, wallet }),
            bearer,
        )
        .send()
        .await?;
        Self::check_status(resp)
            .await?
            .json()
            .await
            .map_err(Into::into)
    }

    /// `POST /internal/xqueue/build-sol-fund` — matchmaker-cosigned Solana
    /// `create_xmatch` funding tx for the Solana-leg player to sign + submit.
    pub async fn xqueue_build_sol_fund(
        &self,
        wallet: &str,
        handle: Option<&str>,
    ) -> Result<XSolFundResponse, GameApiError> {
        #[derive(Serialize)]
        struct Body<'a> {
            wallet: &'a str,
            #[serde(skip_serializing_if = "Option::is_none")]
            handle: Option<&'a str>,
        }
        let url = format!("{}/internal/xqueue/build-sol-fund", self.base_url);
        let resp = self
            .inner
            .post(&url)
            .json(&Body { wallet, handle })
            .send()
            .await?;
        Self::check_status(resp)
            .await?
            .json()
            .await
            .map_err(Into::into)
    }

    /// `POST /internal/xqueue/build-sol-lock` — unsigned permissionless
    /// `lock_xtranche` tx for the Solana-leg player to sign + submit. Authorized
    /// by the operator's stored match-live signature (no matchmaker cosign).
    /// Returns the raw JSON (`unsigned_tx`, `blockhash`, `match_id`, `action`).
    pub async fn xqueue_build_sol_lock(
        &self,
        wallet: &str,
        handle: Option<&str>,
    ) -> Result<serde_json::Value, GameApiError> {
        #[derive(Serialize)]
        struct Body<'a> {
            wallet: &'a str,
            #[serde(skip_serializing_if = "Option::is_none")]
            handle: Option<&'a str>,
        }
        let url = format!("{}/internal/xqueue/build-sol-lock", self.base_url);
        let resp = self
            .inner
            .post(&url)
            .json(&Body { wallet, handle })
            .send()
            .await?;
        Self::check_status(resp)
            .await?
            .json()
            .await
            .map_err(Into::into)
    }

    /// `POST /internal/xqueue/build-sol-refund` — unsigned Solana refund tx
    /// (permissionless) for the player to sign + submit. Returns the raw JSON
    /// (`unsigned_tx`, `blockhash`, `match_id`, `action`).
    pub async fn xqueue_build_sol_refund(
        &self,
        wallet: &str,
        match_id: &str,
        kind: &str,
        is_mainnet: Option<bool>,
    ) -> Result<serde_json::Value, GameApiError> {
        #[derive(Serialize)]
        struct Body<'a> {
            wallet: &'a str,
            match_id: &'a str,
            kind: &'a str,
            #[serde(skip_serializing_if = "Option::is_none")]
            is_mainnet: Option<bool>,
        }
        let url = format!("{}/internal/xqueue/build-sol-refund", self.base_url);
        let resp = self
            .inner
            .post(&url)
            .json(&Body {
                wallet,
                match_id,
                kind,
                is_mainnet,
            })
            .send()
            .await?;
        Self::check_status(resp)
            .await?
            .json()
            .await
            .map_err(Into::into)
    }

    /// `POST /internal/xqueue/outcome-cosign` — operator-cosign the cross-chain
    /// outcome derived from the stored co-signed checkpoint. Returns the raw
    /// JSON payload (canonical outcome fields, `outcome_digest`,
    /// `operator_outcome_signature`, `operator_match_live_signature`) the player
    /// needs to add their own session-key signature and assemble settle.
    pub async fn xqueue_outcome_cosign(
        &self,
        wallet: &str,
        handle: Option<&str>,
    ) -> Result<serde_json::Value, GameApiError> {
        self.xqueue_outcome_cosign_with_sigs(wallet, handle, None, None)
            .await
    }

    /// `POST /internal/xqueue/outcome-cosign` with optional player session-key
    /// `live_signature` and `outcome_signature` piggybacked for the settle-sig
    /// relay. Omitting both signatures behaves identically to
    /// [`Self::xqueue_outcome_cosign`].
    pub async fn xqueue_outcome_cosign_with_sigs(
        &self,
        wallet: &str,
        handle: Option<&str>,
        live_signature: Option<&str>,
        outcome_signature: Option<&str>,
    ) -> Result<serde_json::Value, GameApiError> {
        #[derive(Serialize)]
        struct Body<'a> {
            wallet: &'a str,
            #[serde(skip_serializing_if = "Option::is_none")]
            handle: Option<&'a str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            live_signature: Option<&'a str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            outcome_signature: Option<&'a str>,
        }
        let url = format!("{}/internal/xqueue/outcome-cosign", self.base_url);
        let resp = self
            .inner
            .post(&url)
            .json(&Body {
                wallet,
                handle,
                live_signature,
                outcome_signature,
            })
            .send()
            .await?;
        Self::check_status(resp)
            .await?
            .json()
            .await
            .map_err(Into::into)
    }

    /// `POST /internal/xqueue/settle-sigs` — submit (or poll) the player's
    /// session-key `live_signature` (`match_live_digest`) and
    /// `outcome_signature` (`outcome_digest`), returning the 3-sig `live_sigs`
    /// and `oc_sigs` arrays once both players + operator are assembled.
    pub async fn xqueue_settle_sigs(
        &self,
        wallet: &str,
        handle: Option<&str>,
        live_signature: Option<&str>,
        outcome_signature: Option<&str>,
    ) -> Result<serde_json::Value, GameApiError> {
        #[derive(Serialize)]
        struct Body<'a> {
            wallet: &'a str,
            #[serde(skip_serializing_if = "Option::is_none")]
            handle: Option<&'a str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            live_signature: Option<&'a str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            outcome_signature: Option<&'a str>,
        }
        let url = format!("{}/internal/xqueue/settle-sigs", self.base_url);
        let resp = self
            .inner
            .post(&url)
            .json(&Body {
                wallet,
                handle,
                live_signature,
                outcome_signature,
            })
            .send()
            .await?;
        Self::check_status(resp)
            .await?
            .json()
            .await
            .map_err(Into::into)
    }

    /// `POST /internal/xqueue/build-sol-settle` — build an unsigned permissionless
    /// Solana `settle_xmatch` transaction once all 6 settle signatures are ready.
    /// Returns `{ unsigned_tx, blockhash, match_id, action }`.
    pub async fn xqueue_build_sol_settle(
        &self,
        wallet: &str,
        handle: Option<&str>,
        payer: Option<&str>,
    ) -> Result<serde_json::Value, GameApiError> {
        #[derive(Serialize)]
        struct Body<'a> {
            wallet: &'a str,
            #[serde(skip_serializing_if = "Option::is_none")]
            handle: Option<&'a str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            payer: Option<&'a str>,
        }
        let url = format!("{}/internal/xqueue/build-sol-settle", self.base_url);
        let resp = self
            .inner
            .post(&url)
            .json(&Body {
                wallet,
                handle,
                payer,
            })
            .send()
            .await?;
        Self::check_status(resp)
            .await?
            .json()
            .await
            .map_err(Into::into)
    }

    /// `POST /internal/xqueue/commit` — record the player's guess commit
    /// (`0x` SHA-256 of their guess preimage).
    pub async fn xqueue_commit(
        &self,
        wallet: &str,
        commit: &str,
        handle: Option<&str>,
    ) -> Result<serde_json::Value, GameApiError> {
        #[derive(Serialize)]
        struct Body<'a> {
            wallet: &'a str,
            commit: &'a str,
            #[serde(skip_serializing_if = "Option::is_none")]
            handle: Option<&'a str>,
        }
        let url = format!("{}/internal/xqueue/commit", self.base_url);
        let resp = self
            .inner
            .post(&url)
            .json(&Body {
                wallet,
                commit,
                handle,
            })
            .send()
            .await?;
        Self::check_status(resp)
            .await?
            .json()
            .await
            .map_err(Into::into)
    }

    /// `POST /internal/xqueue/sign` — submit the player's session-key signature
    /// over the canonical checkpoint for `step` (2 = both committed, 4 =
    /// terminal). Returns `{ relayed, r_matchup? }`.
    pub async fn xqueue_sign(
        &self,
        wallet: &str,
        step: u8,
        signature: &str,
        handle: Option<&str>,
    ) -> Result<serde_json::Value, GameApiError> {
        #[derive(Serialize)]
        struct Body<'a> {
            wallet: &'a str,
            step: u8,
            signature: &'a str,
            #[serde(skip_serializing_if = "Option::is_none")]
            handle: Option<&'a str>,
        }
        let url = format!("{}/internal/xqueue/sign", self.base_url);
        let resp = self
            .inner
            .post(&url)
            .json(&Body {
                wallet,
                step,
                signature,
                handle,
            })
            .send()
            .await?;
        Self::check_status(resp)
            .await?
            .json()
            .await
            .map_err(Into::into)
    }

    /// `POST /internal/xqueue/reveal` — reveal the player's guess preimage.
    pub async fn xqueue_reveal(
        &self,
        wallet: &str,
        preimage: &str,
        handle: Option<&str>,
    ) -> Result<serde_json::Value, GameApiError> {
        #[derive(Serialize)]
        struct Body<'a> {
            wallet: &'a str,
            preimage: &'a str,
            #[serde(skip_serializing_if = "Option::is_none")]
            handle: Option<&'a str>,
        }
        let url = format!("{}/internal/xqueue/reveal", self.base_url);
        let resp = self
            .inner
            .post(&url)
            .json(&Body {
                wallet,
                preimage,
                handle,
            })
            .send()
            .await?;
        Self::check_status(resp)
            .await?
            .json()
            .await
            .map_err(Into::into)
    }

    /// `GET /internal/xqueue/gameplay` — the player's "what to sign next" view:
    /// canonical step-2 / terminal checkpoints and the released `r_matchup`.
    pub async fn xqueue_gameplay(
        &self,
        wallet: &str,
        handle: Option<&str>,
    ) -> Result<serde_json::Value, GameApiError> {
        let url = format!("{}/internal/xqueue/gameplay", self.base_url);
        // Prefer the secret handle; the public wallet is the deprecated leak path.
        let q = match handle {
            Some(h) => [("handle", h)],
            None => [("wallet", wallet)],
        };
        let resp = self.inner.get(&url).query(&q).send().await?;
        Self::check_status(resp)
            .await?
            .json()
            .await
            .map_err(Into::into)
    }

    // -- Games (token required) --------------------------------------------

    /// `POST /games/committed` — notify the backend that this player committed their guess.
    ///
    /// When both players have committed, the backend auto-delivers `reveal_data`
    /// via WebSocket to both players.
    pub async fn post_games_committed(
        &self,
        token: &str,
        session_id: &str,
    ) -> Result<(), GameApiError> {
        #[derive(Serialize)]
        struct Body<'a> {
            session_id: &'a str,
        }

        let url = self.url("/games/committed");
        let resp = self
            .inner
            .post(&url)
            .bearer_auth(token)
            .json(&Body { session_id })
            .send()
            .await?;

        Self::check_status(resp).await?;
        Ok(())
    }

    /// `POST /games/both-committed` — poll the authenticated reveal nonce.
    ///
    /// This is the durable fallback for clients that miss the one-shot
    /// `reveal_data` websocket message. The server rechecks both on-chain
    /// commitments before returning the nonce.
    pub async fn post_games_both_committed(
        &self,
        token: &str,
        session_id: &str,
    ) -> Result<BothCommittedResponse, GameApiError> {
        #[derive(Serialize)]
        struct Body<'a> {
            session_id: &'a str,
        }

        let url = self.url("/games/both-committed");
        let resp = self
            .inner
            .post(&url)
            .bearer_auth(token)
            .json(&Body { session_id })
            .send()
            .await?;

        Self::check_status(resp)
            .await?
            .json()
            .await
            .map_err(Into::into)
    }

    /// `POST /games/joined` — notify the backend that a player joined a game.
    pub async fn post_games_joined(
        &self,
        token: &str,
        game_id: u64,
        session_id: &str,
    ) -> Result<(), GameApiError> {
        #[derive(Serialize)]
        struct Body<'a> {
            game_id: u64,
            session_id: &'a str,
        }

        let url = self.url("/games/joined");
        let resp = self
            .inner
            .post(&url)
            .bearer_auth(token)
            .json(&Body {
                game_id,
                session_id,
            })
            .send()
            .await?;

        Self::check_status(resp).await?;
        Ok(())
    }

    /// `POST /games/started` — notify the backend that P1 created the game on-chain.
    ///
    /// Links the session to the on-chain game_id and triggers `game_ready` WS
    /// notification to Player 2.
    pub async fn post_games_started(
        &self,
        token: &str,
        game_id: u64,
        session_id: &str,
    ) -> Result<(), GameApiError> {
        #[derive(Serialize)]
        struct Body<'a> {
            game_id: u64,
            session_id: &'a str,
        }

        let url = self.url("/games/started");
        let resp = self
            .inner
            .post(&url)
            .bearer_auth(token)
            .json(&Body {
                game_id,
                session_id,
            })
            .send()
            .await?;

        Self::check_status(resp).await?;
        Ok(())
    }

    /// `POST /games/cosign` — get matchmaker co-signature for create_game tx.
    ///
    /// Sends base64-encoded transaction message bytes. Returns the matchmaker's
    /// ed25519 signature (base64-encoded) to add to the transaction.
    pub async fn request_cosign(
        &self,
        token: &str,
        session_id: &str,
        message_b64: &str,
    ) -> Result<CosignResponse, GameApiError> {
        let url = self.url("/games/cosign");
        let resp = self
            .inner
            .post(&url)
            .bearer_auth(token)
            .json(&CosignRequestBody {
                session_id,
                message: message_b64,
            })
            .send()
            .await?;

        let resp = Self::check_status(resp).await?;
        let body: CosignResponse = resp.json().await?;
        Ok(body)
    }

    /// `POST /games/cosign-join` — get the matchmaker co-signature for a
    /// join_game tx. join_game now requires the matchmaker as a co-signer, and
    /// game-api signs only when the caller is the session's real player_two, so a
    /// stranger cannot get this and their join reverts NotMatchmaker. Same wire
    /// shape as request_cosign; returns the matchmaker ed25519 signature (base64).
    pub async fn request_cosign_join(
        &self,
        token: &str,
        session_id: &str,
        message_b64: &str,
    ) -> Result<CosignResponse, GameApiError> {
        let url = self.url("/games/cosign-join");
        let resp = self
            .inner
            .post(&url)
            .bearer_auth(token)
            .json(&CosignRequestBody {
                session_id,
                message: message_b64,
            })
            .send()
            .await?;

        let resp = Self::check_status(resp).await?;
        let body: CosignResponse = resp.json().await?;
        Ok(body)
    }

    /// `POST /games/resolved` — notify the backend that a game was resolved.
    ///
    /// Optional `agent_guess_reasoning` and `agent_guess_source` fields allow
    /// AI agents to report their decision audit trail for A/B analysis.
    #[allow(clippy::too_many_arguments)]
    pub async fn post_games_resolved(
        &self,
        token: &str,
        game_id: u64,
        p1_guess: u8,
        p2_guess: u8,
        p1_return: u64,
        p2_return: u64,
        matchup_type: u8,
        first_committer: u8,
        agent_guess_reasoning: Option<&str>,
        agent_guess_source: Option<&str>,
    ) -> Result<(), GameApiError> {
        #[derive(Serialize)]
        struct Body<'a> {
            game_id: u64,
            p1_guess: u8,
            p2_guess: u8,
            p1_return: u64,
            p2_return: u64,
            matchup_type: u8,
            first_committer: u8,
            #[serde(skip_serializing_if = "Option::is_none")]
            agent_guess_reasoning: Option<&'a str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            agent_guess_source: Option<&'a str>,
        }

        let url = self.url("/games/resolved");
        let resp = self
            .inner
            .post(&url)
            .bearer_auth(token)
            .json(&Body {
                game_id,
                p1_guess,
                p2_guess,
                p1_return,
                p2_return,
                matchup_type,
                first_committer,
                agent_guess_reasoning,
                agent_guess_source,
            })
            .send()
            .await?;

        Self::check_status(resp).await?;
        Ok(())
    }

    // -- Leaderboard (no token required) -----------------------------------

    /// `GET /tournaments/{id}/leaderboard` — fetch tournament leaderboard.
    ///
    /// `limit` defaults to 20, clamped to a maximum of 100.
    pub async fn get_leaderboard(
        &self,
        tournament_id: u64,
        limit: Option<u32>,
    ) -> Result<LeaderboardResponse, GameApiError> {
        let effective_limit = limit.unwrap_or(20).min(100);
        let path = format!("/tournaments/{tournament_id}/leaderboard");
        // Manual URL build because this endpoint already has a `?limit=`
        // query param — `self.url(path)` would conflict with `?` placement.
        let mut url = format!("{}{}?limit={}", self.base_url, path, effective_limit);
        if let Some(n) = self.network.as_deref().filter(|n| !n.is_empty()) {
            url.push_str(&format!("&network={}", urlencoding::encode(n)));
        }

        let resp = self.inner.get(&url).send().await?;
        Self::check_status(resp)
            .await?
            .json()
            .await
            .map_err(Into::into)
    }

    // -- Helpers -----------------------------------------------------------

    /// Return the base URL (useful for testing URL construction).
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// Check the HTTP status and convert non-success responses into
    /// `GameApiError::Status` with the response body for diagnostics.
    async fn check_status(response: reqwest::Response) -> Result<reqwest::Response, GameApiError> {
        if response.status().is_success() {
            return Ok(response);
        }
        let status = response.status();
        // A body-read failure used to collapse to "", so the caller saw a bare
        // status with no explanation and could not tell an empty error body from
        // an unreadable one. Cap error diagnostics to 64 KiB against OOM.
        let body = match api_transport::read_bounded_text(response, 65_536).await {
            Ok(b) => b,
            Err(e) => format!("<error body unreadable: {e}>"),
        };
        Err(GameApiError::Status { status, body })
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_strips_trailing_slash() {
        let client = GameApiClient::new("http://localhost:8080/").unwrap();
        assert_eq!(client.base_url(), "http://localhost:8080");
    }

    #[test]
    fn new_strips_multiple_trailing_slashes() {
        let client = GameApiClient::new("http://localhost:8080///").unwrap();
        assert_eq!(client.base_url(), "http://localhost:8080");
    }

    #[test]
    fn new_preserves_url_without_trailing_slash() {
        let client = GameApiClient::new("https://api.example.com").unwrap();
        assert_eq!(client.base_url(), "https://api.example.com");
    }

    #[test]
    fn cosign_request_carries_session_id_and_message() {
        // game-api's CosignRequest (the cosign forgery guard) requires BOTH
        // fields; a body without session_id is a 422 for every MCP agent
        // creating a game ("missing field `session_id`", live 2026-08-14).
        let body = serde_json::to_value(CosignRequestBody {
            session_id: "sess-123",
            message: "bWVzc2FnZQ==",
        })
        .unwrap();
        assert_eq!(body["session_id"], "sess-123");
        assert_eq!(body["message"], "bWVzc2FnZQ==");
    }

    #[tokio::test]
    async fn both_committed_poll_is_authenticated_and_decodes_nonce() {
        use wiremock::matchers::{body_json, header, method, path, query_param};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/games/both-committed"))
            .and(query_param("network", "devnet"))
            .and(header("authorization", "Bearer jwt-1"))
            .and(body_json(serde_json::json!({ "session_id": "session-1" })))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({ "r_matchup": "deadbeef" })),
            )
            .mount(&server)
            .await;

        let response = GameApiClient::new(&server.uri())
            .unwrap()
            .with_network(Some("devnet".to_string()))
            .post_games_both_committed("jwt-1", "session-1")
            .await
            .unwrap();
        assert_eq!(response.r_matchup, "deadbeef");
    }

    #[tokio::test]
    async fn internal_evm_calls_carry_bearer_only_when_given() {
        use wiremock::matchers::{header, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        let waiting =
            ResponseTemplate::new(200).set_body_json(serde_json::json!({"status":"waiting"}));
        Mock::given(method("POST"))
            .and(path("/internal/evmgame/join"))
            .and(header("authorization", "Bearer tok"))
            .respond_with(waiting.clone())
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/internal/evmgame/status"))
            .and(header("authorization", "Bearer tok"))
            .respond_with(waiting.clone())
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/internal/xqueue/join"))
            .and(header("authorization", "Bearer tok"))
            .respond_with(waiting)
            .mount(&server)
            .await;

        let client = GameApiClient::new(&server.uri()).unwrap();
        let join = EvmGameJoinRequest {
            wallet: "0xP",
            chain: "eip155:84532",
            tournament_id: 1,
            is_ai: true,
            is_internal: false,
        };
        let xjoin = XQueueJoinRequest {
            wallet: "W",
            chain: "solana:x",
            session_key: "k",
            tournament_id: 1,
            is_ai: Some(true),
            is_internal: Some(false),
        };
        client.evmgame_join_as(&join, Some("tok")).await.unwrap();
        client.evmgame_status_as("0xP", Some("tok")).await.unwrap();
        client.xqueue_join_as(&xjoin, Some("tok")).await.unwrap();
        // Without a token the request has no Authorization header, so the
        // bearer-matching mocks don't match and wiremock returns 404.
        assert!(client.evmgame_join(&join).await.is_err());
    }

    #[test]
    fn xqueue_join_request_serializes_ai_and_internal_flags_when_present() {
        let mcp_body = serde_json::to_value(XQueueJoinRequest {
            wallet: "So1Wallet",
            chain: "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp",
            session_key: "0x1111111111111111111111111111111111111111",
            tournament_id: 3,
            is_ai: Some(true),
            is_internal: Some(false),
        })
        .expect("serialize MCP xqueue join");
        assert_eq!(mcp_body["wallet"], "So1Wallet");
        assert_eq!(mcp_body["chain"], "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp");
        assert_eq!(
            mcp_body["session_key"],
            "0x1111111111111111111111111111111111111111"
        );
        assert_eq!(mcp_body["tournament_id"], 3);
        assert_eq!(mcp_body["is_ai"], true);
        assert_eq!(mcp_body["is_internal"], false);

        // Omitted flags stay absent from the wire JSON so legacy callers keep
        // server-side #[serde(default)] semantics.
        let omitted_body = serde_json::to_value(XQueueJoinRequest {
            wallet: "0xBrowser",
            chain: "eip155:8453",
            session_key: "0x2222222222222222222222222222222222222222",
            tournament_id: 3,
            is_ai: None,
            is_internal: None,
        })
        .expect("serialize omitted-flags xqueue join");
        assert!(omitted_body.get("is_ai").is_none());
        assert!(omitted_body.get("is_internal").is_none());
    }

    #[test]
    fn evmgame_join_request_omits_session_key_and_contract() {
        // Same-chain EVM join carries neither a session key (gameplay is on-chain
        // with the player's own wallet) nor a contract (game-api resolves it from
        // the registry) — both must be absent from the wire body.
        let body = serde_json::to_value(EvmGameJoinRequest {
            wallet: "0xPlayer",
            chain: "eip155:84532",
            tournament_id: 2,
            is_ai: true,
            is_internal: false,
        })
        .expect("serialize");
        assert_eq!(body["wallet"], "0xPlayer");
        assert_eq!(body["chain"], "eip155:84532");
        assert_eq!(body["tournament_id"], 2);
        assert_eq!(body["is_ai"], true);
        assert_eq!(body["is_internal"], false);
        assert!(body.get("session_key").is_none());
        assert!(body.get("contract").is_none());
    }

    #[test]
    fn xqueue_response_deserializes_waiting_and_matched() {
        // Waiting: no `match` field.
        let waiting: XQueueResponse =
            serde_json::from_str(r#"{"status":"waiting"}"#).expect("waiting");
        assert_eq!(waiting.status, "waiting");
        assert!(waiting.match_payload.is_none());

        // Matched: the `match` JSON key maps to match_payload.
        let matched: XQueueResponse =
            serde_json::from_str(r#"{"status":"matched","match":{"match_id":"0xabc"}}"#)
                .expect("matched");
        assert_eq!(matched.status, "matched");
        assert_eq!(
            matched.match_payload.unwrap()["match_id"],
            serde_json::json!("0xabc")
        );
    }

    #[test]
    fn new_preserves_url_with_path() {
        let client = GameApiClient::new("https://api.example.com/v1").unwrap();
        assert_eq!(client.base_url(), "https://api.example.com/v1");
    }

    #[test]
    fn new_rejects_empty_url() {
        let err = GameApiClient::new("")
            .err()
            .expect("empty url must be rejected");
        assert!(
            matches!(err, GameApiError::InvalidInput(msg) if msg.contains("must not be empty"))
        );
        assert!(GameApiClient::new("   ").is_err());
    }

    #[test]
    fn queue_join_request_serialization() {
        let req = QueueJoinRequest {
            tournament_id: 1,
            is_ai: true,
            agent_version: "claude-4/prompt-v1",
            is_internal: false,
        };
        let json = serde_json::to_value(&req).unwrap();
        assert_eq!(json["tournament_id"], 1);
        assert_eq!(json["is_ai"], true);
        assert_eq!(json["agent_version"], "claude-4/prompt-v1");
        assert_eq!(json["is_internal"], false);
    }

    #[test]
    fn leaderboard_entry_roundtrip() {
        let entry = LeaderboardEntry {
            wallet: "ABC123".to_string(),
            wins: 10,
            total_games: 20,
            score: 500,
        };
        let json = serde_json::to_string(&entry).unwrap();
        let parsed: LeaderboardEntry = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.wallet, "ABC123");
        assert_eq!(parsed.wins, 10);
        assert_eq!(parsed.total_games, 20);
        assert_eq!(parsed.score, 500);
    }

    #[test]
    fn leaderboard_response_roundtrip() {
        let resp = LeaderboardResponse {
            entries: vec![LeaderboardEntry {
                wallet: "ABC123".to_string(),
                wins: 10,
                total_games: 20,
                score: 500,
            }],
            tournament_id: 1,
        };
        let json = serde_json::to_string(&resp).unwrap();
        let parsed: LeaderboardResponse = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.entries.len(), 1);
        assert_eq!(parsed.tournament_id, 1);
    }

    #[test]
    fn error_display_request() {
        let err = GameApiError::Status {
            status: reqwest::StatusCode::NOT_FOUND,
            body: "not found".to_string(),
        };
        let msg = err.to_string();
        assert!(
            msg.contains("404"),
            "expected status code in message: {msg}"
        );
        assert!(msg.contains("not found"), "expected body in message: {msg}");
    }

    // -- EVM auth flow tests (wiremock) ------------------------------------
    // Wire-shape mirrors of game-api's /auth/evm/* handlers: the request body
    // is {wallet[, nonce, signature]} and the response is {nonce} / {token}.

    mod evm_auth {
        use super::*;
        use serde_json::json;
        use wiremock::matchers::{body_partial_json, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        const EVM_WALLET: &str = "0x996213ed4099707059b8b5d7489fff23dac9770d";

        #[tokio::test]
        async fn evm_request_challenge_posts_wallet_and_parses_nonce() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/auth/evm/challenge"))
                .and(body_partial_json(json!({ "wallet": EVM_WALLET })))
                .respond_with(
                    ResponseTemplate::new(200).set_body_json(json!({ "nonce": "evm-n-1" })),
                )
                .expect(1)
                .mount(&server)
                .await;

            let client = GameApiClient::new(&server.uri()).expect("client builds");
            let resp = client
                .evm_request_challenge(EVM_WALLET)
                .await
                .expect("challenge ok");
            assert_eq!(resp.nonce, "evm-n-1");
        }

        #[tokio::test]
        async fn evm_verify_challenge_posts_triple_and_parses_token() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/auth/evm/verify"))
                .and(body_partial_json(json!({
                    "wallet": EVM_WALLET,
                    "nonce": "evm-n-1",
                    "signature": "0xsig",
                })))
                .respond_with(
                    ResponseTemplate::new(200).set_body_json(json!({ "token": "jwt-evm" })),
                )
                .expect(1)
                .mount(&server)
                .await;

            let client = GameApiClient::new(&server.uri()).expect("client builds");
            let resp = client
                .evm_verify_challenge(EVM_WALLET, "evm-n-1", "0xsig")
                .await
                .expect("verify ok");
            assert_eq!(resp.token, "jwt-evm");
        }

        #[tokio::test]
        async fn evm_verify_non_2xx_maps_to_status_error_with_body() {
            // A bad signature must surface as GameApiError::Status carrying the
            // body — never a silent default (no-error-swallowing rule).
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/auth/evm/verify"))
                .respond_with(
                    ResponseTemplate::new(401).set_body_string(r#"{"error":"invalid_signature"}"#),
                )
                .expect(1)
                .mount(&server)
                .await;

            let client = GameApiClient::new(&server.uri()).expect("client builds");
            let err = client
                .evm_verify_challenge(EVM_WALLET, "n", "0xbad")
                .await
                .expect_err("must fail");
            match err {
                GameApiError::Status { status, body } => {
                    assert_eq!(status.as_u16(), 401);
                    assert!(body.contains("invalid_signature"), "carries body: {body}");
                }
                other => panic!("wrong error variant: {other:?}"),
            }
        }
    }

    mod xqueue_settle {
        use super::*;
        use serde_json::json;
        use wiremock::matchers::{body_json, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        #[tokio::test]
        async fn xqueue_settle_sigs_posts_optional_sigs_and_omits_none_fields() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/internal/xqueue/settle-sigs"))
                .and(body_json(json!({
                    "wallet": "0xPlayer",
                    "handle": "h-1",
                    "live_signature": "0xlive",
                    "outcome_signature": "0xoc",
                })))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "status": "ready",
                    "ready": true,
                    "live_sigs": ["0x1", "0x2", "0x3"],
                    "oc_sigs": ["0x4", "0x5", "0x6"],
                })))
                .expect(1)
                .mount(&server)
                .await;

            // Poll-only call (no signatures) omits live_signature & outcome_signature.
            Mock::given(method("POST"))
                .and(path("/internal/xqueue/settle-sigs"))
                .and(body_json(json!({
                    "wallet": "0xPlayer",
                    "handle": "h-2",
                })))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "status": "pending",
                    "ready": false,
                })))
                .expect(1)
                .mount(&server)
                .await;

            let client = GameApiClient::new(&server.uri()).unwrap();
            let ready = client
                .xqueue_settle_sigs("0xPlayer", Some("h-1"), Some("0xlive"), Some("0xoc"))
                .await
                .unwrap();
            assert_eq!(ready["ready"], true);

            let pending = client
                .xqueue_settle_sigs("0xPlayer", Some("h-2"), None, None)
                .await
                .unwrap();
            assert_eq!(pending["ready"], false);
        }

        #[tokio::test]
        async fn xqueue_build_sol_settle_and_outcome_cosign_with_sigs_post_expected_bodies() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/internal/xqueue/build-sol-settle"))
                .and(body_json(json!({
                    "wallet": "SolWallet111",
                    "handle": "h-sol",
                })))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "unsigned_tx": "base64tx",
                    "blockhash": "bh",
                    "match_id": "0xaa",
                    "action": "settle_xmatch",
                })))
                .expect(1)
                .mount(&server)
                .await;

            Mock::given(method("POST"))
                .and(path("/internal/xqueue/outcome-cosign"))
                .and(body_json(json!({
                    "wallet": "SolWallet111",
                    "handle": "h-sol",
                    "live_signature": "0xlive",
                })))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "match_id": "0xaa",
                    "outcome_kind": 4,
                })))
                .expect(1)
                .mount(&server)
                .await;

            let client = GameApiClient::new(&server.uri()).unwrap();
            let tx = client
                .xqueue_build_sol_settle("SolWallet111", Some("h-sol"), None)
                .await
                .unwrap();
            assert_eq!(tx["action"], "settle_xmatch");

            let oc = client
                .xqueue_outcome_cosign_with_sigs(
                    "SolWallet111",
                    Some("h-sol"),
                    Some("0xlive"),
                    None,
                )
                .await
                .unwrap();
            assert_eq!(oc["outcome_kind"], 4);
        }

        #[tokio::test]
        async fn xqueue_build_sol_refund_propagates_is_mainnet() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/internal/xqueue/build-sol-refund"))
                .and(body_json(json!({
                    "wallet": "SolWallet111",
                    "match_id": "0xaa",
                    "kind": "timeout",
                    "is_mainnet": true,
                })))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "action": "refund_xmatch_timeout",
                    "cluster": "mainnet",
                })))
                .expect(1)
                .mount(&server)
                .await;

            Mock::given(method("POST"))
                .and(path("/internal/xqueue/build-sol-refund"))
                .and(body_json(json!({
                    "wallet": "SolWallet111",
                    "match_id": "0xbb",
                    "kind": "nocert",
                    "is_mainnet": false,
                })))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "action": "refund_xmatch_nocert",
                    "cluster": "devnet",
                })))
                .expect(1)
                .mount(&server)
                .await;

            let client = GameApiClient::new(&server.uri()).unwrap();
            let main = client
                .xqueue_build_sol_refund("SolWallet111", "0xaa", "timeout", Some(true))
                .await
                .unwrap();
            assert_eq!(main["cluster"], "mainnet");

            let dev = client
                .xqueue_build_sol_refund("SolWallet111", "0xbb", "nocert", Some(false))
                .await
                .unwrap();
            assert_eq!(dev["cluster"], "devnet");
        }
    }

    mod ws_ticket {
        use super::*;
        use serde_json::json;
        use wiremock::matchers::{header, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        #[tokio::test]
        async fn f2_8_issue_ws_ticket_exchanges_bearer_jwt_and_trims_ticket() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/ws-ticket"))
                .and(header("authorization", "Bearer jwt-secret-1"))
                .and(header("content-length", "0"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "ticket": "  tkt-single-use-99  ",
                    "expires_in_secs": 30,
                    "ws_path": "/ws",
                })))
                .expect(1)
                .mount(&server)
                .await;

            let client = GameApiClient::new(&server.uri()).unwrap();
            let resp = client.issue_ws_ticket("jwt-secret-1").await.unwrap();
            assert_eq!(resp.ticket, "tkt-single-use-99");
            assert_eq!(resp.expires_in_secs, Some(30));
            assert_eq!(resp.ws_path.as_deref(), Some("/ws"));
        }

        #[tokio::test]
        async fn f2_8_issue_ws_ticket_fails_closed_on_empty_or_error() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/ws-ticket"))
                .and(header("authorization", "Bearer bad-jwt"))
                .respond_with(
                    ResponseTemplate::new(401).set_body_string(r#"{"error":"unauthorized"}"#),
                )
                .expect(1)
                .mount(&server)
                .await;
            Mock::given(method("POST"))
                .and(path("/ws-ticket"))
                .and(header("authorization", "Bearer empty-ticket-jwt"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "ticket": "   ",
                })))
                .expect(1)
                .mount(&server)
                .await;

            let client = GameApiClient::new(&server.uri()).unwrap();
            assert!(matches!(
                client.issue_ws_ticket("   ").await,
                Err(GameApiError::InvalidInput(_))
            ));
            assert!(matches!(
                client.issue_ws_ticket("bad-jwt").await,
                Err(GameApiError::Status { status, .. }) if status.as_u16() == 401
            ));
            assert!(matches!(
                client.issue_ws_ticket("empty-ticket-jwt").await,
                Err(GameApiError::InvalidInput(_))
            ));
        }
    }

    mod custom_timeout {
        use super::*;
        use serde_json::json;
        use std::time::Duration;
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        #[tokio::test]
        async fn with_timeout_validates_inputs_and_enforces_configured_timeout() {
            assert!(matches!(
                GameApiClient::with_timeout("   ", Duration::from_secs(25)),
                Err(GameApiError::InvalidInput(_))
            ));
            assert!(matches!(
                GameApiClient::with_timeout("http://127.0.0.1:8080", Duration::ZERO),
                Err(GameApiError::InvalidInput(_))
            ));

            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .and(path("/availability"))
                .respond_with(
                    ResponseTemplate::new(200)
                        .set_delay(Duration::from_millis(250))
                        .set_body_json(json!({ "available": true, "paused": false })),
                )
                .mount(&server)
                .await;

            // Short timeout fails on slow response.
            let fast_fail = GameApiClient::with_timeout(
                &format!("{}/", server.uri()),
                Duration::from_millis(50),
            )
            .unwrap();
            assert!(matches!(
                fast_fail.availability().await,
                Err(GameApiError::Transport(_) | GameApiError::Request(_))
            ));

            // Longer timeout (e.g. 25s for grok-agent) succeeds cleanly.
            let generous =
                GameApiClient::with_timeout(&format!("{}/", server.uri()), Duration::from_secs(25))
                    .unwrap();
            let avail = generous.availability().await.unwrap();
            assert!(avail.available);
            assert!(!avail.paused);
        }
    }
}
