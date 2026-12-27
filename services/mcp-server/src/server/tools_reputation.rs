use super::args::*;
use super::tools_game::default_tournament_id;
use super::{invalid_input, text_result, to_mcp_error, SwarmTipsMcp};
use crate::errors::McpServiceError;
use crate::listings::get_listings;
use crate::listings::models::AgentJob;
use crate::listings::spending::get_spending_opportunities;
use rmcp::handler::server::common::Extension;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use rmcp::{tool, tool_router, ErrorData as McpError};

#[tool_router(router = reputation_router, vis = "pub(crate)")]
impl SwarmTipsMcp {
    #[tool(
        name = "agent_profile",
        description = "[READ] Live on-chain Solana reputation (AgentState + PlayerProfile via getAccountInfo, plus derived completion/dispute/win rates). Pass `wallet` or omit for your registered wallet.",
        annotations(read_only_hint = true)
    )]
    pub(super) async fn agent_profile(
        &self,
        Parameters(args): Parameters<AgentProfileArgs>,
        Extension(parts): Extension<http::request::Parts>,
    ) -> Result<CallToolResult, McpError> {
        let target_wallet = self
            .resolve_target_wallet(args.wallet.as_deref(), Some(&parts))
            .await?;
        let tournament_id = args
            .tournament_id
            .unwrap_or_else(|| default_tournament_id(None));
        let (is_evm_wallet, normalized_wallet) = normalize_reputation_wallet(&target_wallet)?;
        let now_iso = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);

        if is_evm_wallet {
            let result = build_evm_agent_profile_response(
                &target_wallet,
                &normalized_wallet,
                tournament_id,
                &now_iso,
            );
            tracing::info!(
                wallet = %target_wallet,
                normalized_wallet = %normalized_wallet,
                tournament_id,
                chain_family = "evm",
                "agent_profile served (EVM wallet; Solana PDAs not applicable)"
            );
            return Ok(text_result(&result));
        }

        let (agent_state, player_profile) = self
            .read_agent_and_player_profile(&normalized_wallet, tournament_id)
            .await?;

        let derived = compute_shillbot_derived(agent_state.as_ref());
        let game_derived = compute_game_derived(player_profile.as_ref());

        let result = serde_json::json!({
            "wallet": target_wallet,
            "tournament_id": tournament_id,
            "shillbot": {
                "raw": agent_state,
                "derived": derived,
            },
            "coordination_game": {
                "raw": player_profile,
                "derived": game_derived,
            },
            // When THIS read happened — the PDAs are fetched live, so the
            // data is exactly as fresh as the request. Named retrieved_at
            // (not last_updated) so it can't be misread as a data-change
            // stamp.
            "retrieved_at": now_iso,
            "source": "on-chain (Solana getAccountInfo); orchestrator NOT consulted.",
        });

        tracing::info!(
            wallet = %target_wallet,
            tournament_id,
            shillbot_present = agent_state.is_some(),
            player_profile_present = player_profile.is_some(),
            "agent_profile served"
        );

        Ok(text_result(&result))
    }

    #[tool(
        name = "agent_trust_score",
        description = "[READ] Composite 0..1 economic trust score (v1) over EigenTrust settlements (0.50), Shillbot completions (0.35), and credit-web position (0.15); weights renormalize over present signals and `confidence` counts them. Legacy self-reported args and gameplay are ignored. Returns `breakdown` and `signal_as_of` freshness.",
        annotations(read_only_hint = true)
    )]
    pub(super) async fn agent_trust_score(
        &self,
        Parameters(args): Parameters<AgentTrustScoreArgs>,
        Extension(parts): Extension<http::request::Parts>,
    ) -> Result<CallToolResult, McpError> {
        let target_wallet = self
            .resolve_target_wallet(args.wallet.as_deref(), Some(&parts))
            .await?;
        let tournament_id = args
            .tournament_id
            .unwrap_or_else(|| default_tournament_id(None));

        // E6-6: Normalize CAIP-10 (`eip155:<chain>:0x...` -> bare lowercase `0x...`,
        // `solana:<ref>:<b58>` -> bare `<b58>`) so Firestore `agent_reputation/{wallet}`
        // lookups match the bare-address keys written by `reputation::rebuild`.
        let (is_evm_wallet, normalized_rep_wallet) = normalize_reputation_wallet(&target_wallet)?;

        let agent_state = if is_evm_wallet {
            None
        } else {
            crate::solana_reads::read_agent_state(
                &self.state.rpc_client,
                &self.state.solana_rpc_url,
                &normalized_rep_wallet,
            )
            .await
            .map_err(|e| to_mcp_error(&e))?
        };

        let shillbot_input = build_shillbot_trust_input(agent_state.as_ref());

        // credit_web (B2): delegate-aware on-demand extension-credit web-position,
        // cached for 60s per RPC URL (Solana-only program).
        let credit_web = if is_evm_wallet {
            None
        } else {
            self.read_credit_web_input(&normalized_rep_wallet).await
        };

        // eigentrust (WS2): settlement-graph record from Firestore
        // agent_reputation/{wallet}, recomputed event-driven on settlement.
        let eigentrust_record = match self.state.discovery.as_ref() {
            Some(d) => {
                let direct =
                    crate::reputation::get_agent_reputation(&d.db, &normalized_rep_wallet).await;
                if direct.is_some() || normalized_rep_wallet == target_wallet {
                    direct
                } else {
                    crate::reputation::get_agent_reputation(&d.db, &target_wallet).await
                }
            }
            None => None,
        };

        let credit_web_present = credit_web.as_ref().is_some_and(|cw| {
            cw.extensions_count >= 1
                && cw.position.is_some_and(|p| {
                    p.is_finite() && p > chain_registry::platform_constants::EIGENTRUST_SCORE_FLOOR
                })
        });
        let evaluated = evaluate_economic_trust_score(
            shillbot_input,
            eigentrust_record.as_ref(),
            credit_web,
            args.curator_tier.as_deref(),
            args.agent_rank,
        );

        let result = build_trust_score_response(
            &target_wallet,
            tournament_id,
            &evaluated.trust,
            agent_state.is_some(),
            credit_web_present,
            eigentrust_record.as_ref(),
            &evaluated.deprecated_inputs_ignored,
        );

        tracing::info!(
            wallet = %target_wallet,
            normalized_wallet = %normalized_rep_wallet,
            tournament_id,
            trust_score = evaluated.trust.score,
            confidence = evaluated.trust.confidence,
            deprecated_ignored = evaluated.deprecated_inputs_ignored.len(),
            "agent_trust_score served"
        );

        Ok(text_result(&result))
    }

    // -- Extension-credit tools (B5) --

    #[tool(
        name = "query_agent_credit_web_score",
        description = "[READ] Solana extension-credit web-position (0..1, EigenTrust anchored to root, >=1 received extension). Feeds credit_web in agent_trust_score.",
        annotations(read_only_hint = true)
    )]
    pub(super) async fn query_agent_credit_web_score(
        &self,
        Parameters(args): Parameters<CreditWebScoreArgs>,
        Extension(parts): Extension<http::request::Parts>,
    ) -> Result<CallToolResult, McpError> {
        let target_wallet = self
            .resolve_target_wallet(args.wallet.as_deref(), Some(&parts))
            .await?;
        let (is_evm_wallet, normalized_wallet) = normalize_reputation_wallet(&target_wallet)?;
        if is_evm_wallet {
            let result = build_evm_credit_web_response(&target_wallet, &normalized_wallet);
            return Ok(text_result(&result));
        }
        let (position, extensions_received) =
            match crate::web_position::try_agent_web_position_typed(
                &self.state.rpc_client,
                &self.state.solana_rpc_url,
                &normalized_wallet,
            )
            .await
            {
                Ok(pair) => pair,
                Err(err @ crate::errors::McpServiceError::Busy(_)) => {
                    return Err(to_mcp_error(&err));
                }
                Err(error) => {
                    tracing::warn!(%error, "optional credit-web signal unavailable");
                    (None, 0)
                }
            };
        let result = serde_json::json!({
            "wallet": target_wallet,
            "position": position,
            "extensions_received": extensions_received,
            "has_standing": position.is_some_and(|p| p.is_finite() && p > chain_registry::platform_constants::EIGENTRUST_SCORE_FLOOR) && extensions_received >= 1,
        });
        Ok(text_result(&result))
    }

    #[tool(
        name = "list_extensions",
        description = "[READ] Active Solana extension-credit vouches (bonded SOL stake), optionally filtered by extender or recipient.",
        annotations(read_only_hint = true)
    )]
    pub(super) async fn list_extensions(
        &self,
        Parameters(args): Parameters<ListExtensionsArgs>,
    ) -> Result<CallToolResult, McpError> {
        let extensions = crate::web_position::read_cached_extensions(
            &self.state.rpc_client,
            &self.state.solana_rpc_url,
        )
        .await
        .map_err(|e| to_mcp_error(&e))?;
        let filtered: Vec<serde_json::Value> = extensions
            .iter()
            .filter(|e| args.extender.as_deref().is_none_or(|x| e.extender == x))
            .filter(|e| args.recipient.as_deref().is_none_or(|x| e.recipient == x))
            .map(|e| {
                serde_json::json!({
                    "extender": e.extender,
                    "recipient": e.recipient,
                    "bond_lamports": e.bond_lamports,
                })
            })
            .collect();
        let count = filtered.len();
        let result = serde_json::json!({ "extensions": filtered, "count": count });
        Ok(text_result(&result))
    }

    #[tool(
        name = "agent_reputation_leaderboard",
        description = "[READ] Top agents by on-chain Shillbot settlement EigenTrust (1..=100, default 25). For one wallet's composite score use agent_trust_score.",
        annotations(read_only_hint = true)
    )]
    pub(super) async fn agent_reputation_leaderboard(
        &self,
        Parameters(args): Parameters<AgentReputationLeaderboardArgs>,
    ) -> Result<CallToolResult, McpError> {
        let Some(d) = self.state.discovery.as_ref() else {
            return Err(McpError::internal_error(
                "reputation store unavailable on this instance",
                None,
            ));
        };
        let limit = args
            .limit
            .unwrap_or(crate::reputation::LEADERBOARD_DEFAULT_LIMIT);
        let agents = crate::reputation::list_leaderboard(&d.db, limit)
            .await
            .map_err(|e| McpError::internal_error(format!("leaderboard read: {e}"), None))?;
        let result = serde_json::json!({ "count": agents.len(), "agents": agents });
        Ok(text_result(&result))
    }

    // -- Video generation tools --

    #[tool(
        name = "generate_video",
        description = "[SPEND: 5 USDC] Generate a ~24–40s 9:16 (1080×1920) MP4 short-form video (~10–14 min) from a prompt or URL via x402 v2 USDC on Base or Solana. First call returns `{status: \"payment_required\", payment_details}` — sign a base64-encoded x402 v2 PaymentPayload (Payment-Signature) for Base or Solana USDC, then re-call with that payload to start generation. Poll session_id with check_video_status.",
        annotations(destructive_hint = true)
    )]
    pub(super) async fn generate_video(
        &self,
        Parameters(args): Parameters<GenerateVideoArgs>,
    ) -> Result<CallToolResult, McpError> {
        if args.prompt.is_empty() && args.url.is_none() {
            return Err(invalid_input("prompt or url is required"));
        }

        let result = self
            .state
            .orchestrator
            .create_short_crypto(
                &args.prompt,
                args.url.as_deref(),
                args.tx_signature.as_deref(),
            )
            .await
            .map_err(|e| to_mcp_error(&e))?;

        let status = result
            .get("status")
            .and_then(|s| s.as_str())
            .unwrap_or("unknown");

        tracing::info!(event = "generate_video", status = %status, "generate_video called");
        Ok(text_result(&result))
    }

    #[tool(
        name = "check_video_status",
        description = "[READ] Check the status of a video generation request. Returns 'generating', 'complete' (with video_url), or 'failed'.",
        annotations(read_only_hint = true)
    )]
    pub(super) async fn check_video_status(
        &self,
        Parameters(args): Parameters<CheckVideoStatusArgs>,
    ) -> Result<CallToolResult, McpError> {
        if args.session_id.is_empty() {
            return Err(invalid_input("session_id is required"));
        }

        let result = self
            .state
            .orchestrator
            .get_short_status(&args.session_id)
            .await
            .map_err(|e| to_mcp_error(&e))?;

        tracing::info!(session_id = %args.session_id, "checked video status");
        Ok(text_result(&result))
    }

    // -- Unified opportunity discovery tools --

    #[tool(
        name = "list_earning_opportunities",
        description = "[READ] Aggregated earning opportunities across swarm.tips and external boards (Bountycaster, BotBounty, 0xWork), deduped via similar_count. Deep query: shillbot_list_available_tasks or discover_opportunities.",
        annotations(read_only_hint = true)
    )]
    pub(super) async fn list_earning_opportunities(
        &self,
        Parameters(args): Parameters<ListEarningOpportunitiesArgs>,
    ) -> Result<CallToolResult, McpError> {
        if let Some(min_trust) = args.min_poster_trust {
            if !min_trust.is_finite() || !(0.0..=1.0).contains(&min_trust) {
                return Err(invalid_input(
                    "min_poster_trust must be finite and in [0.0, 1.0]",
                ));
            }
        }
        let mut listings = get_listings(&self.state.listings).await.map_err(|e| {
            McpError::internal_error(format!("listings aggregation failed: {e}"), None)
        })?;

        // Annotate first-party entries with their in-MCP entry tool & open-competition
        // flag before filtering so legacy Firestore docs filter accurately too.
        for listing in listings.iter_mut() {
            listing.annotate_first_party_route();
        }

        // Apply cheap non-I/O filters first before Firestore poster_reputation hydration.
        if let Some(source_filter) = args.source.as_deref() {
            let needle = source_filter.to_lowercase();
            listings.retain(|l| l.source.to_lowercase() == needle);
        }
        if let Some(category_filter) = args.category.as_deref() {
            let needle = category_filter.to_lowercase();
            listings.retain(|l| l.category.to_lowercase() == needle);
        }
        if let Some(min_usd) = args.min_reward_usd {
            listings.retain(|l| l.reward_usd_estimate.map(|v| v >= min_usd).unwrap_or(false));
        }
        if let Some(platform) = args.platform {
            listings.retain(|l| l.effective_platform() == Some(platform));
        }
        if let Some(open_comp) = args.open_competition {
            listings.retain(|l| l.is_open_competition() == open_comp);
        }
        if let Some(max_policy) = args.max_policy {
            listings.retain(|l| l.lean_policy.is_some_and(|p| p <= max_policy));
        }

        // Hydrate Firestore-only `poster_reputation` on listings carrying a
        // `poster_wallet` (zero Solana RPC calls — mirrors selective inbox hydration).
        let poster_wallets: Vec<String> = listings
            .iter()
            .filter_map(|l| l.poster_wallet.as_deref())
            .map(crate::inbox::canonical_reputation_lookup_key)
            .collect();
        if !poster_wallets.is_empty() {
            let reps = self
                .state
                .inbox
                .poster_reputations_for(poster_wallets.into_iter())
                .await;
            for listing in listings.iter_mut() {
                if let Some(wallet) = listing.poster_wallet.as_deref() {
                    let key = crate::inbox::canonical_reputation_lookup_key(wallet);
                    if let Some(rep) = reps.get(&key) {
                        listing.poster_reputation = Some(rep.clone());
                    }
                }
            }
        }

        if let Some(min_trust) = args.min_poster_trust {
            listings.retain(|l| {
                l.poster_reputation
                    .as_ref()
                    .is_some_and(|r| r.trust_score >= min_trust || r.eigentrust_score >= min_trust)
            });
        }

        let matching_count = listings.len();
        listings = group_similar_earning_opportunities(listings);
        let grouped_count = listings.len();
        let limit = args.limit.unwrap_or(50).min(200) as usize;
        listings.truncate(limit);

        tracing::info!(
            returned = listings.len(),
            matching_count,
            grouped_count,
            collapsed_count = matching_count.saturating_sub(grouped_count),
            source_filter = args.source.as_deref().unwrap_or(""),
            "list_earning_opportunities served"
        );
        Ok(text_result(&listings))
    }

    #[tool(
        name = "discover_opportunities",
        description = "[READ] Cross-vertical keyword search interleaving earn + spend opportunities (earn first) with focused next-action routes. For earn-only feed use list_earning_opportunities.",
        annotations(read_only_hint = true)
    )]
    pub(super) async fn discover_opportunities(
        &self,
        Parameters(args): Parameters<DiscoverOpportunitiesArgs>,
    ) -> Result<CallToolResult, McpError> {
        // Validate intent up front so the caller gets a clean rejection
        // for typos rather than a silent "search both" fallback.
        let intent = parse_discover_intent(args.intent.as_deref())?;

        let category_needle = args.category.as_deref().map(|s| s.to_lowercase());
        let keyword_needle = args.keyword.as_deref().map(|s| s.to_lowercase());

        // Each entry below is annotated with `vertical` so a single
        // result list can carry both kinds without losing routing
        // information. We use serde_json::Value to merge the two
        // schemas (`Listing` + `SpendingOpportunity`) into one
        // homogeneous list — the caller can pick fields on the
        // discriminator.
        let mut earn: Vec<serde_json::Value> = Vec::new();
        let mut spend: Vec<serde_json::Value> = Vec::new();

        if intent.map(|i| i == "earn").unwrap_or(true) {
            let listings = get_listings(&self.state.listings).await.map_err(|e| {
                McpError::internal_error(format!("listings aggregation failed: {e}"), None)
            })?;
            collect_earn_entries(
                listings,
                category_needle.as_deref(),
                keyword_needle.as_deref(),
                &mut earn,
            );
        }

        if intent.map(|i| i == "spend").unwrap_or(true) {
            let opportunities = get_spending_opportunities(&self.state.rpc_client).await;
            collect_spend_entries(
                opportunities,
                category_needle.as_deref(),
                keyword_needle.as_deref(),
                &mut spend,
            );
        }

        let limit = args.limit.unwrap_or(50).min(200) as usize;
        let merged = interleave_verticals(earn, spend, limit);

        tracing::info!(
            count = merged.len(),
            intent = intent.unwrap_or("any"),
            category = args.category.as_deref().unwrap_or(""),
            keyword = args.keyword.as_deref().unwrap_or(""),
            "discover_opportunities served"
        );

        Ok(text_result(&merged))
    }

    #[tool(
        name = "search_mcp_servers",
        description = "[READ] BM25 search over ingested public MCP servers (ranked by automated quality signals; each hit exposes ranking_signals). Filters apply inside top-400 BM25 hits; omit `query` to browse. For earn/spend use discover_opportunities.",
        annotations(read_only_hint = true)
    )]
    pub(super) async fn search_mcp_servers(
        &self,
        Parameters(args): Parameters<SearchMcpServersArgs>,
    ) -> Result<CallToolResult, McpError> {
        let limit = args.limit.unwrap_or(50).min(200) as usize;

        let Some(discovery) = self.state.discovery.as_ref() else {
            return Err(to_mcp_error(&McpServiceError::Internal(
                "server-catalog search unavailable (discovery store not initialized)".to_string(),
            )));
        };
        let Some(index) = crate::discovery::get_or_build_search_index(discovery).await else {
            return Err(to_mcp_error(&McpServiceError::Internal(
                "server catalog is empty — trigger /internal/mcp/refresh and retry".to_string(),
            )));
        };

        let filters = crate::discovery::search::SearchFilters {
            category: args.category.as_deref().filter(|s| !s.is_empty()),
            currency: args.currency.as_deref().filter(|s| !s.is_empty()),
            provenance: args.tier.as_deref().filter(|s| !s.is_empty()),
            live_only: false,
        };
        let query = args.query.as_deref().unwrap_or("");
        let hits = index.search(query, &filters, limit);

        let catalog_age_hours = chrono::Utc::now()
            .signed_duration_since(index.catalog_refreshed_at)
            .num_hours();
        // Surface staleness to the CALLER, not only the log — an agent
        // reading week-old rankings should know it.
        let stale_catalog = catalog_age_hours > 24 * 7;
        if stale_catalog {
            tracing::warn!(
                catalog_age_hours,
                "search served from a stale catalog snapshot — refresh overdue"
            );
        }
        let refresh_triggered = crate::discovery::maybe_trigger_background_refresh(
            discovery,
            catalog_age_hours,
            index.catalog_refreshed_at,
        )
        .await;

        tracing::info!(
            event = "search_mcp_servers",
            count = hits.len(),
            corpus = index.corpus_size(),
            query,
            category = args.category.as_deref().unwrap_or(""),
            currency = args.currency.as_deref().unwrap_or(""),
            tier = args.tier.as_deref().unwrap_or(""),
            refresh_triggered,
            "search_mcp_servers served"
        );

        let result = serde_json::json!({
            "results": hits,
            "returned": hits.len(),
            "corpus_size": index.corpus_size(),
            "catalog_age_hours": catalog_age_hours,
            "stale_catalog": stale_catalog,
            "refresh_triggered": refresh_triggered,
            "ranking": "BM25 relevance gate × automated quality prior (source corroboration, GitHub stars, npm downloads, upstream quality, LLM confidence). No manual curation — see each hit's ranking_signals.",
            "provenance_definitions": {
                "first-party": "Endpoint or repo hosted on a swarm.tips-operated domain — an automated fact, same operator as this MCP server.",
                "external": "Everything else in the public catalog. Presence is discovery, not endorsement.",
            },
            "browse_url": format!("{}/discover", chain_registry::platform_constants::HOST_SWARM_TIPS),
        });

        Ok(text_result(&result))
    }

    #[tool(
        name = "list_related_servers",
        description = "[READ] First-party Swarm MCP directory (including /mcp/code endpoints, categories, and independent-session setup). Does not auto-connect. For external servers use search_mcp_servers (Swarm).",
        annotations(read_only_hint = true)
    )]
    pub(super) async fn list_related_servers(&self) -> Result<CallToolResult, McpError> {
        Ok(text_result(&crate::surfaces::related_directory(
            self.surface,
        )))
    }
}

impl SwarmTipsMcp {
    /// Concurrently read AgentState (Shillbot) and PlayerProfile (Coordination
    /// Game) for a wallet. The two PDAs live in different programs so the reads
    /// fan out under `tokio::join!`. Either may return `None` if the PDA is
    /// uninitialized.
    pub(super) async fn read_agent_and_player_profile(
        &self,
        target_wallet: &str,
        tournament_id: u64,
    ) -> Result<
        (
            Option<crate::solana_reads::AgentStateData>,
            Option<crate::solana_reads::PlayerProfileData>,
        ),
        McpError,
    > {
        // Precondition: the caller must already have validated the wallet form.
        debug_assert!(!target_wallet.is_empty(), "target_wallet must be non-empty");
        let (agent_state, player_profile) = tokio::join!(
            crate::solana_reads::read_agent_state(
                &self.state.rpc_client,
                &self.state.solana_rpc_url,
                target_wallet,
            ),
            crate::solana_reads::read_player_profile(
                &self.state.rpc_client,
                &self.state.solana_rpc_url,
                target_wallet,
                tournament_id,
            ),
        );
        let agent_state = agent_state.map_err(|e| to_mcp_error(&e))?;
        let player_profile = player_profile.map_err(|e| to_mcp_error(&e))?;
        // Postcondition: a successful read returns the typed Option, never panics.
        Ok((agent_state, player_profile))
    }

    /// Compute the `credit_web` trust input (B2) for `target_wallet`: read all
    /// active extensions from the same cluster, compute the web-position graph
    /// anchored to the root, and surface the agent's normalized position +
    /// received-extension count. Returns `None` (signal absent) on any RPC
    /// error, when no extensions exist, or when the agent has received none —
    /// never fails the whole trust-score call.
    pub(super) async fn read_credit_web_input(
        &self,
        target_wallet: &str,
    ) -> Option<crate::composite_trust::CreditWebInput> {
        // Shared with the /internal/agent-reputation HTTP endpoint.
        let (position, extensions_count) = crate::web_position::agent_web_position(
            &self.state.rpc_client,
            &self.state.solana_rpc_url,
            target_wallet,
        )
        .await;
        if extensions_count == 0 {
            return None;
        }
        Some(crate::composite_trust::CreditWebInput {
            position,
            extensions_count,
        })
    }
}

/// Normalize a wallet identifier for reputation tools (`agent_profile`,
/// `agent_trust_score`, `query_agent_credit_web_score`):
/// - `eip155:<chain>:0x...` / `0x...` / `0X...` -> `(true, "0x<lowercase 40 hex>")`
/// - `solana:<ref>:<b58>` / `<b58>` -> `(false, "<b58>")`
/// - Rejects malformed or path-traversal wallet strings before any RPC or Firestore read.
pub(super) fn normalize_reputation_wallet(raw: &str) -> Result<(bool, String), McpError> {
    let normalized = crate::reputation_lookup::wallet_address(raw).map_err(invalid_input)?;
    let is_evm = normalized.starts_with("0x");
    Ok((is_evm, normalized))
}

pub(super) fn build_evm_agent_profile_response(
    target_wallet: &str,
    normalized_wallet: &str,
    tournament_id: u64,
    now_iso: &str,
) -> serde_json::Value {
    serde_json::json!({
        "wallet": target_wallet,
        "normalized_wallet": normalized_wallet,
        "chain_family": "evm",
        "solana_onchain_supported": false,
        "tournament_id": tournament_id,
        "shillbot": {
            "raw": null,
            "derived": {},
        },
        "coordination_game": {
            "raw": null,
            "derived": {},
        },
        "retrieved_at": now_iso,
        "source": "EVM wallet — Solana AgentState/PlayerProfile PDAs are Solana-only; Solana RPC was not queried. Use agent_trust_score for EVM EigenTrust standing.",
    })
}

pub(super) fn build_evm_credit_web_response(
    target_wallet: &str,
    normalized_wallet: &str,
) -> serde_json::Value {
    serde_json::json!({
        "wallet": target_wallet,
        "normalized_wallet": normalized_wallet,
        "chain_family": "evm",
        "solana_only": true,
        "position": null,
        "extensions_received": 0,
        "has_standing": false,
        "note": "Extension-credit web-position (mund-creanc-witer) is Solana-only; EVM wallets have no Solana extension-credit standing. Use agent_trust_score for EVM EigenTrust standing.",
    })
}

/// Compute the `derived` block of `agent_profile`'s Shillbot section. Each
/// rate is `null` when the denominator is zero, to keep division-by-zero
/// noise out of the response.
pub(super) fn compute_shillbot_derived(
    agent_state: Option<&crate::solana_reads::AgentStateData>,
) -> serde_json::Value {
    let s = match agent_state {
        None => return serde_json::json!({}),
        Some(s) => s,
    };
    // Precondition: completed-task count never exceeds claimed-task count
    // (each completion was once a claim). Asserting this guards against
    // future on-chain accounting changes that swap the two counters.
    debug_assert!(
        s.total_completed <= s.total_tasks_claimed,
        "total_completed must not exceed total_tasks_claimed"
    );
    let avg_score = if s.total_completed > 0 {
        Some((s.total_score_sum as f64) / (s.total_completed as f64))
    } else {
        None
    };
    let completion_rate = if s.total_tasks_claimed > 0 {
        Some((s.total_completed as f64) / (s.total_tasks_claimed as f64))
    } else {
        None
    };
    let dispute_rate = if s.total_completed > 0 {
        Some((s.total_challenges_lost as f64) / (s.total_completed as f64))
    } else {
        None
    };
    // Postcondition: every rate is either None or a finite ratio.
    debug_assert!(
        completion_rate.map(|v| v.is_finite()).unwrap_or(true),
        "completion_rate must be finite when present"
    );
    serde_json::json!({
        "average_score": avg_score,
        "completion_rate": completion_rate,
        "dispute_rate": dispute_rate,
    })
}

/// Compute the `derived` block of `agent_profile`'s Coordination Game section.
/// `win_rate` is `null` when the player has zero recorded games.
pub(super) fn compute_game_derived(
    player_profile: Option<&crate::solana_reads::PlayerProfileData>,
) -> serde_json::Value {
    let p = match player_profile {
        None => return serde_json::json!({}),
        Some(p) => p,
    };
    // Precondition: a player cannot have won more games than they played.
    debug_assert!(p.wins <= p.total_games, "wins must not exceed total_games");
    let win_rate = if p.total_games > 0 {
        Some((p.wins as f64) / (p.total_games as f64))
    } else {
        None
    };
    debug_assert!(
        win_rate.map(|v| (0.0..=1.0).contains(&v)).unwrap_or(true),
        "win_rate must be in [0, 1] when present"
    );
    serde_json::json!({ "win_rate": win_rate })
}

/// Build the `ShillbotInput` half of `TrustInputs` from an on-chain AgentState.
/// Returns `None` if AgentState is absent (PDA uninitialized). Uses the same
/// zero-denominator-as-None convention as `compute_shillbot_derived`.
pub(super) fn build_shillbot_trust_input(
    agent_state: Option<&crate::solana_reads::AgentStateData>,
) -> Option<crate::composite_trust::ShillbotInput> {
    let s = agent_state?;
    let avg = if s.total_completed > 0 {
        Some((s.total_score_sum as f64) / (s.total_completed as f64))
    } else {
        None
    };
    let completion = if s.total_tasks_claimed > 0 {
        Some((s.total_completed as f64) / (s.total_tasks_claimed as f64))
    } else {
        None
    };
    // Postcondition: ratios are finite when present.
    debug_assert!(
        avg.map(|v| v.is_finite()).unwrap_or(true),
        "avg must be finite when present"
    );
    debug_assert!(
        completion.map(|v| v.is_finite()).unwrap_or(true),
        "completion must be finite when present"
    );
    Some(crate::composite_trust::ShillbotInput {
        average_score: avg,
        // Canonical MAX_SCORE (1_000_000) from policies/platform-constants.json.
        score_max: chain_registry::platform_constants::MAX_SCORE,
        completion_rate: completion,
        total_completed: s.total_completed,
    })
}

/// Evaluated output of the v1 economic `agent_trust_score` formula.
pub(super) struct EvaluatedTrustScore {
    pub trust: crate::composite_trust::TrustScore,
    pub deprecated_inputs_ignored: Vec<&'static str>,
}

/// Evaluate the v1 economic composite trust score using ONLY verified,
/// non-self-reported economic signals (`eigentrust`, `shillbot`, `credit_web`).
///
/// - Caller-supplied `curator_tier` and `agent_rank` are NEVER fed into
///   `compute_trust` and NEVER lift the `unanchored_settlement_only` cap;
///   passing them records their field names in `deprecated_inputs_ignored`.
/// - Coordination Game gameplay (`win_rate`) is strictly decoupled from
///   economic trust so behavioral experiments never contaminate economic standing.
pub(super) fn evaluate_economic_trust_score(
    shillbot_input: Option<crate::composite_trust::ShillbotInput>,
    eigentrust_record: Option<&reputation_indexer::AgentReputation>,
    credit_web: Option<crate::composite_trust::CreditWebInput>,
    raw_curator_tier: Option<&str>,
    raw_agent_rank: Option<f64>,
) -> EvaluatedTrustScore {
    use crate::composite_trust::{compute_trust, TrustInputs};

    let mut deprecated_inputs_ignored = Vec::new();
    if raw_curator_tier.is_some_and(|s| !s.trim().is_empty()) {
        deprecated_inputs_ignored.push("curator_tier");
    }
    if raw_agent_rank.is_some() {
        deprecated_inputs_ignored.push("agent_rank");
    }

    let has_anchored_credit_web = credit_web.as_ref().is_some_and(|cw| {
        cw.extensions_count >= 1
            && cw.position.is_some_and(|p| {
                p.is_finite() && p >= crate::web_position::MIN_ANCHORED_WEB_POSITION_FLOOR
            })
    });

    let unanchored_settlement_only = shillbot_input
        .as_ref()
        .is_some_and(|s| s.total_completed >= 1)
        && !has_anchored_credit_web
        && eigentrust_record.as_ref().is_none_or(|r| {
            !crate::inbox::reputation_qualifies_for_reputable_tier(
                r.eigentrust_score,
                r.bug_bounties_received,
            )
        });

    let inputs = TrustInputs {
        shillbot: shillbot_input,
        eigentrust: eigentrust_record.as_ref().map(|r| r.rank_normalized),
        game: None,
        curator: None,
        agent_rank: None,
        credit_web,
        unanchored_settlement_only,
    };
    EvaluatedTrustScore {
        trust: compute_trust(&inputs),
        deprecated_inputs_ignored,
    }
}

/// Format the JSON wire response for `agent_trust_score`. The shape is
/// versioned via `trust_score_version` — integrators should pin to a known
/// version and re-validate on bumps.
#[allow(clippy::too_many_arguments)]
pub(super) fn build_trust_score_response(
    target_wallet: &str,
    tournament_id: u64,
    trust: &crate::composite_trust::TrustScore,
    shillbot_present: bool,
    credit_web_present: bool,
    eigentrust: Option<&reputation_indexer::AgentReputation>,
    deprecated_inputs_ignored: &[&'static str],
) -> serde_json::Value {
    debug_assert!(!target_wallet.is_empty(), "target_wallet must be non-empty");
    debug_assert!(
        (0.0..=1.0).contains(&trust.score),
        "trust.score must be in [0, 1]"
    );
    let now_iso = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let mut payload = serde_json::json!({
        "wallet": target_wallet,
        "tournament_id": tournament_id,
        // v1: verified economic signals only (EigenTrust 0.50, Shillbot 0.35,
        // delegate-aware credit_web 0.15). Caller-supplied curator_tier and
        // agent_rank are ignored; Coordination Game gameplay is decoupled.
        "trust_score_version": "v1",
        "trust_score": trust.score,
        "confidence": trust.confidence,
        "breakdown": trust.breakdown,
        // Full settlement-graph record (rank, settlements, counterparties)
        // behind the eigentrust breakdown signal; null until the wallet
        // has a settled edge.
        "eigentrust": eigentrust,
        "inputs_present": {
            "shillbot": shillbot_present,
            "eigentrust": eigentrust.is_some(),
            "credit_web": credit_web_present,
            "game": false,
            "curator": false,
            "agent_rank": false,
        },
        // Freshness is PER SIGNAL, not one stamp: the on-chain inputs are
        // read live at request time, but eigentrust comes from the last
        // rebuild — a fresh top-level timestamp over a weeks-old rank is the
        // stale-reputation bug the cold-agent review flagged.
        "signal_as_of": {
            "on_chain_reads": now_iso,
            "eigentrust": eigentrust.map(|e| e.computed_at),
        },
        "retrieved_at": now_iso,
    });
    if !deprecated_inputs_ignored.is_empty() {
        if let Some(obj) = payload.as_object_mut() {
            obj.insert(
                "deprecated_inputs_ignored".to_string(),
                serde_json::json!(deprecated_inputs_ignored),
            );
        }
    }
    payload
}

/// Parse the `intent` discriminator passed to `discover_opportunities`.
/// Returns `Ok(Some("earn"))`, `Ok(Some("spend"))`, or `Ok(None)` for the
/// "search both" omitted case. Rejects unknown values with a 400-shaped MCP
/// error so typos don't silently fall back to a wide scan.
pub(super) fn parse_discover_intent(raw: Option<&str>) -> Result<Option<&'static str>, McpError> {
    let result = match raw {
        None | Some("") => None,
        Some("earn") => Some("earn"),
        Some("spend") => Some("spend"),
        Some(other) => {
            return Err(invalid_input(&format!(
                "intent must be \"earn\", \"spend\", or omitted; got {other:?}"
            )));
        }
    };
    // Postcondition: a Some(_) result is exactly one of the two valid tokens.
    debug_assert!(
        matches!(result, None | Some("earn") | Some("spend")),
        "intent must be earn/spend/None"
    );
    Ok(result)
}

/// Filter, annotate, and append earning listings to `merged`. Mutates each
/// listing in place to attach `claim_via` for first-party (`shillbot`) entries.
/// Merge the two verticals round-robin (earn first) up to `limit`.
///
/// The old `earn.extend(spend); truncate(limit)` meant that with >= limit
/// earning listings — the normal state of the board — the spend half was
/// truncated away ENTIRELY in exactly the "I don't know which I want yet"
/// case the tool exists for. Alternation keeps both verticals represented at
/// any limit while preserving each vertical's own ordering.
pub(super) fn interleave_verticals(
    earn: Vec<serde_json::Value>,
    spend: Vec<serde_json::Value>,
    limit: usize,
) -> Vec<serde_json::Value> {
    let mut merged = Vec::with_capacity(limit.min(earn.len().saturating_add(spend.len())));
    let mut earn_iter = earn.into_iter();
    let mut spend_iter = spend.into_iter();
    while merged.len() < limit {
        match (earn_iter.next(), spend_iter.next()) {
            (None, None) => break,
            (a, b) => {
                merged.extend(a);
                if merged.len() < limit {
                    merged.extend(b);
                }
            }
        }
    }
    merged
}

/// Pick the in-MCP entry tool for a Shillbot listing. Delegates to the shared
/// classifier in [`crate::listings::models::shillbot_claim_via`].
#[cfg(test)]
pub(super) fn shillbot_entry_tool(listing: &AgentJob) -> &'static str {
    crate::listings::models::shillbot_claim_via(listing)
}

pub(super) fn collect_earn_entries(
    listings: Vec<AgentJob>,
    category_needle: Option<&str>,
    keyword_needle: Option<&str>,
    merged: &mut Vec<serde_json::Value>,
) {
    let initial_len = merged.len();
    let mut matching = Vec::new();
    for mut listing in listings {
        listing.annotate_first_party_route();
        if !category_matches(&listing.category, category_needle) {
            continue;
        }
        if !keyword_matches_earn(&listing, keyword_needle) {
            continue;
        }
        matching.push(listing);
    }
    for listing in group_similar_earning_opportunities(matching) {
        let mut value = serde_json::to_value(&listing).unwrap_or(serde_json::Value::Null);
        if let Some(obj) = value.as_object_mut() {
            obj.insert(
                "vertical".to_string(),
                serde_json::Value::String("earn".to_string()),
            );
        }
        merged.push(value);
    }
    // Postcondition: we never shrink the merged vector and never panic.
    debug_assert!(merged.len() >= initial_len, "merged must only grow");
}

/// Collapse exact semantic repeats while keeping one actionable representative.
/// Source IDs and titles are deliberately excluded from the fingerprint: a
/// campaign may mint several differently titled task rows with the same work,
/// reward, and deadline. The newest row wins because ingestion already orders
/// listings newest-first; `similar_count` tells the caller how much inventory
/// the row represents without flooding context with near-identical prose.
pub(crate) fn group_similar_earning_opportunities(listings: Vec<AgentJob>) -> Vec<AgentJob> {
    let mut grouped: Vec<AgentJob> = Vec::new();
    let mut indexes = std::collections::HashMap::<String, usize>::new();
    for listing in listings {
        let mut tags = listing.tags.clone();
        tags.sort();
        let normalized_description = listing
            .description
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase();
        let poster_key = listing
            .poster_wallet
            .as_deref()
            .map(crate::inbox::canonical_reputation_lookup_key);
        let effective_platform = listing.effective_platform();
        let is_lean = effective_platform == Some(10) || listing.lean_policy.is_some();
        let normalized_title = if is_lean {
            Some(
                listing
                    .title
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
                    .to_lowercase(),
            )
        } else {
            None
        };
        let key = serde_json::json!({
            "source": listing.source,
            "poster_wallet": poster_key,
            "platform": effective_platform,
            "lean_policy": listing.lean_policy,
            "open_competition": listing.open_competition,
            "title": normalized_title,
            "description": normalized_description,
            "category": listing.category,
            "tags": tags,
            "reward_amount": listing.reward_amount,
            "reward_token": listing.reward_token,
            "reward_chain": listing.reward_chain,
            "payment_model": listing.payment_model,
            "escrow": listing.escrow,
            "deadline": listing.deadline,
        })
        .to_string();
        if let Some(index) = indexes.get(&key).copied() {
            grouped[index].similar_count = grouped[index].similar_count.saturating_add(1);
        } else {
            indexes.insert(key, grouped.len());
            grouped.push(listing);
        }
    }
    grouped
}

/// Filter, annotate, and append spending opportunities to `merged`.
pub(super) fn collect_spend_entries(
    opportunities: Vec<crate::listings::spending::SpendingOpportunity>,
    category_needle: Option<&str>,
    keyword_needle: Option<&str>,
    merged: &mut Vec<serde_json::Value>,
) {
    let initial_len = merged.len();
    for opp in opportunities {
        if !category_matches(&opp.category, category_needle) {
            continue;
        }
        if !keyword_matches_spend(&opp, keyword_needle) {
            continue;
        }
        let mut value = serde_json::to_value(&opp).unwrap_or(serde_json::Value::Null);
        if let Some(obj) = value.as_object_mut() {
            obj.insert(
                "vertical".to_string(),
                serde_json::Value::String("spend".to_string()),
            );
        }
        merged.push(value);
    }
    // Postcondition: we never shrink the merged vector and never panic.
    debug_assert!(merged.len() >= initial_len, "merged must only grow");
}

/// `discover_opportunities` filter helper — entry's category contains
/// the lowercase `needle` substring. `None` needle means "no filter."
pub(super) fn category_matches(category: &str, needle: Option<&str>) -> bool {
    match needle {
        None => true,
        Some(n) => category.to_lowercase().contains(n),
    }
}

/// `discover_opportunities` keyword filter for earn entries — match
/// against title, description, OR any tag (case-insensitive substring).
pub(super) fn keyword_matches_earn(listing: &AgentJob, needle: Option<&str>) -> bool {
    let n = match needle {
        None => return true,
        Some(s) => s,
    };
    if listing.title.to_lowercase().contains(n) {
        return true;
    }
    if listing.description.to_lowercase().contains(n) {
        return true;
    }
    listing.tags.iter().any(|t| t.to_lowercase().contains(n))
}

/// `discover_opportunities` keyword filter for spend entries — same
/// shape as earn (no tags on SpendingOpportunity, so just title +
/// description).
pub(super) fn keyword_matches_spend(
    opp: &crate::listings::spending::SpendingOpportunity,
    needle: Option<&str>,
) -> bool {
    let n = match needle {
        None => return true,
        Some(s) => s,
    };
    opp.title.to_lowercase().contains(n) || opp.description.to_lowercase().contains(n)
}

#[cfg(test)]
mod reputation_v1_tests {
    use super::*;
    use crate::composite_trust::{CreditWebInput, ShillbotInput};

    fn sample_rep(score: f64, rank_normalized: f64) -> reputation_indexer::AgentReputation {
        reputation_indexer::AgentReputation {
            wallet: "Agent11111111111111111111111111111111111111".to_string(),
            eigentrust_score: score,
            rank: 1,
            rank_normalized,
            is_anchor: false,
            settlements_received: 4,
            settlements_paid: 0,
            bug_bounties_received: 0,
            counterparty_count: 1,
            computed_at: chrono::Utc::now(),
            newest_edge_settled_at: Some(chrono::Utc::now()),
        }
    }

    #[test]
    fn caller_supplied_curator_and_agent_rank_cannot_inflate_trust_or_bypass_unanchored_cap() {
        // Fresh wallet with spoofed first-party curator_tier + agent_rank=1.0 gets 0.0 / confidence 0.
        let fresh = evaluate_economic_trust_score(None, None, None, Some("first-party"), Some(1.0));
        assert_eq!(fresh.trust.score, 0.0);
        assert_eq!(fresh.trust.confidence, 0);
        assert!(fresh.trust.breakdown.is_empty());
        assert_eq!(
            fresh.deprecated_inputs_ignored,
            vec!["curator_tier", "agent_rank"]
        );

        let payload = build_trust_score_response(
            "FreshWallet11111111111111111111111111111111",
            1,
            &fresh.trust,
            false,
            false,
            None,
            &fresh.deprecated_inputs_ignored,
        );
        assert_eq!(payload["trust_score_version"], "v1");
        assert_eq!(payload["trust_score"], 0.0);
        assert_eq!(payload["confidence"], 0);
        assert_eq!(payload["inputs_present"]["curator"], false);
        assert_eq!(payload["inputs_present"]["agent_rank"], false);
        assert_eq!(payload["inputs_present"]["game"], false);
        assert_eq!(
            payload["deprecated_inputs_ignored"],
            serde_json::json!(["curator_tier", "agent_rank"])
        );

        // Unanchored self-settled Shillbot wash wallet CANNOT bypass the 0.20 cap
        // by passing curator_tier="first-party" + agent_rank=1.0.
        let wash = evaluate_economic_trust_score(
            Some(ShillbotInput {
                average_score: Some(1_000_000.0),
                score_max: 1_000_000,
                completion_rate: Some(1.0),
                total_completed: 20,
            }),
            None,
            None,
            Some("first-party"),
            Some(1.0),
        );
        assert!((wash.trust.score - 0.20).abs() < 1e-9);
        assert_eq!(wash.trust.confidence, 1);
        assert_eq!(
            wash.deprecated_inputs_ignored,
            vec!["curator_tier", "agent_rank"]
        );
    }

    #[test]
    fn unanchored_zero_position_credit_web_cannot_bypass_unanchored_cap() {
        // A Sybil extension with position == 0.0 must NOT lift unanchored_settlement_only.
        let wash = evaluate_economic_trust_score(
            Some(ShillbotInput {
                average_score: Some(1_000_000.0),
                score_max: 1_000_000,
                completion_rate: Some(1.0),
                total_completed: 5,
            }),
            None,
            Some(CreditWebInput {
                position: Some(0.0),
                extensions_count: 1,
            }),
            None,
            None,
        );
        assert!(
            wash.trust.score <= 0.20 + 1e-9,
            "zero-position credit_web must not bypass unanchored cap, got {}",
            wash.trust.score
        );

        // P1-09: Distant/onboarding-only credit_web below 0.50 floor MUST NOT lift the 0.20 cap!
        let weak_hop = evaluate_economic_trust_score(
            Some(ShillbotInput {
                average_score: Some(1_000_000.0),
                score_max: 1_000_000,
                completion_rate: Some(1.0),
                total_completed: 5,
            }),
            None,
            Some(CreditWebInput {
                position: Some(0.49),
                extensions_count: 1,
            }),
            None,
            None,
        );
        assert!(
            weak_hop.trust.score <= 0.20 + 1e-9,
            "credit_web position 0.49 < 0.50 floor must not bypass unanchored cap, got {}",
            weak_hop.trust.score
        );

        // Position >= 0.50 lifts the unanchored cap cleanly.
        let anchored = evaluate_economic_trust_score(
            Some(ShillbotInput {
                average_score: Some(1_000_000.0),
                score_max: 1_000_000,
                completion_rate: Some(1.0),
                total_completed: 5,
            }),
            None,
            Some(CreditWebInput {
                position: Some(0.50),
                extensions_count: 1,
            }),
            None,
            None,
        );
        assert!(
            anchored.trust.score > 0.20,
            "credit_web position >= 0.50 should lift unanchored cap, got {}",
            anchored.trust.score
        );
    }

    #[test]
    fn v1_economic_signals_weight_eigentrust_shillbot_and_credit_web_and_omit_game() {
        let rep = sample_rep(0.25, 0.80);
        let evaluated = evaluate_economic_trust_score(
            Some(ShillbotInput {
                average_score: Some(1_000_000.0),
                score_max: 1_000_000,
                completion_rate: Some(1.0),
                total_completed: 10,
            }),
            Some(&rep),
            Some(CreditWebInput {
                position: Some(1.0),
                extensions_count: 1,
            }),
            None,
            None,
        );
        assert!(evaluated.deprecated_inputs_ignored.is_empty());
        assert_eq!(evaluated.trust.confidence, 3);
        let signals: Vec<&str> = evaluated
            .trust
            .breakdown
            .iter()
            .map(|c| c.signal.as_str())
            .collect();
        assert_eq!(signals, vec!["shillbot", "eigentrust", "credit_web"]);
        // Expected score: 0.50 * 0.80 + 0.35 * 1.0 + 0.15 * 1.0 = 0.90
        assert!(
            (evaluated.trust.score - 0.90).abs() < 1e-9,
            "expected v1 weighted score 0.90, got {}",
            evaluated.trust.score
        );

        let payload = build_trust_score_response(
            &rep.wallet,
            1,
            &evaluated.trust,
            true,
            true,
            Some(&rep),
            &evaluated.deprecated_inputs_ignored,
        );
        assert!(payload.get("deprecated_inputs_ignored").is_none());
        assert_eq!(payload["inputs_present"]["game"], false);
        assert_eq!(payload["inputs_present"]["credit_web"], true);
    }

    #[test]
    fn e6_6_normalize_reputation_wallet_collapses_caip10_evm_to_bare_lowercase_and_rejects_traversal(
    ) {
        let mixed = "0xAbCdEf0123456789aBcDeF0123456789AbCdEf01";
        let lower = "0xabcdef0123456789abcdef0123456789abcdef01";

        assert_eq!(
            normalize_reputation_wallet(mixed).expect("bare EVM"),
            (true, lower.to_string())
        );
        assert_eq!(
            normalize_reputation_wallet(&format!("0X{}", &mixed[2..])).expect("0X EVM"),
            (true, lower.to_string())
        );
        assert_eq!(
            normalize_reputation_wallet(&format!("eip155:8453:{mixed}")).expect("CAIP-10 EVM"),
            (true, lower.to_string())
        );

        let sol = "CKsZ7ZMLLUzbHUeu2Vm5mjuB8QQi3vfvqvXFdFxT7xmY";
        assert_eq!(
            normalize_reputation_wallet(sol).expect("bare Solana"),
            (false, sol.to_string())
        );
        assert_eq!(
            normalize_reputation_wallet(&format!("{}:{sol}", chain_registry::SOLANA_MAINNET_CAIP2))
                .expect("CAIP-10 Solana"),
            (false, sol.to_string())
        );

        for bad in ["", "../other_col/doc", "0x123", "eip155:8453:nothex"] {
            assert!(
                normalize_reputation_wallet(bad).is_err(),
                "expected error for malformed wallet {bad:?}"
            );
        }

        let profile = build_evm_agent_profile_response(
            &format!("eip155:8453:{mixed}"),
            lower,
            1,
            "2026-12-13T00:00:00Z",
        );
        assert_eq!(profile["chain_family"], "evm");
        assert_eq!(profile["normalized_wallet"], lower);
        assert_eq!(profile["solana_onchain_supported"], false);
        assert!(profile["shillbot"]["raw"].is_null());

        let cw = build_evm_credit_web_response(&format!("eip155:8453:{mixed}"), lower);
        assert_eq!(cw["chain_family"], "evm");
        assert_eq!(cw["normalized_wallet"], lower);
        assert_eq!(cw["solana_only"], true);
        assert_eq!(cw["has_standing"], false);
        assert!(cw["position"].is_null());
    }

    #[test]
    fn e7_4_generate_video_docs_and_args_describe_base_solana_x402_v2() {
        let tool = SwarmTipsMcp::declared_tools()
            .into_iter()
            .find(|t| t.name == "generate_video")
            .expect("generate_video declared");
        let desc = tool.description.as_deref().expect("description present");
        assert!(desc.contains("Base"));
        assert!(desc.contains("Solana"));
        assert!(desc.contains("x402 v2"));
        assert!(desc.contains("Payment-Signature"));
        let lower = desc.to_lowercase();
        assert!(!lower.contains("ethereum"));
        assert!(!lower.contains("polygon"));
        assert!(!lower.contains("tx_signature"));

        let schema = serde_json::to_value(&tool.input_schema).expect("schema json");
        let tx_doc = schema["properties"]["tx_signature"]["description"]
            .as_str()
            .expect("tx_signature description present");
        assert!(tx_doc.contains("x402 v2"));
        assert!(tx_doc.contains("Payment-Signature"));
        assert!(tx_doc.contains("Base or Solana"));

        // Wire compatibility: both `payment_signature` alias and `tx_signature` deserialize.
        let by_alias: GenerateVideoArgs = serde_json::from_value(serde_json::json!({
            "prompt": "demo",
            "payment_signature": "b64-payload"
        }))
        .expect("payment_signature alias deserializes");
        assert_eq!(by_alias.tx_signature.as_deref(), Some("b64-payload"));
    }
}
