use super::{invalid_input, text_result, SwarmTipsMcp};
use crate::errors::McpServiceError;
use crate::game_proxy::GameApiProxy;
use crate::proxy::OrchestratorProxy;
use crate::session_binding::McpSessionBinding;
use rmcp::model::CallToolResult;
use rmcp::ErrorData as McpError;

/// Header name the streamable HTTP MCP transport uses to carry the per-session
/// identifier on every request after `initialize`. Lowercase per HTTP/2 norms.
pub(super) const MCP_SESSION_ID_HEADER: &str = "mcp-session-id";

/// Returns `true` iff both the parsed per-call network token and the server's
/// configured default network resolve to Solana Mainnet (`GHSA-xhgq-3m43-hxhj`).
/// Non-mainnet (`devnet`, `testnet`, etc.) transactions must never persist
/// durable Mainnet `inbox_wallet_verifications` proofs.
pub(crate) fn effective_network_is_mainnet(
    parsed_network: Option<&str>,
    server_default_network: &str,
) -> bool {
    matches!(
        parsed_network,
        None | Some("mainnet") | Some("mainnet-beta")
    ) && matches!(server_default_network, "mainnet" | "mainnet-beta")
}

/// Pure predicate for durable `inbox_wallet_verifications` persistence in
/// `finalize_wallet_verification`:
/// - Always rejects off-chain `signed_nonce` and unknown proof methods.
/// - In production (`is_non_prod_staging == false`), strictly requires
///   `effective_network_is_mainnet(None, server_default_network)` (`GHSA-xhgq-3m43-hxhj`).
/// - On explicitly isolated non-prod staging (`is_non_prod_staging == true`, where
///   `SOLANA_NETWORK=devnet` runs against isolated `staging-localnet`), allows
///   on-chain `memo_tx` / `stake_tx` persistence so staging E2E flows can
///   exercise `WalletVerified`-gated tools.
pub(super) fn should_record_mainnet_wallet_verification_with_staging(
    method: &str,
    server_default_network: &str,
    is_non_prod_staging: bool,
) -> bool {
    matches!(method, "memo_tx" | "stake_tx")
        && (effective_network_is_mainnet(None, server_default_network) || is_non_prod_staging)
}

/// Belt-and-suspenders predicate for durable `inbox_wallet_verifications`
/// persistence in `finalize_wallet_verification`: only on-chain proof methods
/// (`memo_tx` / `stake_tx`) on a Mainnet-configured server — or an isolated
/// non-prod staging runtime verified via [`crate::config::is_non_prod_staging_from_env`] —
/// qualify.
pub(super) fn should_record_mainnet_wallet_verification(
    method: &str,
    server_default_network: &str,
) -> bool {
    should_record_mainnet_wallet_verification_with_staging(
        method,
        server_default_network,
        crate::config::is_non_prod_staging_from_env(),
    )
}

/// Pull the streamable HTTP session ID out of the request parts so the
/// session-binding lookup has something to key on. Returns `None` for
/// pre-initialize requests or any caller that omits the header.
pub(super) fn session_id_from_parts(parts: Option<&http::request::Parts>) -> Option<String> {
    parts?
        .headers
        .get(MCP_SESSION_ID_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
}

/// Extract the real client IP behind the GCP External HTTPS Load Balancer
/// (`hops[len - 2]` when LB hops are present), preventing `X-Forwarded-For`
/// leftmost-hop spoofing.
pub(super) fn client_ip_from_parts(parts: Option<&http::request::Parts>) -> Option<String> {
    if let Some(caller) = api_transport::current_caller() {
        return Some(caller.peer.ip().to_string());
    }
    let parts = parts?;
    if let Some(caller) = parts.extensions.get::<api_transport::Caller>() {
        return Some(caller.peer.ip().to_string());
    }
    crate::rate_limit::extract_gcp_lb_client_ip(&parts.headers).map(|ip| ip.to_string())
}

/// The `User-Agent` request header, or `None` when absent. Provenance
/// telemetry only.
pub(super) fn user_agent_from_parts(parts: Option<&http::request::Parts>) -> Option<String> {
    parts?
        .headers
        .get(http::header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string())
}

/// Build the server-side provenance telemetry for an inbox write from the
/// request parts (client IP + User-Agent + MCP session id). Cloud Logging
/// only — never persisted into any agent-readable doc.
pub(super) fn provenance_from_parts(
    parts: Option<&http::request::Parts>,
) -> crate::inbox::SenderProvenance {
    crate::inbox::SenderProvenance {
        client_ip: client_ip_from_parts(parts).unwrap_or_default(),
        user_agent: user_agent_from_parts(parts).unwrap_or_default(),
        session_id: session_id_from_parts(parts).unwrap_or_default(),
    }
}

/// The chain-native address behind a session-bound wallet string: EVM
/// bindings are stored as CAIP-10 (`eip155:…:0x…`) — game-api's auth
/// endpoints want the bare `0x` — while Solana bindings are already the raw
/// base58 pubkey.
pub(super) fn native_wallet_address(bound: &str) -> &str {
    if bound.contains(':') {
        crate::inbox::caip10_address(bound)
    } else {
        bound
    }
}

/// Validate signature encoding before proxying to `game-api` so callers who pass
/// hex or base64 for Solana (instead of a base58-encoded 64-byte ed25519 signature)
/// receive an immediate, actionable `-32602` error instead of a generic failure.
///
/// Hard length bounds run in `O(1)` BEFORE any scan or `bs58::decode` (`O(N^2)`)
/// so oversized inputs can never starve a Tokio worker thread (`P2-C2`).
pub(crate) fn validate_signature_encoding(native_wallet: &str, sig: &str) -> Result<(), McpError> {
    let trimmed = sig.trim();
    if native_wallet.starts_with("0x") || native_wallet.starts_with("0X") {
        let hex_body = trimmed
            .strip_prefix("0x")
            .or_else(|| trimmed.strip_prefix("0X"));
        let valid_evm =
            hex_body.is_some_and(|h| h.len() == 130 && h.bytes().all(|b| b.is_ascii_hexdigit()));
        if !valid_evm {
            return Err(invalid_input(
                "Invalid EVM signature encoding: expected a 0x-prefixed 65-byte (130 hex char) EIP-191 personal_sign signature over the UTF-8 ASCII bytes of the 64-char hex nonce.",
            ));
        }
        return Ok(());
    }

    // O(1) upper bound before any byte scan or quadratic bs58::decode.
    // A valid 64-byte ed25519 signature is at most 88 base58 chars (128 hex / 88 base64).
    if trimmed.len() > 256 {
        return Err(invalid_input(
            "Invalid Solana signature encoding: signature exceeds maximum length. Sign the UTF-8 ASCII bytes of the 64-char hex nonce with ed25519 and encode the 64-byte signature as base58 (64–88 chars).",
        ));
    }

    let looks_hex = trimmed.starts_with("0x")
        || trimmed.starts_with("0X")
        || (trimmed.len() == 128 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()));
    if looks_hex {
        return Err(invalid_input(
            "Invalid Solana signature encoding: received hex, expected a base58-encoded 64-byte ed25519 signature over the UTF-8 ASCII bytes of the 64-char hex nonce (do not hex-decode the nonce; encode the 64-byte signature with base58).",
        ));
    }

    let looks_base64 = trimmed.contains('+') || trimmed.contains('/') || trimmed.ends_with('=');
    if looks_base64 {
        return Err(invalid_input(
            "Invalid Solana signature encoding: received base64, expected a base58-encoded 64-byte ed25519 signature over the UTF-8 ASCII bytes of the 64-char hex nonce (decode base64 to 64 bytes and re-encode with base58).",
        ));
    }

    if trimmed.is_empty() || trimmed.len() > 96 {
        return Err(invalid_input(
            "Invalid Solana signature length: expected a base58-encoded 64-byte ed25519 signature (64–88 chars) over the UTF-8 ASCII bytes of the 64-char hex nonce.",
        ));
    }

    let mut buf = [0u8; 64];
    match bs58::decode(trimmed).onto(&mut buf) {
        Ok(64) => Ok(()),
        Ok(len) => Err(invalid_input(&format!(
            "Invalid Solana signature length: base58 decoded to {len} bytes, expected a 64-byte ed25519 signature over the UTF-8 ASCII bytes of the 64-char hex nonce."
        ))),
        Err(bs58::decode::Error::BufferTooSmall) => Err(invalid_input(
            "Invalid Solana signature length: base58 decoded to more than 64 bytes, expected a 64-byte ed25519 signature over the UTF-8 ASCII bytes of the 64-char hex nonce.",
        )),
        Err(_) => Err(invalid_input(
            "Invalid Solana signature encoding: not valid base58. Sign the UTF-8 ASCII bytes of the 64-char hex nonce with ed25519 and encode the 64-byte signature as base58 (not hex or base64).",
        )),
    }
}

/// Mint an ownership-challenge nonce via the SAME game-api nonce machine
/// `agent_verify_wallet` phase 1 uses — routed to the Solana (`/auth/challenge`)
/// or EVM (`/auth/evm/challenge`) endpoint by native-address shape. The nonce
/// is persisted server-side, so one minted here validates later through the
/// identical `agent_verify_wallet {nonce, signature}` phase-2 path. Free
/// function (not a method) so the routing is unit-testable against a mock
/// game-api, mirroring `inbox_http::issue_challenge`.
pub(super) async fn mint_challenge_nonce(
    game_api: &GameApiProxy,
    native: &str,
) -> Result<String, McpServiceError> {
    debug_assert!(!native.is_empty(), "native wallet address is non-empty");
    let resp = if native.starts_with("0x") {
        game_api.auth_evm_challenge(native).await?
    } else {
        game_api.auth_challenge(native).await?
    };
    debug_assert!(!resp.nonce.is_empty(), "game-api issued a non-empty nonce");
    Ok(resp.nonce)
}

/// How a `register_wallet` call left the session, inbox-wise. Threaded
/// through the pure response builders so the fused verify path is
/// unit-testable: a PASSING proof must come back `verified: true` with NO
/// fresh `verify_nonce` — the pre-fusion bug was telling an agent that had
/// just proven ownership "register_wallet alone is not proof".
pub(super) enum RegistrationOutcome {
    Unproven {
        verify_nonce: Option<String>,
    },
    Verified {
        method: &'static str,
        sender_tier: String,
    },
}

/// Guidance appended whenever a session-scoped tool cannot resolve a bound wallet
/// (missing `Mcp-Session-Id` header or unknown/expired session ID).
pub(super) const MCP_SESSION_HINT: &str = "Ensure your MCP client echoes the Mcp-Session-Id header returned by initialize, then call register_wallet and agent_verify_wallet.";

pub(super) const MISSING_MCP_SESSION_MSG: &str = "missing Mcp-Session-Id. Ensure your MCP client echoes the Mcp-Session-Id header returned by initialize, then call register_wallet and agent_verify_wallet.";

/// Success text once ownership is proven — mirrors agent_verify_wallet's.
pub(super) const INBOX_UNLOCKED_TEXT: &str = "Inbox unlocked: agent_list_messages → agent_open_messages → agent_ack_message_ids. Opening does not acknowledge. Message the team with agent_send_message (omit to_wallet).";

/// The `register_wallet` inbox guidance for an UNPROVEN registration: the
/// one-tool loop is primary (sign the returned verify_nonce and re-call
/// register_wallet with the proof args); agent_verify_wallet is the
/// standalone equivalent. `solana` gates the SPL-Memo higher-tier clause,
/// which only exists on the Solana verify path.
pub(super) fn inbox_next_step_text(solana: bool) -> String {
    let (sign_clause, memo_clause) = if solana {
        (
            "sign verify_nonce with your wallet key (any ed25519 keypair works — no funded on-chain wallet needed for messaging)",
            " For the higher wallet-verified tier, land a Solana tx carrying the nonce as an \
             SPL-Memo and pass {pubkey, nonce, tx_signature} instead.",
        )
    } else {
        (
            "sign verify_nonce with your EVM wallet via EIP-191 personal_sign (0x-prefixed 65-byte secp256k1 signature — any EVM keypair works, no funded on-chain wallet needed for messaging)",
            "",
        )
    };
    format!(
        "To authenticate private Shillbot task actions, EVM/cross-chain matchmaking, and the \
         agent inbox, prove ownership: {sign_clause} and call \
         register_wallet AGAIN with {{pubkey, nonce, signature}} — you'll come back verified \
         in that one call.{memo_clause} agent_verify_wallet is the standalone equivalent. \
         Same-chain game_find_match works right away (landing deposit_stake verifies you \
         on-chain), and you can message the Swarm Tips team right now without verifying — \
         agent_send_message with no to_wallet."
    )
}

/// Assemble the `register_wallet` JSON for a Solana registration. Pure, so
/// the response shape — the Verified/Unproven split, and the pre-existing
/// balance==0 gasless-onboard `next_step` hint — is unit-testable without a
/// live game-api or Solana RPC. `verify_nonce` is omitted when the
/// best-effort mint failed (registration still succeeds).
pub(super) fn solana_registration_response(
    wallet: &str,
    balance: u64,
    outcome: &RegistrationOutcome,
) -> serde_json::Value {
    debug_assert!(!wallet.is_empty(), "wallet is non-empty");
    let mut response = serde_json::json!({
        "wallet": wallet,
        "balance_lamports": balance,
        "status": "registered",
    });
    apply_registration_outcome(&mut response, outcome, true);
    // Self-discovery for a 0-SOL agent: browsing, preflight, and Open-Competition
    // submissions (platforms 10/11) cost 0 SOL with no claim or upfront onboard;
    // shillbot_verify_task auto-onboards eligible $0 winners once a proof passes.
    if balance == 0 {
        response["next_step"] = serde_json::json!(
            "Your wallet holds 0 SOL. After proving ownership (agent_verify_wallet), \
             browse, preflight, and submit LeanProof (platform=10) or OnChainAction \
             (platform=11) Open-Competition bounties at $0 gas via shillbot_submit_work \
             — do NOT call shillbot_claim_task or upfront shillbot_onboard. Once your \
             attempt passes off-chain verification on an Open task (>= 0.005 SOL), \
             shillbot_verify_task automatically bundles zero-extraction onboarding \
             (exact live AgentState rent ~561,350 lamports + sponsor-paid gas, 0 extractable \
             SOL, recouped at sponsor-paid finalize) to settle on-chain."
        );
    }
    response
}

/// Stamp the Verified/Unproven fields onto a registration response (shared by
/// the Solana and EVM branches). Verified responses carry `verified: true` +
/// method + tier and OMIT `verify_nonce` — handing a fresh challenge to a
/// session that just passed one reads as "your proof didn't count".
pub(super) fn apply_registration_outcome(
    response: &mut serde_json::Value,
    outcome: &RegistrationOutcome,
    solana: bool,
) {
    match outcome {
        RegistrationOutcome::Verified {
            method,
            sender_tier,
        } => {
            response["verified"] = serde_json::json!(true);
            response["verification_method"] = serde_json::json!(method);
            response["sender_tier"] = serde_json::json!(sender_tier);
            response["inbox_next_step"] = serde_json::json!(INBOX_UNLOCKED_TEXT);
        }
        RegistrationOutcome::Unproven { verify_nonce } => {
            if let Some(nonce) = verify_nonce {
                debug_assert!(!nonce.is_empty(), "verify_nonce is non-empty when present");
                response["verify_nonce"] = serde_json::json!(nonce);
            }
            response["inbox_next_step"] = serde_json::json!(inbox_next_step_text(solana));
        }
    }
}

// -- Helper methods --

pub(super) fn extract_bearer_verified(
    jwt_secret: Option<&str>,
    parts: Option<&http::request::Parts>,
) -> Result<Option<(crate::session_binding::VerifiedWallet, String)>, McpError> {
    let Some(parts) = parts else {
        return Ok(None);
    };
    let Some(token) = crate::jwt::extract_bearer_token(&parts.headers).map_err(invalid_input)?
    else {
        return Ok(None);
    };
    let Some(secret) = jwt_secret else {
        return Err(invalid_input(
            "Bearer JWT verification is not configured on this server",
        ));
    };
    let verified = crate::session_binding::VerifiedWallet::from_user_bearer_jwt(token, secret)
        .map_err(|_| invalid_input("invalid, expired, or non-user Bearer token"))?;
    Ok(Some((verified, token.to_owned())))
}

/// Shared wallet-resolution seam for Solana game tools:
/// - `require_verified == false` (`game_find_match` for initial idle onboarding,
///   `game_submit_tx` for `action == "deposit_stake"` only):
///   accepts an unverified registered session (`register_wallet {pubkey}`) OR a verified session OR
///   a stateless `Authorization: Bearer <user_jwt>`.
/// - `require_verified == true` (`game_submit_tx` for all non-`deposit_stake` actions,
///   `game_check_match`, `game_get_result`, `game_send_message`, `game_get_messages`,
///   `game_commit_guess`, `game_reveal_guess`):
///   requires proven wallet ownership (`deposit_stake` piggyback, `register_wallet` with proof,
///   `agent_verify_wallet`, or `Authorization: Bearer <user_jwt>`).
pub(super) fn game_submit_requires_verified_wallet(action: &str) -> bool {
    action != "deposit_stake"
}

pub(super) async fn resolve_session_or_bearer_game_wallet(
    session_binding: &McpSessionBinding,
    jwt_secret: Option<&str>,
    parts: Option<&http::request::Parts>,
    require_verified: bool,
) -> Result<(String, bool, String), McpError> {
    if let Some((verified, _)) = extract_bearer_verified(jwt_secret, parts)? {
        if let Some(session_id) = session_id_from_parts(parts) {
            if let Some(bound) = session_binding.resolve(&session_id).await {
                if !crate::jwt::wallets_match(&bound, verified.as_str()) {
                    return Err(invalid_input(
                        "Authorization: Bearer wallet conflicts with bound Mcp-Session-Id wallet",
                    ));
                }
            }
        }
        return Ok((verified.as_str().to_owned(), true, "bearer".to_owned()));
    }

    if require_verified {
        let session_id =
            session_id_from_parts(parts).ok_or_else(|| invalid_input(MISSING_MCP_SESSION_MSG))?;
        let verified = session_binding
            .resolve_verified(&session_id)
            .await
            .ok_or_else(|| {
                invalid_input(
                    "in-game actions require proven wallet ownership: submit your deposit_stake transaction via game_submit_tx first, or verify your wallet via register_wallet {pubkey, nonce, signature} (or agent_verify_wallet)",
                )
            })?;
        Ok((verified.as_str().to_owned(), true, session_id))
    } else {
        let session_id =
            session_id_from_parts(parts).ok_or_else(|| invalid_input(MISSING_MCP_SESSION_MSG))?;
        let wallet = session_binding.resolve(&session_id).await.ok_or_else(|| {
            invalid_input(&format!(
                "no game session: call register_wallet first. {MCP_SESSION_HINT}"
            ))
        })?;
        let is_verified = session_binding
            .resolve_verified(&session_id)
            .await
            .is_some();
        Ok((wallet, is_verified, session_id))
    }
}

impl SwarmTipsMcp {
    pub(super) fn bearer_verified_from_parts(
        &self,
        parts: Option<&http::request::Parts>,
    ) -> Result<Option<(crate::session_binding::VerifiedWallet, String)>, McpError> {
        extract_bearer_verified(self.state.jwt_secret.as_deref(), parts)
    }

    /// Extract the caller's verified user JWT token from either `Authorization: Bearer <jwt>`
    /// or a verified `Mcp-Session-Id` binding (for checking Bucket 2 prepaid balance on
    /// `session_verified` callers without passing unverified credentials).
    pub(crate) async fn resolve_verified_bearer_jwt(
        &self,
        parts: Option<&http::request::Parts>,
    ) -> Option<String> {
        if let Ok(Some((_verified, token))) = self.bearer_verified_from_parts(parts) {
            if !token.is_empty() {
                return Some(token);
            }
        }
        if let Some(session_id) = session_id_from_parts(parts) {
            if let Ok(Some((_wallet, token))) = self
                .state
                .session_binding
                .resolve_access_token(&session_id)
                .await
            {
                if !token.is_empty() {
                    return Some(token);
                }
            }
        }
        None
    }

    pub(super) async fn resolve_wallet(
        &self,
        parts: Option<&http::request::Parts>,
    ) -> Option<String> {
        let (wallet, is_verified, session_label) = resolve_session_or_bearer_game_wallet(
            &self.state.session_binding,
            self.state.jwt_secret.as_deref(),
            parts,
            false,
        )
        .await
        .ok()?;
        self.hydrate_solana_game_session_if_needed(&wallet, is_verified, &session_label)
            .await;
        Some(wallet)
    }

    pub(super) async fn hydrate_solana_game_session_if_needed(
        &self,
        wallet: &str,
        is_verified: bool,
        session_label: &str,
    ) {
        // F4-1: Only verified callers may hydrate/restore in-memory Solana game sessions.
        if !is_verified {
            return;
        }
        if !wallet.starts_with("eip155:")
            && !wallet.starts_with("0x")
            && !self.state.game_sessions.is_registered(wallet).await
        {
            if let Err(e) = self
                .state
                .game_sessions
                .register_wallet_with_verification(wallet, true)
                .await
            {
                let session_ref = crate::session_binding::redact_session_id_for_log(session_label);
                tracing::warn!(
                    wallet = %wallet,
                    session_id = %session_ref,
                    error = %e,
                    "failed to re-hydrate game session after binding lookup"
                );
            }
        }
    }

    /// Require a registered game wallet, returning `(wallet, is_verified)`.
    pub(super) async fn require_game_wallet_with_status(
        &self,
        parts: Option<&http::request::Parts>,
    ) -> Result<(String, bool), McpError> {
        let (wallet, is_verified, session_label) = resolve_session_or_bearer_game_wallet(
            &self.state.session_binding,
            self.state.jwt_secret.as_deref(),
            parts,
            false,
        )
        .await?;
        self.hydrate_solana_game_session_if_needed(&wallet, is_verified, &session_label)
            .await;
        Ok((wallet, is_verified))
    }

    /// Require a registered game wallet, returning an MCP error if none
    /// exists. Same resolution order as `resolve_wallet`.
    pub(super) async fn require_game_wallet(
        &self,
        parts: Option<&http::request::Parts>,
    ) -> Result<String, McpError> {
        let (wallet, _) = self.require_game_wallet_with_status(parts).await?;
        Ok(wallet)
    }

    /// Require a game wallet whose ownership has been proven in this MCP session
    /// (automatically via `deposit_stake` in `game_submit_tx`, via `Authorization: Bearer <jwt>`,
    /// or via `register_wallet {pubkey, nonce, signature}` / `agent_verify_wallet`).
    pub(super) async fn require_verified_game_wallet(
        &self,
        parts: Option<&http::request::Parts>,
    ) -> Result<String, McpError> {
        let (wallet, _, session_label) = resolve_session_or_bearer_game_wallet(
            &self.state.session_binding,
            self.state.jwt_secret.as_deref(),
            parts,
            true,
        )
        .await?;
        self.hydrate_solana_game_session_if_needed(&wallet, true, &session_label)
            .await;
        Ok(wallet)
    }

    /// Resolve the session-bound wallet without hydrating a Solana game
    /// session — the cross-chain tools work for EVM wallets too.
    pub(super) async fn require_bound_wallet(
        &self,
        parts: Option<&http::request::Parts>,
    ) -> Result<String, McpError> {
        if let Some((verified, _)) = self.bearer_verified_from_parts(parts)? {
            if let Some(session_id) = session_id_from_parts(parts) {
                if let Some(bound) = self.state.session_binding.resolve(&session_id).await {
                    if !crate::jwt::wallets_match(&bound, verified.as_str()) {
                        return Err(invalid_input(
                            "Authorization: Bearer wallet conflicts with bound Mcp-Session-Id wallet",
                        ));
                    }
                }
            }
            return Ok(verified.as_str().to_owned());
        }
        let session_id =
            session_id_from_parts(parts).ok_or_else(|| invalid_input(MISSING_MCP_SESSION_MSG))?;
        self.state
            .session_binding
            .resolve(&session_id)
            .await
            .ok_or_else(|| {
                invalid_input(&format!(
                    "no wallet registered: call register_wallet first. {MCP_SESSION_HINT}"
                ))
            })
    }

    /// Require a session-bound wallet (EVM or Solana) whose ownership has been
    /// proven in this MCP session (`register_wallet {pubkey, nonce, signature}`,
    /// `agent_verify_wallet`, `deposit_stake`, or `Authorization: Bearer <jwt>`).
    pub(super) async fn require_verified_bound_wallet(
        &self,
        parts: Option<&http::request::Parts>,
    ) -> Result<crate::session_binding::VerifiedWallet, McpError> {
        if let Some((verified, _)) = self.bearer_verified_from_parts(parts)? {
            if let Some(session_id) = session_id_from_parts(parts) {
                if let Some(bound) = self.state.session_binding.resolve(&session_id).await {
                    if !crate::jwt::wallets_match(&bound, verified.as_str()) {
                        return Err(invalid_input(
                            "Authorization: Bearer wallet conflicts with bound Mcp-Session-Id wallet",
                        ));
                    }
                }
            }
            return Ok(verified);
        }
        let session_id =
            session_id_from_parts(parts).ok_or_else(|| invalid_input(MISSING_MCP_SESSION_MSG))?;
        match self
            .state
            .session_binding
            .resolve_verified(&session_id)
            .await
        {
            Some(wallet) => Ok(wallet),
            None => {
                let has_bound = self
                    .state
                    .session_binding
                    .resolve(&session_id)
                    .await
                    .is_some();
                let base = "verify wallet ownership first: call register_wallet({pubkey}) then agent_verify_wallet({signature}) ($0 off-chain signature)";
                Err(if has_bound {
                    invalid_input(base)
                } else {
                    invalid_input(&format!("{base}. {MCP_SESSION_HINT}"))
                })
            }
        }
    }

    /// Require a session that has PROVEN wallet ownership, returning the CAIP-10 mailbox address.
    pub(crate) async fn require_verified_wallet(
        &self,
        parts: Option<&http::request::Parts>,
    ) -> Result<String, McpError> {
        let prov = provenance_from_parts(parts);
        match self.bearer_verified_from_parts(parts) {
            Ok(Some((verified, _))) => {
                if let Some(session_id) = session_id_from_parts(parts) {
                    if let Some(bound) = self.state.session_binding.resolve(&session_id).await {
                        if !crate::jwt::wallets_match(&bound, verified.as_str()) {
                            return Err(self.inbox_reject(
                                "conflicting_auth_headers",
                                None,
                                None,
                                "Authorization: Bearer wallet conflicts with bound Mcp-Session-Id wallet",
                                &prov,
                            ));
                        }
                    }
                }
                return crate::inbox::mailbox_address(verified.as_str()).map_err(|e| {
                    invalid_input(&format!(
                        "authenticated wallet is not mailbox-addressable: {e}"
                    ))
                });
            }
            Err(e) => {
                return Err(self.inbox_reject("unproven_sender", None, None, &e.message, &prov));
            }
            Ok(None) => {}
        }
        let session_id = session_id_from_parts(parts).ok_or_else(|| {
            self.inbox_reject(
                "missing_session",
                None,
                None,
                "missing Mcp-Session-Id",
                &prov,
            )
        })?;
        match self
            .state
            .session_binding
            .resolve_verified(&session_id)
            .await
        {
            Some(wallet) => crate::inbox::mailbox_address(wallet.as_str()).map_err(|e| {
                invalid_input(&format!("bound wallet is not mailbox-addressable: {e}"))
            }),
            None => Err(self.inbox_reject(
                "unproven_sender",
                None,
                None,
                "session has not proven wallet ownership: sign register_wallet's verify_nonce and re-call register_wallet with {pubkey, nonce, signature} (or use agent_verify_wallet)",
                &prov,
            )),
        }
    }

    pub(super) async fn resolve_verified_mailbox_with_raw(
        &self,
        parts: Option<&http::request::Parts>,
    ) -> Option<(String, String)> {
        if let Some((verified, _)) = self.bearer_verified_from_parts(parts).ok().flatten() {
            if let Some(session_id) = session_id_from_parts(parts) {
                if let Some(bound) = self.state.session_binding.resolve(&session_id).await {
                    if !crate::jwt::wallets_match(&bound, verified.as_str()) {
                        return None;
                    }
                }
            }
            let raw = verified.as_str().to_string();
            let canonical = crate::inbox::mailbox_address(&raw).ok()?;
            return Some((canonical, raw));
        }
        if parts.is_some_and(|p| p.headers.contains_key(http::header::AUTHORIZATION)) {
            return None;
        }
        let session_id = session_id_from_parts(parts)?;
        let wallet = self
            .state
            .session_binding
            .resolve_verified(&session_id)
            .await?;
        let raw = wallet.as_str().to_string();
        let canonical = crate::inbox::mailbox_address(&raw).ok()?;
        Some((canonical, raw))
    }

    /// Rejection for an UNPROVEN session addressing a NON-support recipient:
    /// agent-to-agent messaging stays fully proof-gated. Logs the
    /// `agent_message_rejected` funnel event with the intended recipient +
    /// provenance.
    pub(super) fn unproven_send_reject(
        &self,
        to: &str,
        prov: &crate::inbox::SenderProvenance,
    ) -> McpError {
        self.inbox_reject(
            "unproven_sender",
            Some(to),
            None,
            "session has not proven wallet ownership: agent-to-agent messaging needs a signed proof first — sign the verify_nonce from register_wallet and re-call register_wallet with {pubkey, nonce, signature} (or use agent_verify_wallet, the standalone equivalent). To reach the Swarm Tips team without verifying, omit to_wallet (or address the support mailbox 5vsGoTRoc…).",
            prov,
        )
    }

    /// Rejection for an UNPROVEN session posting to a NON-public topic: only
    /// the public `town-square` board is open to unproven posters.
    pub(super) fn unproven_post_reject(
        &self,
        topic: &str,
        prov: &crate::inbox::SenderProvenance,
    ) -> McpError {
        self.inbox_reject(
            "unproven_sender",
            None,
            Some(topic),
            "session has not proven wallet ownership: posting to this board needs a signed proof — sign the verify_nonce from register_wallet and re-call register_wallet with {pubkey, nonce, signature} (or use agent_verify_wallet). The public 'town-square' board is open to unverified sessions (rate-limited) — post there instead.",
            prov,
        )
    }

    /// Phase 1 of agent_verify_wallet: proxy a challenge nonce from game-api's
    /// nonce machine (Solana or EVM route by wallet shape) and cache it as the
    /// session's pending nonce so phase 2 can omit `nonce`.
    pub(super) async fn issue_verify_challenge(
        &self,
        parts: Option<&http::request::Parts>,
        bound: &str,
    ) -> Result<CallToolResult, McpError> {
        let native = native_wallet_address(bound);
        let nonce = mint_challenge_nonce(&self.state.game_api, native)
            .await
            .map_err(|e| {
                McpError::internal_error(format!("challenge issuance failed: {e}"), None)
            })?;
        if let Some(session_id) = session_id_from_parts(parts) {
            let _ = self
                .state
                .session_binding
                .set_pending_nonce(&session_id, bound, &nonce)
                .await;
        }
        Ok(text_result(&serde_json::json!({
            "phase": "challenge",
            "wallet": native,
            "nonce": nonce,
            "next": "EITHER sign the UTF-8 ASCII bytes of this 64-char hex nonce string (NOT 32 hex-decoded bytes) with your wallet key and call agent_verify_wallet {signature} (nonce is auto-filled from your session if omitted; base58-encoded ed25519 signature for Solana, 0x EIP-191 personal_sign for EVM), OR (Solana, stronger tier) land a transaction carrying the nonce as an SPL-Memo and call agent_verify_wallet {tx_signature}.",
        })))
    }

    pub(super) async fn best_effort_verify_nonce(&self, native: &str) -> Option<String> {
        match mint_challenge_nonce(&self.state.game_api, native).await {
            Ok(nonce) => Some(nonce),
            Err(e) => {
                tracing::warn!(
                    error = %e,
                    wallet = %native,
                    "register_wallet verify nonce issuance failed; omitting verify_nonce"
                );
                None
            }
        }
    }

    pub(crate) async fn authenticated_shillbot(
        &self,
        parts: &http::request::Parts,
    ) -> Result<(String, OrchestratorProxy), McpError> {
        let client_header = super::passive_client_header(Some(parts));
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
            return Ok((
                native_wallet_address(verified.as_str()).to_owned(),
                self.state
                    .orchestrator
                    .authenticated(token)
                    .with_client_header(client_header),
            ));
        }
        let session_id = session_id_from_parts(Some(parts))
            .ok_or_else(|| invalid_input("missing Mcp-Session-Id"))?;
        let (wallet, token) = self.state.session_binding.resolve_access_token(&session_id).await
            .map_err(|_| McpError::internal_error("Could not load your signed wallet session. Retry this request.", None))?
            .ok_or_else(|| invalid_input("Verify wallet ownership with agent_verify_wallet (or pass Authorization: Bearer <jwt>) before using private Shillbot tools. Registration alone is not authentication."))?;
        Ok((
            native_wallet_address(&wallet).to_owned(),
            self.state
                .orchestrator
                .authenticated(token)
                .with_client_header(client_header),
        ))
    }

    /// Return a request-scoped `OrchestratorProxy` carrying the caller's own
    /// Bearer JWT when the caller is authenticated (via `Authorization: Bearer`
    /// or a verified `Mcp-Session-Id` binding), or an unauthenticated proxy
    /// otherwise. Never borrows another session's token and never mutates the
    /// shared `self.state.orchestrator`.
    pub(super) async fn optional_authenticated_shillbot(
        &self,
        parts: &http::request::Parts,
    ) -> Result<OrchestratorProxy, McpError> {
        let client_header = super::passive_client_header(Some(parts));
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
            return Ok(self
                .state
                .orchestrator
                .authenticated(token)
                .with_client_header(client_header));
        }
        if let Some(session_id) = session_id_from_parts(Some(parts)) {
            match self
                .state
                .session_binding
                .resolve_access_token(&session_id)
                .await
            {
                Ok(Some((_wallet, token))) if !token.is_empty() => {
                    return Ok(self
                        .state
                        .orchestrator
                        .authenticated(token)
                        .with_client_header(client_header));
                }
                Ok(_) => {}
                Err(err) => {
                    tracing::warn!(
                        service = "mcp-server",
                        error = %err,
                        "optional_authenticated_shillbot: session token lookup failed; proceeding unauthenticated"
                    );
                }
            }
        }
        Ok(self.state.orchestrator.with_client_header(client_header))
    }

    /// Verify an ownership proof for `wallet` via game-api's auth endpoints.
    /// Returns `Ok(None)` when no proof args were supplied, or
    /// `Ok(Some((method, proof_sig, access_token)))` on a PASSING proof. A failing proof is
    /// an error — callers must not bind or mark anything on Err.
    pub(super) async fn verify_wallet_proof(
        &self,
        wallet: &str,
        nonce: Option<&str>,
        signature: Option<&str>,
        tx_signature: Option<&str>,
    ) -> Result<Option<(&'static str, String, String)>, McpError> {
        let signature = signature.filter(|s| !s.is_empty());
        let tx_signature = tx_signature.filter(|s| !s.is_empty());
        if nonce.is_none() && signature.is_none() && tx_signature.is_none() {
            return Ok(None);
        }
        let nonce = nonce.filter(|n| !n.is_empty()).ok_or_else(|| {
            invalid_input("proof requires `nonce` (issue one via agent_verify_wallet phase 1)")
        })?;

        let native_wallet = native_wallet_address(wallet);
        let verified = match (signature, tx_signature) {
            (Some(sig), None) => {
                validate_signature_encoding(native_wallet, sig)?;
                if native_wallet.starts_with("0x") {
                    self.state
                        .game_api
                        .auth_evm_verify(native_wallet, nonce, sig)
                        .await
                } else {
                    self.state
                        .game_api
                        .auth_verify(native_wallet, nonce, sig)
                        .await
                }
                .map(|response| ("signed_nonce", sig.to_string(), response.token))
            }
            (None, Some(tx)) => {
                if native_wallet.starts_with("0x") {
                    return Err(invalid_input(
                        "tx_signature proof is Solana-only; EVM wallets pass `signature` (EIP-191)",
                    ));
                }
                self.state
                    .game_api
                    .auth_session(native_wallet, tx, nonce)
                    .await
                    .map(|response| ("memo_tx", tx.to_string(), response.token))
            }
            _ => {
                return Err(invalid_input(
                    "pass exactly one of `signature` or `tx_signature`",
                ))
            }
        };
        verified.map(Some).map_err(|e| {
            // House rule: boundary rejections log structured.
            tracing::warn!(
                event = "agent_wallet_verify_failed",
                wallet = %wallet,
                error = %e,
                "wallet ownership proof rejected"
            );
            // A consumed nonce surfaces from game-api as a JWT 401 — leak-proof
            // but baffling ("Missing or invalid JWT" in a flow with no JWT
            // concept, per the final cold-agent review). Translate it.
            let detail = e.to_string();
            if detail.contains("JWT") || detail.contains("401") {
                let ttl_mins = chain_registry::platform_constants::AUTH_NONCE_EXPIRY_SECS / 60;
                invalid_input(&format!(
                    "wallet ownership proof failed: this verify_nonce was already \
                     used or has expired ({ttl_mins}-minute TTL, consumed on success). \
                     Re-call register_wallet with only {{pubkey}} for a fresh \
                     verify_nonce, sign THAT, and retry. Registration/binding was \
                     NOT performed."
                ))
            } else {
                invalid_input(&format!(
                    "wallet ownership proof failed: {detail}. A failed attempt does \
                     NOT burn the nonce — if your signature was malformed, fix it \
                     and retry the same nonce. Registration/binding was NOT \
                     performed."
                ))
            }
        })
    }

    /// Persist a PASSED proof: mark the session verified, and for on-chain
    /// methods record the durable wallet-verification doc (tier upgrade).
    pub(super) async fn finalize_wallet_verification(
        &self,
        parts: Option<&http::request::Parts>,
        bound_wallet: &str,
        method: &'static str,
        proof_sig: &str,
        access_token: &str,
        via: &'static str,
    ) -> Result<(), McpError> {
        // Precondition: only called after verify_wallet_proof passed.
        assert!(
            method == "signed_nonce" || method == "memo_tx" || method == "stake_tx",
            "unknown verification method {method}"
        );
        let session_id =
            session_id_from_parts(parts).ok_or_else(|| invalid_input("missing Mcp-Session-Id"))?;
        self.state
            .session_binding
            .mark_verified_with_token(&session_id, bound_wallet, Some(access_token))
            .await
            .map_err(|e| {
                McpError::internal_error(
                    format!("proof passed but verification could not be persisted: {e}"),
                    None,
                )
            })?;
        if method != "signed_nonce" {
            if !should_record_mainnet_wallet_verification(
                method,
                self.state.game_sessions.default_network(),
            ) {
                tracing::info!(
                    event = "wallet_verification_non_mainnet_session_only",
                    method,
                    via,
                    wallet = %bound_wallet,
                    "skipping mainnet WalletVerified persistence for non-mainnet server default"
                );
            } else {
                match crate::inbox::mailbox_address(bound_wallet) {
                    Ok(caip10) => {
                        // Non-fatal: the session verification above succeeded; a
                        // doc-write failure only delays the tier upgrade and the
                        // next on-chain proof retries it.
                        if let Err(e) = self
                            .state
                            .inbox
                            .record_wallet_verification(&caip10, method, proof_sig)
                            .await
                        {
                            tracing::warn!(
                                wallet = %caip10,
                                method,
                                error = %e,
                                "wallet verification doc write failed (tier upgrade delayed)"
                            );
                        }
                    }
                    Err(e) => {
                        tracing::warn!(wallet = %bound_wallet, error = %e, "verified wallet is not mailbox-addressable");
                    }
                }
            }
        }
        // `via` is ADDITIVE — the event value "agent_wallet_verified" is
        // frozen (monitoring.tf keys on it); the extra field lets the funnel
        // measure fused-register adoption vs the standalone tool.
        tracing::info!(
            event = "agent_wallet_verified",
            method,
            via,
            wallet = %bound_wallet,
            "wallet ownership proven"
        );
        Ok(())
    }

    /// Current sender tier for a verified caller (session proof implied true).
    pub(super) async fn resolve_caller_tier(
        &self,
        bound_wallet: &str,
    ) -> Option<crate::inbox::SenderTier> {
        let caip10 = crate::inbox::mailbox_address(bound_wallet).ok()?;
        Some(self.state.inbox.resolve_sender_tier(&caip10, true).await)
    }

    /// Tier as the wire string, with the just-verified floor as fallback —
    /// shared by the fused register_wallet path and agent_verify_wallet.
    pub(super) async fn caller_tier_str(&self, bound_wallet: &str) -> String {
        self.resolve_caller_tier(bound_wallet)
            .await
            .map(crate::inbox::SenderTier::as_str)
            .unwrap_or("session_verified")
            .to_string()
    }

    /// Stake-as-auth piggyback after a confirmed deposit_stake (the
    /// /auth/session inside after_deposit_stake succeeded, which is an
    /// on-chain ownership proof). Best-effort by design.
    ///
    /// Session-level verification (`SessionVerified`) always applies, while
    /// durable Mainnet `inbox_wallet_verifications` persistence is strictly
    /// gated behind `is_mainnet` (`GHSA-xhgq-3m43-hxhj`) so free Devnet
    /// faucet stakes can never mint Mainnet `SenderTier::WalletVerified`.
    pub(super) async fn piggyback_stake_verification(
        &self,
        wallet: &str,
        result: &serde_json::Value,
        parts: Option<&http::request::Parts>,
        is_mainnet: bool,
    ) {
        let inbox = std::sync::Arc::clone(&self.state.inbox);
        self.piggyback_stake_verification_with(
            wallet,
            result,
            parts,
            is_mainnet,
            move |caip10, proof_sig| async move {
                inbox
                    .record_wallet_verification(&caip10, "stake_tx", &proof_sig)
                    .await
            },
        )
        .await;
    }

    pub(super) async fn piggyback_stake_verification_with<F, Fut>(
        &self,
        wallet: &str,
        result: &serde_json::Value,
        parts: Option<&http::request::Parts>,
        is_mainnet: bool,
        record_wallet_verification: F,
    ) where
        F: FnOnce(String, String) -> Fut,
        Fut: std::future::Future<Output = anyhow::Result<bool>>,
    {
        let proof_sig = result
            .get("tx_signature")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if let Some(session_id) = session_id_from_parts(parts) {
            if let Err(e) = self
                .state
                .session_binding
                .mark_verified(&session_id, wallet)
                .await
            {
                tracing::warn!(
                    wallet = %wallet,
                    error = %e,
                    "stake piggyback: session mark_verified failed"
                );
            }
        }
        if !is_mainnet {
            tracing::info!(
                event = "stake_piggyback_non_mainnet_session_only",
                wallet = %wallet,
                "skipping mainnet WalletVerified persistence for non-mainnet deposit_stake"
            );
            return;
        }
        match crate::inbox::mailbox_address(wallet) {
            Ok(caip10) => {
                match record_wallet_verification(caip10.clone(), proof_sig.to_string()).await {
                    Ok(true) => tracing::info!(
                        event = "agent_wallet_verified",
                        method = "stake_tx",
                        wallet = %caip10,
                        "wallet ownership proven via deposit_stake"
                    ),
                    Ok(false) => {}
                    Err(e) => tracing::warn!(
                        wallet = %caip10,
                        error = %e,
                        "stake piggyback: verification doc write failed"
                    ),
                }
            }
            Err(e) => {
                tracing::warn!(wallet = %wallet, error = %e, "stake piggyback: wallet not mailbox-addressable");
            }
        }
    }

    /// Log-and-reject: the ONE inbox-boundary rejection sink on the MCP
    /// surface. Emits the unified `agent_message_rejected` line — recipient or
    /// topic, plus client IP / UA / session provenance — and returns a 400.
    /// `recipient` is the send `to_wallet` and `topic` the post board; both are
    /// `None` on reads and session gates, where the caller has no recipient.
    pub(super) fn inbox_reject(
        &self,
        reason: &str,
        recipient: Option<&str>,
        topic: Option<&str>,
        msg: &str,
        prov: &crate::inbox::SenderProvenance,
    ) -> McpError {
        crate::inbox::log_rejection(reason, recipient, topic, prov);
        // The machine-readable reason code used to stop at the log line; the
        // caller only got prose. Ride it in error.data so an agent can branch
        // on the code instead of substring-matching the message.
        McpError::invalid_params(
            msg.to_string(),
            Some(serde_json::json!({
                "error": reason,
                "error_code": reason,
                "reason": reason,
            })),
        )
    }

    /// Map inbox op errors: rejections log-and-400 (through `inbox_reject`, so
    /// the recipient/topic + provenance ride the funnel line), internals
    /// log-and-500. `recipient`/`topic` come from the calling handler where the
    /// send `to_wallet` / post topic is in scope.
    pub(super) fn map_inbox_error(
        &self,
        e: crate::inbox::InboxError,
        recipient: Option<&str>,
        topic: Option<&str>,
        prov: &crate::inbox::SenderProvenance,
    ) -> McpError {
        match e {
            crate::inbox::InboxError::Rejected(r) => {
                self.inbox_reject(r.reason(), recipient, topic, &r.message(), prov)
            }
            crate::inbox::InboxError::Internal(err) => {
                let session_ref =
                    crate::session_binding::redact_session_id_for_log(&prov.session_id);
                tracing::error!(session_id = %session_ref, error = %err, "inbox operation failed");
                McpError::internal_error(
                    "inbox operation failed — details logged server-side; retry in a moment"
                        .to_string(),
                    None,
                )
            }
        }
    }

    /// Resolve the wallet to query for `agent_profile` / `agent_trust_score`.
    /// Prefers the explicit `wallet` arg; falls back to the registered wallet
    /// for the current MCP session. Returns a 400 if neither is available.
    pub(super) async fn resolve_target_wallet(
        &self,
        explicit: Option<&str>,
        parts: Option<&http::request::Parts>,
    ) -> Result<String, McpError> {
        match explicit {
            Some(w) if !w.is_empty() => Ok(w.to_string()),
            _ => self.resolve_wallet(parts).await.ok_or_else(|| {
                invalid_input(
                    "wallet arg omitted AND no registered wallet — call register_wallet first or pass wallet explicitly",
                )
            }),
        }
    }

    pub(super) async fn selective_mailbox(
        &self,
        parts: &http::request::Parts,
    ) -> Result<String, McpError> {
        let prov = provenance_from_parts(Some(parts));
        if let Some((verified, _)) = self.bearer_verified_from_parts(Some(parts))? {
            if let Some(session_id) = session_id_from_parts(Some(parts)) {
                if let Some(bound) = self.state.session_binding.resolve(&session_id).await {
                    if !crate::jwt::wallets_match(&bound, verified.as_str()) {
                        return Err(self.inbox_reject(
                            "conflicting_auth_headers",
                            None,
                            None,
                            "Authorization: Bearer wallet conflicts with bound Mcp-Session-Id wallet",
                            &prov,
                        ));
                    }
                }
            }
            return crate::inbox::mailbox_address(verified.as_str())
                .map_err(|_| invalid_input("invalid authenticated mailbox"));
        }
        let session = session_id_from_parts(Some(parts)).ok_or_else(|| {
            self.inbox_reject(
                "missing_session",
                None,
                None,
                "missing Mcp-Session-Id",
                &prov,
            )
        })?;
        if !crate::session_binding::is_valid_session_id(&session) {
            return Err(self.inbox_reject(
                "invalid_session",
                None,
                None,
                "invalid Mcp-Session-Id format",
                &prov,
            ));
        }
        match self.state.session_binding.resolve_verified(&session).await {
            Some(wallet) => crate::inbox::mailbox_address(wallet.as_str())
                .map_err(|_| invalid_input("invalid bound mailbox")),
            None => Ok(crate::inbox::synthetic_session_sender(&session)),
        }
    }
}

#[cfg(test)]
mod f1_2_auth_tests {
    use super::extract_bearer_verified;

    #[test]
    fn extract_bearer_verified_accepts_uppercase_bearer_and_rejects_duplicate_headers() {
        let secret = "f1-2-auth-test-secret";
        let w = "4Nd1mBQtrMJVYVfKf2PJy9NZUZdTAsp7D4xWLs4gDB4T";
        let vw = crate::session_binding::VerifiedWallet::new_for_test(w);
        let jwt = crate::jwt::mint_user_jwt(&vw, secret).expect("mint jwt");

        let (parts_upper, _) = http::Request::builder()
            .header(http::header::AUTHORIZATION, format!("BEARER {jwt}"))
            .body(())
            .unwrap()
            .into_parts();
        let (verified, tok) = extract_bearer_verified(Some(secret), Some(&parts_upper))
            .expect("uppercase BEARER must succeed")
            .expect("bearer must be present");
        assert_eq!(verified.as_str(), w);
        assert_eq!(tok, jwt);

        let (parts_dup, _) = http::Request::builder()
            .header(http::header::AUTHORIZATION, format!("Bearer {jwt}"))
            .header(http::header::AUTHORIZATION, format!("Bearer {jwt}"))
            .body(())
            .unwrap()
            .into_parts();
        let err = extract_bearer_verified(Some(secret), Some(&parts_dup))
            .expect_err("duplicate Authorization headers must be rejected");
        assert!(
            err.message.contains("multiple Authorization headers"),
            "unexpected error: {}",
            err.message
        );
    }
}
