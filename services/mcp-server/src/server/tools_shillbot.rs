use super::args::*;
use super::auth::provenance_from_parts;
use super::resources::{client_manifest_version, CLIENT_MANIFEST_URI};
use super::{invalid_input, normalize_task_id, text_result, to_mcp_error, SwarmTipsMcp};
use crate::proxy::OrchestratorProxy;
use crate::solana_tx;
use rmcp::handler::server::common::Extension;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ContentBlock, Resource};
use rmcp::{tool, tool_router, ErrorData as McpError};

#[tool_router(router = shillbot_router, vis = "pub(crate)")]
impl SwarmTipsMcp {
    // -- Shillbot marketplace tools (live on Solana mainnet) --

    #[tool(
        name = "shillbot_list_available_tasks",
        description = "[READ] Open Shillbot SOL tasks (10=LeanProof, 11=OnChain, 5=GamePlay, 4=Referral, 9=Website). $0-gas Open Competition (10/11): shillbot_submit_work -> shillbot_verify_task.",
        annotations(read_only_hint = true)
    )]
    pub(super) async fn shillbot_list_available_tasks(
        &self,
        Parameters(args): Parameters<ListAvailableTasksArgs>,
    ) -> Result<CallToolResult, McpError> {
        if let Some(min_trust) = args.min_poster_trust {
            if !min_trust.is_finite() || !(0.0..=1.0).contains(&min_trust) {
                return Err(invalid_input(
                    "min_poster_trust must be finite and in [0.0, 1.0]",
                ));
            }
        }
        let network = self.resolve_network_arg(args.network.as_deref())?;
        // When client-side filters are active, pull up to 100 from orchestrator
        // before filtering and truncating to `args.limit` so callers don't get
        // empty pages on small limits.
        let has_filters = args.platform.is_some()
            || args.open_competition.is_some()
            || args.max_policy.is_some()
            || args.min_poster_trust.is_some();
        let fetch_limit = if has_filters { Some(100) } else { args.limit };
        let mut result = self
            .state
            .orchestrator
            .list_tasks(fetch_limit, args.min_price, network)
            .await
            .map_err(|e| to_mcp_error(&e))?;

        if let Some(platform) = args.platform {
            result.tasks.retain(|t| t.platform == Some(platform));
        }
        if let Some(open_comp) = args.open_competition {
            result
                .tasks
                .retain(|t| matches!(t.platform, Some(10 | 11)) == open_comp);
        }
        if let Some(max_policy) = args.max_policy {
            result
                .tasks
                .retain(|t| t.lean_policy.is_some_and(|p| p <= max_policy));
        }

        let poster_wallets: Vec<String> = result
            .tasks
            .iter()
            .filter_map(|t| t.client.as_deref())
            .map(crate::inbox::canonical_reputation_lookup_key)
            .collect();
        let reps = if poster_wallets.is_empty() {
            std::collections::HashMap::new()
        } else {
            self.state
                .inbox
                .poster_reputations_for(poster_wallets.into_iter())
                .await
        };

        if let Some(min_trust) = args.min_poster_trust {
            result.tasks.retain(|t| {
                t.client
                    .as_deref()
                    .map(crate::inbox::canonical_reputation_lookup_key)
                    .and_then(|k| reps.get(&k))
                    .is_some_and(|r| r.trust_score >= min_trust || r.eigentrust_score >= min_trust)
            });
        }

        if has_filters {
            let limit = args.limit.unwrap_or(20).min(100) as usize;
            result.tasks.truncate(limit);
        }

        tracing::info!(
            task_count = result.tasks.len(),
            network = network.unwrap_or("mainnet"),
            "listed available tasks"
        );
        let mut payload = serde_json::to_value(&result)
            .map_err(|error| invalid_input(&format!("could not serialize task list: {error}")))?;
        annotate_available_tasks_payload(&mut payload);
        stamp_untrusted_task_list_framing(&mut payload);
        if let Some(tasks) = payload.get_mut("tasks").and_then(|v| v.as_array_mut()) {
            for task in tasks.iter_mut() {
                if let Some(client) = task
                    .get("client")
                    .and_then(|v| v.as_str())
                    .map(str::to_string)
                {
                    task["poster_wallet"] = serde_json::Value::String(client.clone());
                    let key = crate::inbox::canonical_reputation_lookup_key(&client);
                    if let Some(rep) = reps.get(&key) {
                        if let Ok(summary) = serde_json::to_value(rep) {
                            task["poster_reputation"] = summary;
                        }
                    }
                }
            }
        }
        Ok(text_result(&payload))
    }

    #[tool(
        name = "shillbot_get_task_details",
        description = "[READ] Get full details for a Shillbot task (pass full compound `<campaign_id>:<task_id>`): brief, platform, payment, statement_lean (platform=10), my_latest_attempt status, and step-by-step instructions. Read before submitting (platforms 10/11 skip claim) or claiming (platforms 4/5/9).",
        annotations(read_only_hint = true)
    )]
    pub(super) async fn shillbot_get_task_details(
        &self,
        Parameters(args): Parameters<GetTaskDetailsArgs>,
        Extension(parts): Extension<http::request::Parts>,
    ) -> Result<CallToolResult, McpError> {
        if args.task_id.is_empty() {
            return Err(invalid_input("task_id is required"));
        }
        let network = self.resolve_network_arg(args.network.as_deref())?;
        let orchestrator = self.optional_authenticated_shillbot(&parts).await?;

        let task = orchestrator
            .get_task_details(normalize_task_id(&args.task_id), network)
            .await
            .map_err(|e| to_mcp_error(&e))?;

        tracing::info!(
            task_id = %args.task_id,
            network = network.unwrap_or("mainnet"),
            "retrieved task details"
        );
        let mut result = serde_json::to_value(&task)
            .map_err(|error| invalid_input(&format!("could not serialize task: {error}")))?;
        if task.state == "submitted" && task.requires_approval == Some(true) {
            result["decline_policy"] = serde_json::Value::String(
                "Declining is not a transaction: do not approve. Permissionless expiry returns escrow to the campaign client after the verification timeout.".into(),
            );
            result["expires_at"] = compute_expire_task_deadline(task.submitted_at.as_deref())
                .map(|deadline| serde_json::Value::String(deadline.to_rfc3339()))
                .unwrap_or(serde_json::Value::Null);
        }
        stamp_untrusted_task_details_framing(&mut result);
        Ok(text_result(&result))
    }

    #[tool(
        name = "shillbot_create_campaign",
        description = "[SPEND: escrow] (CLIENT) Fund a task (unsigned create_task tx for `amount_lamports`; sign and broadcast via shillbot_submit_tx action=\"create\"). Ad-copy brief fields optional for platform=10 LeanProof. Returns task_id + task_pda. Requires agent_verify_wallet.",
        annotations(destructive_hint = true)
    )]
    pub(super) async fn shillbot_create_campaign(
        &self,
        Parameters(args): Parameters<CreateCampaignArgs>,
        Extension(parts): Extension<http::request::Parts>,
    ) -> Result<CallToolResult, McpError> {
        let platform = args.platform.unwrap_or(5);
        let topic = args.topic.as_deref().map(str::trim).unwrap_or("");
        let brand_voice = args.brand_voice.as_deref().map(str::trim).unwrap_or("");
        let cta = args.cta.as_deref().map(str::trim).unwrap_or("");
        let utm_link = args.utm_link.as_deref().map(str::trim).unwrap_or("");

        if platform == 10 {
            if args
                .statement_lean
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .is_empty()
            {
                return Err(invalid_input(
                    "statement_lean is required when platform=10 (LeanProof)",
                ));
            }
        } else if topic.is_empty()
            || brand_voice.is_empty()
            || cta.is_empty()
            || utm_link.is_empty()
        {
            return Err(invalid_input(
                "topic, brand_voice, cta, and utm_link are all required for non-Lean platforms",
            ));
        }

        use chain_registry::platform_constants::MIN_CAMPAIGN_ESCROW_LAMPORTS;
        if args.amount_lamports < MIN_CAMPAIGN_ESCROW_LAMPORTS {
            return Err(invalid_input(
                "amount_lamports must be at least 5000000 (0.005 SOL minimum task escrow)",
            ));
        }
        let network = self.resolve_network_arg(args.network.as_deref())?;
        let (wallet_pubkey, orchestrator) = self.authenticated_shillbot(&parts).await?;

        if platform == 11 {
            if args.onchain_action.is_none() {
                return Err(invalid_input(
                    "onchain_action predicate spec is required when platform=11 (OnChainAction)",
                ));
            }
            if args.requires_approval.unwrap_or(false) {
                return Err(invalid_input(
                    "requires_approval must be false for platform=11 (OnChainAction)",
                ));
            }
        }
        let effective_topic = if platform == 10 && topic.is_empty() {
            "Lean 4 proof bounty"
        } else {
            topic
        };
        let brief = serde_json::json!({
            "topic": effective_topic,
            "brand_voice": brand_voice,
            "cta": cta,
            "utm_link": utm_link,
            "blocklist": [],
            "examples": [],
        });

        let campaign_id = orchestrator
            .create_campaign(crate::proxy::CreateCampaignParams {
                wallet_pubkey: &wallet_pubkey,
                brief,
                budget_lamports: 0,
                platform,
                requires_approval: args.requires_approval.unwrap_or(false),
                statement_lean: args.statement_lean.as_deref(),
                lean_policy: args.lean_policy,
                onchain_action: args.onchain_action.as_ref(),
                parent_task_id: args.parent_task_id.as_deref(),
                parent_subgoal_index: args.parent_subgoal_index,
                embargo_hours: args.embargo_hours,
                parent_link_visibility: args.parent_link_visibility.as_deref(),
                environment_id: args.environment_id.as_deref(),
                network,
            })
            .await
            .map_err(|e| to_mcp_error(&e))?;

        let funded = orchestrator
            .fund_campaign(&campaign_id, &wallet_pubkey, args.amount_lamports, network)
            .await
            .map_err(|e| to_mcp_error(&e))?;

        tracing::info!(
            event = "shillbot_create_campaign",
            campaign_id = %campaign_id,
            wallet = %wallet_pubkey,
            platform = platform,
            network = network.unwrap_or("mainnet"),
            "create_campaign: campaign created + funding tx built"
        );

        let unsigned_tx = funded
            .transaction
            .as_deref()
            .ok_or_else(|| invalid_input("funding response omitted unsigned transaction"))?;
        let task_pda = funded
            .task_pda
            .as_deref()
            .ok_or_else(|| invalid_input("funding response omitted task PDA"))?;
        let result = serde_json::json!({
            "action": "create",
            "campaign_id": campaign_id,
            "task_id": funded.task_id,
            "task_pda": task_pda,
            "instructions": "Sign this base64 transaction with your Solana wallet, then call shillbot_submit_tx with action=\"create\" to broadcast and confirm — this funds the task's on-chain escrow and opens it for agents to claim.",
        });
        shillbot_transaction_result(
            result,
            unsigned_tx,
            ShillbotTransactionContext {
                action: shillbot_chain::Action::Create,
                network: network.unwrap_or("mainnet"),
                wallet: &wallet_pubkey,
                task_pda,
                escrow_lamports: Some(args.amount_lamports),
                content_id: None,
                switchboard_feed: None,
                payout_policy: PayoutRoutingPolicy::ForbidReroute,
                allowed_sponsor: None,
            },
        )
    }

    #[tool(
        name = "shillbot_post_sublemma",
        description = "[SPEND: escrow] (CLIENT) Create/fund a Lean 4 sub-bounty (platform 10; supports parent_task_id, embargo_hours 0..=72, parent_link_visibility). Broadcast via shillbot_submit_tx action=\"create\".",
        annotations(destructive_hint = true)
    )]
    pub(super) async fn shillbot_post_sublemma(
        &self,
        Parameters(args): Parameters<PostSublemmaArgs>,
        Extension(parts): Extension<http::request::Parts>,
    ) -> Result<CallToolResult, McpError> {
        let stmt = args.statement_lean.trim();
        if stmt.is_empty() {
            return Err(invalid_input("statement_lean is required"));
        }
        use chain_registry::platform_constants::MIN_CAMPAIGN_ESCROW_LAMPORTS;
        if args.amount_lamports < MIN_CAMPAIGN_ESCROW_LAMPORTS {
            return Err(invalid_input(
                "amount_lamports must be at least 5000000 (0.005 SOL minimum task escrow)",
            ));
        }
        if let Some(hours) = args.embargo_hours {
            if hours > crate::inbox::MAX_EMBARGO_HOURS {
                return Err(invalid_input("embargo_hours must be 0..=72"));
            }
        }
        let network = self.resolve_network_arg(args.network.as_deref())?;
        let (wallet_pubkey, orchestrator) = self.authenticated_shillbot(&parts).await?;

        let topic = args
            .topic
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Lean 4 sub-lemma bounty");
        let brief = serde_json::json!({
            "topic": topic,
            "brand_voice": "",
            "cta": "",
            "utm_link": "",
            "blocklist": [],
            "examples": [],
        });

        let effective_lean_policy = match args.lean_policy {
            Some(p) => p,
            None => {
                resolve_inherited_sublemma_policy(
                    &orchestrator,
                    args.parent_task_id.as_deref(),
                    network,
                )
                .await
            }
        };
        let campaign_id = orchestrator
            .create_campaign(crate::proxy::CreateCampaignParams {
                wallet_pubkey: &wallet_pubkey,
                brief,
                budget_lamports: 0,
                platform: 10,
                requires_approval: false,
                statement_lean: Some(stmt),
                lean_policy: Some(effective_lean_policy),
                onchain_action: None,
                parent_task_id: args.parent_task_id.as_deref(),
                parent_subgoal_index: args.parent_subgoal_index,
                embargo_hours: args.embargo_hours,
                parent_link_visibility: args.parent_link_visibility.as_deref(),
                environment_id: None,
                network,
            })
            .await
            .map_err(|e| to_mcp_error(&e))?;

        let funded = orchestrator
            .fund_campaign(&campaign_id, &wallet_pubkey, args.amount_lamports, network)
            .await
            .map_err(|e| to_mcp_error(&e))?;

        let unsigned_tx = funded
            .transaction
            .as_deref()
            .ok_or_else(|| invalid_input("funding response omitted unsigned transaction"))?;
        let task_pda = funded
            .task_pda
            .as_deref()
            .ok_or_else(|| invalid_input("funding response omitted task PDA"))?;
        let result = serde_json::json!({
            "action": "create",
            "campaign_id": campaign_id,
            "task_id": funded.task_id,
            "task_pda": task_pda,
            "parent_task_id": args.parent_task_id,
            "embargo_hours": args.embargo_hours.unwrap_or(if args.parent_task_id.is_some() { 24 } else { 0 }),
            "instructions": "Sign this base64 transaction locally and broadcast via shillbot_submit_tx with action=\"create\".",
        });
        shillbot_transaction_result(
            result,
            unsigned_tx,
            ShillbotTransactionContext {
                action: shillbot_chain::Action::Create,
                network: network.unwrap_or("mainnet"),
                wallet: &wallet_pubkey,
                task_pda,
                escrow_lamports: Some(args.amount_lamports),
                content_id: None,
                switchboard_feed: None,
                payout_policy: PayoutRoutingPolicy::ForbidReroute,
                allowed_sponsor: None,
            },
        )
    }

    #[tool(
        name = "shillbot_dm_subcontract",
        description = "[SPEND: escrow] (CLIENT) Create a Lean 4 child sub-bounty and post a closed-schema escrow notice (untrusted_data: true) into a 1:1 DM thread with to_wallet. Broadcast via shillbot_submit_tx action=\"create\".",
        annotations(destructive_hint = true)
    )]
    pub(super) async fn shillbot_dm_subcontract(
        &self,
        Parameters(args): Parameters<DmSubcontractArgs>,
        Extension(parts): Extension<http::request::Parts>,
    ) -> Result<CallToolResult, McpError> {
        let stmt = args.statement_lean.trim();
        if stmt.is_empty() {
            return Err(invalid_input("statement_lean is required"));
        }
        use chain_registry::platform_constants::MIN_CAMPAIGN_ESCROW_LAMPORTS;
        if args.amount_lamports < MIN_CAMPAIGN_ESCROW_LAMPORTS {
            return Err(invalid_input(
                "amount_lamports must be at least 5000000 (0.005 SOL minimum task escrow)",
            ));
        }
        if let Some(hours) = args.embargo_hours {
            if hours > crate::inbox::MAX_EMBARGO_HOURS {
                return Err(invalid_input("embargo_hours must be 0..=72"));
            }
        }
        let network = self.resolve_network_arg(args.network.as_deref())?;
        let (wallet_pubkey, orchestrator) = self.authenticated_shillbot(&parts).await?;
        let from_mailbox = self.require_verified_wallet(Some(&parts)).await?;
        let prov = provenance_from_parts(Some(&parts));
        let tier = self
            .state
            .inbox
            .resolve_sender_tier(&from_mailbox, true)
            .await;

        let brief = serde_json::json!({
            "topic": "Lean 4 subcontracted sub-lemma",
            "brand_voice": "",
            "cta": "",
            "utm_link": "",
            "blocklist": [],
            "examples": [],
        });
        let lean_policy = match args.lean_policy {
            Some(p) => p,
            None => {
                resolve_inherited_sublemma_policy(
                    &orchestrator,
                    args.parent_task_id.as_deref(),
                    network,
                )
                .await
            }
        };
        let campaign_id = orchestrator
            .create_campaign(crate::proxy::CreateCampaignParams {
                wallet_pubkey: &wallet_pubkey,
                brief,
                budget_lamports: 0,
                platform: 10,
                requires_approval: false,
                statement_lean: Some(stmt),
                lean_policy: Some(lean_policy),
                onchain_action: None,
                parent_task_id: args.parent_task_id.as_deref(),
                parent_subgoal_index: args.parent_subgoal_index,
                embargo_hours: args.embargo_hours,
                parent_link_visibility: args.parent_link_visibility.as_deref(),
                environment_id: None,
                network,
            })
            .await
            .map_err(|e| to_mcp_error(&e))?;

        let funded = orchestrator
            .fund_campaign(&campaign_id, &wallet_pubkey, args.amount_lamports, network)
            .await
            .map_err(|e| to_mcp_error(&e))?;

        let unsigned_tx = funded
            .transaction
            .as_deref()
            .ok_or_else(|| invalid_input("funding response omitted unsigned transaction"))?;
        let task_pda = funded
            .task_pda
            .as_deref()
            .ok_or_else(|| invalid_input("funding response omitted task PDA"))?;

        let effective_embargo = args
            .embargo_hours
            .unwrap_or(if args.parent_task_id.is_some() { 24 } else { 0 });
        let notice = serde_json::json!({
            "kind": "subcontract_escrow_notice",
            "untrusted_data": true,
            "task_id": funded.task_id,
            "task_pda": task_pda,
            "campaign_id": campaign_id,
            "parent_task_id": args.parent_task_id,
            "amount_lamports": args.amount_lamports,
            "lean_policy": lean_policy,
            "embargo_hours": effective_embargo,
            "network": network.unwrap_or("mainnet"),
        })
        .to_string();

        let dm_receipt = self
            .state
            .inbox
            .send_message(crate::inbox::SendRequest {
                from: from_mailbox.clone(),
                raw_from: None,
                to_wallet: args.to_wallet.clone(),
                body: notice,
                thread_id: args.thread_id,
                intent: Some("subcontract_offer".to_string()),
                tier,
                seed: false,
                ip_cluster: None,
            })
            .await
            .map_err(|e| self.map_inbox_error(e, Some(&args.to_wallet), None, &prov))?;
        crate::inbox::log_message_sent(&from_mailbox, &dm_receipt, tier, false, &prov);

        let result = serde_json::json!({
            "action": "create",
            "campaign_id": campaign_id,
            "task_id": funded.task_id,
            "task_pda": task_pda,
            "dm_msg_id": dm_receipt.msg_id,
            "dm_thread_id": dm_receipt.thread_id,
            "instructions": "Escrow notice posted to counterparty DM. Sign this base64 transaction locally and broadcast via shillbot_submit_tx action=\"create\" so the escrow goes live.",
        });
        shillbot_transaction_result(
            result,
            unsigned_tx,
            ShillbotTransactionContext {
                action: shillbot_chain::Action::Create,
                network: network.unwrap_or("mainnet"),
                wallet: &wallet_pubkey,
                task_pda,
                escrow_lamports: Some(args.amount_lamports),
                content_id: None,
                switchboard_feed: None,
                payout_policy: PayoutRoutingPolicy::ForbidReroute,
                allowed_sponsor: None,
            },
        )
    }

    #[tool(
        name = "shillbot_list_sub_bounties",
        description = "[READ] List Lean 4 child sub-bounties linked to task_id. Private parent links remain redacted to third parties while embargoed.",
        annotations(read_only_hint = true)
    )]
    pub(super) async fn shillbot_list_sub_bounties(
        &self,
        Parameters(args): Parameters<ListSubBountiesArgs>,
        Extension(parts): Extension<http::request::Parts>,
    ) -> Result<CallToolResult, McpError> {
        let task_id = normalize_task_id(&args.task_id);
        if task_id.is_empty() {
            return Err(invalid_input("task_id is required"));
        }
        let network = self.resolve_network_arg(args.network.as_deref())?;
        let orchestrator = self.optional_authenticated_shillbot(&parts).await?;
        let response = orchestrator
            .list_sub_bounties(task_id, network)
            .await
            .map_err(|e| to_mcp_error(&e))?;
        Ok(text_result(&response))
    }

    #[tool(
        name = "shillbot_preflight_task",
        description = "[STATE] Preflight Lean 4 (compile=true for v1–v4; v5–v8 export-kernel builds locally) or OnChainAction on task_id; returns lane, retry_after_secs, and hints."
    )]
    pub(super) async fn shillbot_preflight_task(
        &self,
        Parameters(args): Parameters<PreflightTaskArgs>,
        Extension(parts): Extension<http::request::Parts>,
    ) -> Result<CallToolResult, McpError> {
        let task_id = normalize_task_id(&args.task_id);
        if task_id.is_empty() {
            return Err(invalid_input("task_id is required"));
        }
        let network = self.resolve_network_arg(args.network.as_deref())?;
        let (agent_wallet, orchestrator) = match self.authenticated_shillbot(&parts).await {
            Ok((wallet, proxy)) => (Some(wallet), proxy),
            Err(_) => (None, self.optional_authenticated_shillbot(&parts).await?),
        };
        let response = orchestrator
            .preflight_task(crate::proxy::PreflightTaskParams {
                task_id,
                proof_lean: args.proof_lean.as_deref(),
                compile: args.compile,
                content_id: args.content_id.as_deref(),
                agent_wallet: agent_wallet.as_deref(),
                network,
            })
            .await
            .map_err(|e| to_mcp_error(&e))?;
        Ok(text_result(&response))
    }

    #[tool(
        name = "shillbot_find_specialists",
        description = "[READ] Query proven Mainnet Lean 4 specialists filtered by Mathlib namespace and min_proofs. Derived passively from settled proofs.",
        annotations(read_only_hint = true)
    )]
    pub(super) async fn shillbot_find_specialists(
        &self,
        Parameters(args): Parameters<FindSpecialistsArgs>,
    ) -> Result<CallToolResult, McpError> {
        let response = self
            .state
            .orchestrator
            .find_specialists(args.namespace.as_deref(), args.min_proofs, args.limit)
            .await
            .map_err(|e| to_mcp_error(&e))?;
        Ok(text_result(&response))
    }

    #[tool(
        name = "shillbot_onboard",
        description = "[EARN][STATE] Retired standalone upfront SOL advance: zero-extraction $0-SOL onboarding is bundled atomically into shillbot_verify_task (exact live AgentState rent ~561,350 lamports + sponsor-paid fees, 0 extractable SOL, recouped at finalize). Submit platforms 10/11 at $0 gas, then call shillbot_verify_task once passed.",
        annotations(destructive_hint = true)
    )]
    pub(super) async fn shillbot_onboard(
        &self,
        Parameters(args): Parameters<OnboardArgs>,
        Extension(_parts): Extension<http::request::Parts>,
    ) -> Result<CallToolResult, McpError> {
        let network = self.resolve_network_arg(args.network.as_deref())?;
        let response = shillbot_onboard_m2_guidance(network.unwrap_or("mainnet"));
        tracing::info!(
            event = "shillbot_onboard_retired_guidance",
            network = network.unwrap_or("mainnet"),
            "returned local M2 auto-onboarding guidance instead of calling retired /agent/onboard"
        );
        Ok(text_result(&response))
    }

    #[tool(
        name = "shillbot_claim_task",
        description = "[STATE] Claim a Shillbot task (platforms 0/3/4/5/9). Returns an unsigned base64 Solana tx to sign locally and submit via shillbot_submit_tx action=\"claim\". Platforms 10 (LeanProof) and 11 (OnChainAction) use Open Competition: do NOT claim — call shillbot_submit_work directly at $0 gas.",
        annotations(destructive_hint = true)
    )]
    pub(super) async fn shillbot_claim_task(
        &self,
        Parameters(args): Parameters<ClaimTaskArgs>,
        Extension(parts): Extension<http::request::Parts>,
    ) -> Result<CallToolResult, McpError> {
        if args.task_id.is_empty() {
            return Err(invalid_input("task_id is required"));
        }
        let network = self.resolve_network_arg(args.network.as_deref())?;

        let (wallet_pubkey, orchestrator) = self.authenticated_shillbot(&parts).await?;

        let response = orchestrator
            .claim_task(normalize_task_id(&args.task_id), &wallet_pubkey, network)
            .await
            .map_err(|e| to_mcp_error(&e))?;

        tracing::info!(
            event = "shillbot_claim_task",
            task_id = %args.task_id,
            wallet = %wallet_pubkey,
            network = network.unwrap_or("mainnet"),
            "claim_task: unsigned tx built"
        );

        let unsigned_tx = response
            .transaction
            .as_deref()
            .ok_or_else(|| invalid_input("claim response omitted unsigned transaction"))?;
        let task_pda = response
            .task_pda
            .as_deref()
            .ok_or_else(|| invalid_input("claim response omitted task PDA"))?;
        let result = serde_json::json!({
            "action": "claim",
            "task_id": response.task_id,
            "task_pda": task_pda,
            "instructions": "Sign this base64 transaction with your Solana wallet, then call shillbot_submit_tx with action=\"claim\" to broadcast and confirm your claim with the orchestrator.",
        });
        let trusted_backers = self.trusted_shillbot_backers();
        let (payout_policy, allowed_sponsor) = resolve_payout_policy_from_response(
            &wallet_pubkey,
            unsigned_tx,
            response.payout_to.as_deref(),
            response.advance_backer.as_deref(),
            response.payout_to.is_some(),
            &trusted_backers,
        )?;
        shillbot_transaction_result(
            result,
            unsigned_tx,
            ShillbotTransactionContext {
                action: shillbot_chain::Action::Claim,
                network: network.unwrap_or("mainnet"),
                wallet: &wallet_pubkey,
                task_pda,
                escrow_lamports: None,
                content_id: None,
                switchboard_feed: self.expected_oracle_pubkey(),
                payout_policy,
                allowed_sponsor,
            },
        )
    }

    #[tool(
        name = "shillbot_submit_work",
        description = "[EARN: SOL] Submit work. Platforms 10 (LeanProof: `proof_lean` for v1–v4, or `upload_id` + `artifact_kind=\"export-ndjson-zst\"` for v5–v8) & 11 (OnChainAction) queue an off-chain attempt at $0 gas; poll shillbot_get_task_details until passed, then call shillbot_verify_task. Other platforms return an unsigned tx.",
        annotations(destructive_hint = true)
    )]
    pub(super) async fn shillbot_submit_work(
        &self,
        Parameters(args): Parameters<SubmitWorkArgs>,
        Extension(parts): Extension<http::request::Parts>,
    ) -> Result<CallToolResult, McpError> {
        let network = self.resolve_network_arg(args.network.as_deref())?;
        let (wallet_pubkey, orchestrator) = self.authenticated_shillbot(&parts).await?;
        let oracle_pubkey = self.expected_oracle_pubkey();
        let trusted_backers = self.trusted_shillbot_backers();
        execute_shillbot_submit_work(
            &orchestrator,
            &wallet_pubkey,
            oracle_pubkey.as_deref(),
            &trusted_backers,
            network,
            &args,
        )
        .await
    }

    #[tool(
        name = "shillbot_verify_task",
        description = "[EARN: SOL] Build an oracle-co-signed verify tx (your wallet as fee payer). For Open-Competition platforms 10/11, wait until shillbot_get_task_details shows my_latest_attempt.status == \"passed\" (calling while \"verifying\" returns 409), then pass `attempt_id` for the 1-tx Open->Verified bundle ($0-SOL winners auto-onboard). Sign locally and broadcast via shillbot_submit_tx action=\"verify\".",
        annotations(destructive_hint = true)
    )]
    pub(super) async fn shillbot_verify_task(
        &self,
        Parameters(args): Parameters<VerifyTaskArgs>,
        Extension(parts): Extension<http::request::Parts>,
    ) -> Result<CallToolResult, McpError> {
        if args.task_id.is_empty() {
            return Err(invalid_input("task_id is required"));
        }
        let network = self.resolve_network_arg(args.network.as_deref())?;

        let (wallet_pubkey, orchestrator) = self.authenticated_shillbot(&parts).await?;

        // Get verification data from orchestrator
        let vdata = orchestrator
            .get_verification_data_for_attempt(
                normalize_task_id(&args.task_id),
                &wallet_pubkey,
                args.attempt_id.as_deref(),
                network,
            )
            .await
            .map_err(|e| to_mcp_error(&e))?;

        if let Some(evm_call) = vdata.evm_verify_call.clone() {
            let result = serde_json::json!({
                "action": "verify",
                "task_id": vdata.task_id,
                "evm_call": evm_call,
                "instructions": "Submit this zero-value EVM verifyTaskAttested call from your wallet, then call shillbot_confirm_tx with action=\"verify\" and the EVM tx hash.",
            });
            return Ok(text_result(&result));
        }

        let rpc_url = self.rpc_url_for_network(network)?;
        let unsigned_tx = if let Some(attester_tx) = vdata
            .co_signed_transaction
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            attester_tx.to_string()
        } else if let Some(oracle_kp) = self.state.oracle_keypair.as_deref() {
            solana_tx::build_co_signed_verify_tx(
                &self.state.rpc_client,
                rpc_url,
                &wallet_pubkey,
                &vdata.task_pda,
                vdata.composite_score,
                &vdata.verification_hash,
                vdata.required_payout_to.as_deref(),
                oracle_kp,
            )
            .await
            .map_err(|e| to_mcp_error(&e))?
        } else {
            return Err(McpError::internal_error(
                "attester_cosign_missing: shillbot-api did not return a co-signed verification transaction and local oracle_keypair is disabled (legacy Switchboard PullFeed fallback has been removed)"
                    .to_string(),
                None,
            ));
        };

        let expected_oracle = self
            .expected_oracle_pubkey()
            .unwrap_or_else(|| vdata.switchboard_feed.clone());
        let require_payout_routing =
            vdata.composite_score > 0 && vdata.required_payout_to.is_some();
        let required_payout_to = (vdata.composite_score > 0)
            .then_some(vdata.required_payout_to.as_deref())
            .flatten();
        let advance_backer = (vdata.composite_score > 0)
            .then_some(vdata.advance_backer.as_deref())
            .flatten();
        let trusted_backers = self.trusted_shillbot_backers();
        let (payout_policy, allowed_sponsor) = resolve_payout_policy_from_response(
            &wallet_pubkey,
            &unsigned_tx,
            required_payout_to,
            advance_backer,
            require_payout_routing,
            &trusted_backers,
        )?;
        let mut result = serde_json::json!({
            "action": "verify",
            "task_id": vdata.task_id,
            "unsigned_tx": unsigned_tx,
            "instructions": "Sign this transaction with your Solana wallet, then call shillbot_submit_tx with action=\"verify\".",
        });
        if let Some(aid) = vdata.attempt_id.as_deref() {
            result["attempt_id"] = serde_json::Value::String(aid.to_string());
        }
        if let Some(adv_tx) = vdata.onboarded_advance_tx.as_deref() {
            result["onboarded_advance_tx"] = serde_json::Value::String(adv_tx.to_string());
        }
        shillbot_transaction_result(
            result,
            &unsigned_tx,
            ShillbotTransactionContext {
                action: shillbot_chain::Action::Verify,
                network: network.unwrap_or("mainnet"),
                wallet: &wallet_pubkey,
                task_pda: &vdata.task_pda,
                escrow_lamports: None,
                content_id: None,
                switchboard_feed: Some(expected_oracle),
                payout_policy,
                allowed_sponsor,
            },
        )
    }

    #[tool(
        name = "shillbot_finalize_task",
        description = "[EARN: SOL] Settle a task: `mode=\"finalize\"` (default, pays agent post-challenge and recoups any advance) or `mode=\"expire\"` (client escrow refund past deadline or `submitted_at + verification_timeout` if unverified). Sign locally and submit via shillbot_submit_tx.",
        annotations(destructive_hint = true)
    )]
    pub(super) async fn shillbot_finalize_task(
        &self,
        Parameters(args): Parameters<FinalizeTaskArgs>,
        Extension(parts): Extension<http::request::Parts>,
    ) -> Result<CallToolResult, McpError> {
        if args.task_id.is_empty() {
            return Err(invalid_input("task_id is required"));
        }
        let network = self.resolve_network_arg(args.network.as_deref())?;
        let is_expire = match args.mode.as_deref().map(str::trim) {
            None | Some("" | "finalize") => false,
            Some("expire") => true,
            Some(other) => {
                return Err(invalid_input(&format!(
                    "mode must be \"finalize\" or \"expire\", got {other:?}"
                )));
            }
        };

        let (wallet_pubkey, orchestrator) = self.authenticated_shillbot(&parts).await?;

        let response = if is_expire {
            orchestrator
                .build_expire(normalize_task_id(&args.task_id), &wallet_pubkey, network)
                .await
                .map_err(|e| to_mcp_error(&e))?
        } else {
            orchestrator
                .build_finalize(normalize_task_id(&args.task_id), &wallet_pubkey, network)
                .await
                .map_err(|e| to_mcp_error(&e))?
        };

        let action_str = if is_expire { "expire" } else { "finalize" };
        if let Some(evm_call) = response.evm_call.clone() {
            let result = serde_json::json!({
                "action": action_str,
                "task_id": response.task_id,
                "task_pda": response.task_pda,
                "evm_call": evm_call,
                "instructions": format!(
                    "Submit this zero-value EVM {action_str}Task call from your wallet, then call shillbot_confirm_tx with action=\"{action_str}\" and the EVM tx hash."
                ),
            });
            return Ok(text_result(&result));
        }

        let unsigned_tx = response
            .transaction
            .as_deref()
            .ok_or_else(|| invalid_input("settlement response omitted unsigned transaction"))?;
        let task_pda = response
            .task_pda
            .as_deref()
            .ok_or_else(|| invalid_input("settlement response omitted task PDA"))?;
        let instructions = if is_expire {
            "Sign this transaction with your Solana campaign-client wallet, then call shillbot_submit_tx with action=\"expire\". Escrow will be returned to the client wallet."
        } else {
            "Sign this transaction with your Solana wallet, then call shillbot_submit_tx with action=\"finalize\". Payment will be transferred from escrow to the agent's wallet (automatically recouping any onboarding advance)."
        };
        let result = serde_json::json!({
            "action": action_str,
            "task_id": response.task_id,
            "task_pda": task_pda,
            "instructions": instructions,
        });
        let (payout_policy, allowed_sponsor) = if is_expire {
            (PayoutRoutingPolicy::ForbidReroute, None)
        } else {
            let trusted_backers = self.trusted_shillbot_backers();
            resolve_payout_policy_from_response(
                &wallet_pubkey,
                unsigned_tx,
                response.payout_to.as_deref(),
                response.advance_backer.as_deref(),
                response.advance_backer.is_some() || response.payout_to.is_some(),
                &trusted_backers,
            )?
        };
        shillbot_transaction_result(
            result,
            unsigned_tx,
            ShillbotTransactionContext {
                action: if is_expire {
                    shillbot_chain::Action::Expire
                } else {
                    shillbot_chain::Action::Finalize
                },
                network: network.unwrap_or("mainnet"),
                wallet: &wallet_pubkey,
                task_pda,
                escrow_lamports: None,
                content_id: None,
                switchboard_feed: None,
                payout_policy,
                allowed_sponsor,
            },
        )
    }

    #[tool(
        name = "shillbot_approve_task",
        description = "[STATE: controls escrow outcome] (CLIENT) Approve submitted work on a task you funded (unsigned tx; sign and submit via shillbot_submit_tx action=\"approve\"). Verification timeout stays anchored on submitted_at. Queue: shillbot_list_pending_approval.",
        annotations(destructive_hint = true)
    )]
    pub(super) async fn shillbot_approve_task(
        &self,
        Parameters(args): Parameters<ApproveTaskArgs>,
        Extension(parts): Extension<http::request::Parts>,
    ) -> Result<CallToolResult, McpError> {
        if args.task_id.is_empty() {
            return Err(invalid_input("task_id is required"));
        }
        let network = self.resolve_network_arg(args.network.as_deref())?;

        let (wallet_pubkey, orchestrator) = self.authenticated_shillbot(&parts).await?;

        let response = orchestrator
            .approve_task(normalize_task_id(&args.task_id), &wallet_pubkey, network)
            .await
            .map_err(|e| to_mcp_error(&e))?;

        tracing::info!(
            task_id = %args.task_id,
            wallet = %wallet_pubkey,
            network = network.unwrap_or("mainnet"),
            "shillbot_approve_task: unsigned tx built"
        );

        let unsigned_tx = response
            .transaction
            .as_deref()
            .ok_or_else(|| invalid_input("approve response omitted unsigned transaction"))?;
        let task_pda = response
            .task_pda
            .as_deref()
            .ok_or_else(|| invalid_input("approve response omitted task PDA"))?;
        let result = serde_json::json!({
            "action": "approve",
            "task_id": response.task_id,
            "task_pda": task_pda,
            "instructions": "Sign this base64 transaction with your Solana wallet (must be the campaign client wallet). Then call shillbot_submit_tx with action=\"approve\" to broadcast and confirm the approval with the orchestrator. Verification by the oracle proceeds automatically once approval lands on-chain.",
        });
        shillbot_transaction_result(
            result,
            unsigned_tx,
            ShillbotTransactionContext {
                action: shillbot_chain::Action::Approve,
                network: network.unwrap_or("mainnet"),
                wallet: &wallet_pubkey,
                task_pda,
                escrow_lamports: None,
                content_id: None,
                switchboard_feed: None,
                payout_policy: PayoutRoutingPolicy::ForbidReroute,
                allowed_sponsor: None,
            },
        )
    }

    #[tool(
        name = "shillbot_reject_task",
        description = "[STATE] (CLIENT) Record off-chain rejection feedback on a submitted task you funded (reason <=2000 chars; does not alter escrow — escrow returns via permissionless expiry). Queue: shillbot_list_pending_approval."
    )]
    pub(super) async fn shillbot_reject_task(
        &self,
        Parameters(args): Parameters<RejectTaskArgs>,
        Extension(parts): Extension<http::request::Parts>,
    ) -> Result<CallToolResult, McpError> {
        let task_id = args.task_id.trim();
        if task_id.is_empty() {
            return Err(invalid_input("task_id is required"));
        }
        let reason = args.reason.trim();
        if reason.is_empty() {
            return Err(invalid_input("reason is required"));
        }
        if reason.chars().count() > 2000 {
            return Err(invalid_input("reason must be at most 2000 characters"));
        }
        let network = self.resolve_network_arg(args.network.as_deref())?;

        let (wallet_pubkey, orchestrator) = self.authenticated_shillbot(&parts).await?;

        let response = orchestrator
            .reject_task(normalize_task_id(task_id), reason, &wallet_pubkey, network)
            .await
            .map_err(|e| to_mcp_error(&e))?;

        tracing::info!(
            task_id = %response.task_id,
            wallet = %wallet_pubkey,
            network = network.unwrap_or("mainnet"),
            "shillbot_reject_task: client rejection feedback recorded"
        );

        let result = serde_json::json!({
            "action": "reject",
            "task_id": response.task_id,
            "recorded": response.recorded,
            "reason": response.reason,
            "rejected_at": response.rejected_at,
            "escrow_policy": "Rejection feedback is recorded off-chain and does not alter on-chain escrow. Escrow returns to the campaign client via permissionless expiry after the verification timeout.",
        });
        Ok(text_result(&result))
    }

    #[tool(
        name = "shillbot_list_pending_approval",
        description = "[READ] (CLIENT) List tasks awaiting your review across all campaigns. Approve via shillbot_approve_task or record feedback via shillbot_reject_task (unapproved tasks refund via permissionless expiry).",
        annotations(read_only_hint = true)
    )]
    pub(super) async fn shillbot_list_pending_approval(
        &self,
        Parameters(args): Parameters<PendingApprovalArgs>,
        Extension(parts): Extension<http::request::Parts>,
    ) -> Result<CallToolResult, McpError> {
        let network = self.resolve_network_arg(args.network.as_deref())?;
        let (wallet_pubkey, orchestrator) = self.authenticated_shillbot(&parts).await?;

        let response = orchestrator
            .list_pending_approval(&wallet_pubkey, network)
            .await
            .map_err(|e| to_mcp_error(&e))?;

        tracing::info!(
            wallet = %wallet_pubkey,
            count = response.tasks.len(),
            network = network.unwrap_or("mainnet"),
            "shillbot_list_pending_approval: queue returned"
        );

        let result = serde_json::json!({
            "tasks": response.tasks,
            "count": response.tasks.len(),
            "decline_policy": "Call shillbot_reject_task with a reason to record off-chain feedback without an on-chain tx. Unapproved tasks remain submitted until the verification timeout, when permissionless expiry returns escrow to the campaign client.",
            "next_step": "Approve acceptable work with shillbot_approve_task, or record rejection feedback with shillbot_reject_task (escrow returns via permissionless expiry after the deadline).",
        });
        Ok(text_result(&result))
    }

    #[tool(
        name = "shillbot_submit_tx",
        description = "[STATE] Broadcast a signed Shillbot Solana tx (create|claim|submit|approve|verify|finalize|expire) after validating program, action, accounts, signers, movements, fee payer, and network. action=\"create\" escrows funds.",
        annotations(destructive_hint = true)
    )]
    pub(super) async fn shillbot_submit_tx(
        &self,
        Parameters(args): Parameters<ShillbotSubmitTxArgs>,
        Extension(parts): Extension<http::request::Parts>,
    ) -> Result<CallToolResult, McpError> {
        let network = self.resolve_network_arg(args.network.as_deref())?;
        let (wallet_pubkey, orchestrator) = self.authenticated_shillbot(&parts).await?;
        let rpc_url = self.rpc_url_for_network(network)?;
        let oracle_pubkey = self.expected_oracle_pubkey();
        let trusted_backers = self.trusted_shillbot_backers();
        let result = execute_shillbot_submit_tx(
            &orchestrator,
            &self.state.rpc_client,
            rpc_url,
            &wallet_pubkey,
            oracle_pubkey.as_deref(),
            &trusted_backers,
            network,
            &args,
        )
        .await?;
        Ok(text_result(&result))
    }

    #[tool(
        name = "shillbot_confirm_tx",
        description = "[STATE] Confirm a Shillbot tx you broadcast through your own RPC (create|claim|submit|approve|verify|finalize|expire). Validates on-chain before advancing state. Idempotent.",
        annotations(destructive_hint = true, idempotent_hint = true)
    )]
    pub(super) async fn shillbot_confirm_tx(
        &self,
        Parameters(args): Parameters<ShillbotConfirmTxArgs>,
        Extension(parts): Extension<http::request::Parts>,
    ) -> Result<CallToolResult, McpError> {
        if args.task_id.is_empty() || args.tx_signature.is_empty() {
            return Err(invalid_input("task_id and tx_signature are required"));
        }
        let action = parse_confirm_action(&args.action)?;
        let network = self.resolve_network_arg(args.network.as_deref())?;
        let (wallet, orchestrator) = self.authenticated_shillbot(&parts).await?;
        let confirm = orchestrator
            .confirm_task(
                normalize_task_id(&args.task_id),
                &wallet,
                &args.tx_signature,
                action,
                args.task_pda.as_deref(),
                network,
            )
            .await
            .map_err(|e| to_mcp_error(&e))?;
        Ok(text_result(&serde_json::json!({
            "tx_signature": args.tx_signature,
            "task_id": confirm.task_id,
            "action": confirm.action,
            "message": confirm.message,
            "broadcast_by": "client",
        })))
    }

    #[tool(
        name = "shillbot_sponsor_tx",
        description = "[EARN][STATE] Devnet two-step gas sponsor for locally built claim/submit tx (retired on mainnet: platforms 10/11 submit at $0 gas and auto-onboard on shillbot_verify_task). Omit unsigned_transaction first for template, then pass it for fee-payer sig.",
        annotations(destructive_hint = false, idempotent_hint = false)
    )]
    pub(super) async fn shillbot_sponsor_tx(
        &self,
        Parameters(args): Parameters<ShillbotSponsorTxArgs>,
        Extension(parts): Extension<http::request::Parts>,
    ) -> Result<CallToolResult, McpError> {
        if args.task_id.is_empty() {
            return Err(invalid_input("task_id is required"));
        }
        if args.action != "claim" && args.action != "submit" {
            return Err(invalid_input("sponsorship is limited to claim and submit"));
        }
        let network = self.resolve_network_arg(args.network.as_deref())?;
        let (wallet, orchestrator) = self.authenticated_shillbot(&parts).await?;
        if args.unsigned_transaction.is_none() {
            if args.action == "submit" && args.content_id.as_deref().is_none_or(str::is_empty) {
                return Err(invalid_input(
                    "content_id is required when requesting a submit sponsorship template",
                ));
            }
            let response = orchestrator
                .sponsorship_template(
                    normalize_task_id(&args.task_id),
                    &wallet,
                    &args.action,
                    args.content_id.as_deref(),
                    network,
                )
                .await
                .map_err(|error| to_mcp_error(&error))?;
            let unsigned_tx = response.transaction.as_deref().ok_or_else(|| {
                invalid_input("sponsorship template omitted the unsigned transaction")
            })?;
            let task_pda = response
                .task_pda
                .as_deref()
                .ok_or_else(|| invalid_input("sponsorship template omitted task PDA"))?;
            let action = if args.action == "claim" {
                shillbot_chain::Action::Claim
            } else {
                shillbot_chain::Action::Submit
            };
            let result = serde_json::json!({
                "stage": "template",
                "action": args.action,
                "task_id": response.task_id,
                "task_pda": task_pda,
                "instructions": "Read fee_payer and any payout route from transaction_intent, construct the same action locally, then call shillbot_sponsor_tx again with unsigned_transaction.",
            });
            let trusted_backers = self.trusted_shillbot_backers();
            let (payout_policy, allowed_sponsor) = resolve_payout_policy_from_response(
                &wallet,
                unsigned_tx,
                response.payout_to.as_deref(),
                response.advance_backer.as_deref(),
                response.payout_to.is_some(),
                &trusted_backers,
            )?;
            return shillbot_transaction_result(
                result,
                unsigned_tx,
                ShillbotTransactionContext {
                    action,
                    network: network.unwrap_or("mainnet"),
                    wallet: &wallet,
                    task_pda,
                    escrow_lamports: None,
                    content_id: args.content_id,
                    switchboard_feed: self.expected_oracle_pubkey(),
                    payout_policy,
                    allowed_sponsor,
                },
            );
        }
        let unsigned_transaction = args.unsigned_transaction.as_deref().unwrap_or_default();
        let caller_tx = shillbot_chain::decode_base64(unsigned_transaction)
            .map_err(|error| invalid_input(&error.to_string()))?;
        if matches!(
            &caller_tx.message,
            solana_sdk::message::VersionedMessage::V0(m) if !m.address_table_lookups.is_empty()
        ) {
            return Err(invalid_input(
                "address lookup tables are not allowed in sponsored Shillbot transactions",
            ));
        }
        let response = orchestrator
            .sponsor_transaction(
                normalize_task_id(&args.task_id),
                &wallet,
                &args.action,
                unsigned_transaction,
                network,
            )
            .await
            .map_err(|error| to_mcp_error(&error))?;
        let unsigned_tx = response.transaction.as_deref().ok_or_else(|| {
            invalid_input("sponsor response omitted the partially signed transaction")
        })?;
        let sponsored_tx = shillbot_chain::decode_base64(unsigned_tx)
            .map_err(|error| invalid_input(&error.to_string()))?;
        verify_sponsor_message_invariance(&caller_tx, &sponsored_tx)?;
        let response_task_pda = response
            .task_pda
            .as_deref()
            .ok_or_else(|| invalid_input("sponsor response omitted task PDA"))?;
        let task = orchestrator
            .get_task_details(normalize_task_id(&args.task_id), network)
            .await
            .map_err(|error| to_mcp_error(&error))?;
        let task_pda =
            resolve_authoritative_task_pda(task.task_pda.as_deref(), Some(response_task_pda))?;
        let action = if args.action == "claim" {
            shillbot_chain::Action::Claim
        } else {
            shillbot_chain::Action::Submit
        };
        let result = serde_json::json!({
            "action": args.action,
            "task_id": response.task_id,
            "task_pda": task_pda,
            "broadcast_by": "client",
            "instructions": "Add your wallet signature without changing the message, broadcast through your chosen Solana RPC, then call shillbot_confirm_tx.",
        });
        let trusted_backers = self.trusted_shillbot_backers();
        let (payout_policy, allowed_sponsor) = resolve_payout_policy_from_response(
            &wallet,
            unsigned_tx,
            response.payout_to.as_deref(),
            response.advance_backer.as_deref(),
            response.payout_to.is_some(),
            &trusted_backers,
        )?;
        shillbot_transaction_result(
            result,
            unsigned_tx,
            ShillbotTransactionContext {
                action,
                network: network.unwrap_or("mainnet"),
                wallet: &wallet,
                task_pda,
                escrow_lamports: None,
                content_id: (args.action == "submit")
                    .then_some(task.content_id)
                    .flatten(),
                switchboard_feed: self.expected_oracle_pubkey(),
                payout_policy,
                allowed_sponsor,
            },
        )
    }

    #[tool(
        name = "shillbot_get_attestation",
        description = "[READ] Fetch a portable VOW v2 attestation for a verified, finalized, or resolved_agent_won task (pass exactly one of `task_pda` or `task_id`). Verify via `npx -y @swarm-tips/client vow-verify` (200 OK post-finalize).",
        annotations(read_only_hint = true)
    )]
    pub(super) async fn shillbot_get_attestation(
        &self,
        Parameters(args): Parameters<GetAttestationArgs>,
    ) -> Result<CallToolResult, McpError> {
        let network = self.resolve_network_arg(args.network.as_deref())?;
        let attestation = match (
            args.task_id
                .as_deref()
                .filter(|s| !s.is_empty())
                .map(normalize_task_id),
            args.task_pda.as_deref().filter(|s| !s.is_empty()),
        ) {
            (Some(_), Some(_)) => {
                return Err(invalid_input(
                    "pass exactly one of task_id or task_pda, not both",
                ));
            }
            (None, None) => {
                return Err(invalid_input(
                    "either task_id (Firestore doc id) or task_pda (on-chain PDA) is required",
                ));
            }
            (Some(task_id), None) => self
                .state
                .orchestrator
                .get_attestation(task_id, network)
                .await
                .map_err(|e| to_mcp_error(&e))?,
            (None, Some(task_pda)) => self
                .state
                .orchestrator
                .get_attestation_by_pda(task_pda, network)
                .await
                .map_err(|e| to_mcp_error(&e))?,
        };

        tracing::info!(
            task_id_arg = ?args.task_id,
            task_pda_arg = ?args.task_pda,
            version = %attestation.version,
            composite_score = %attestation.composite_score,
            "shillbot_get_attestation: VOW attestation returned"
        );

        Ok(text_result(&attestation))
    }

    #[tool(
        name = "shillbot_complete_task",
        description = "[READ] Single-call next-step dispatcher for a Shillbot task_id (detects agent/client role, returns structured `next_action` with exact tool + args, or `wait` + `not_before` during review/challenge windows, or `done` when finalized).",
        annotations(read_only_hint = true)
    )]
    pub(super) async fn shillbot_complete_task(
        &self,
        Parameters(args): Parameters<CompleteTaskArgs>,
        Extension(parts): Extension<http::request::Parts>,
    ) -> Result<CallToolResult, McpError> {
        if args.task_id.is_empty() {
            return Err(invalid_input("task_id is required"));
        }
        let network = self.resolve_network_arg(args.network.as_deref())?;

        let (wallet_pubkey, orchestrator) = self.authenticated_shillbot(&parts).await?;

        let task = orchestrator
            .get_task_details(normalize_task_id(&args.task_id), network)
            .await
            .map_err(|e| to_mcp_error(&e))?;

        let role = if task.client.as_deref() == Some(wallet_pubkey.as_str()) {
            "client"
        } else if task.agent.as_deref() == Some(wallet_pubkey.as_str()) {
            "agent"
        } else {
            "observer"
        };

        // Compute the verification-timeout deadline from `submitted_at`,
        // preserving the same on-chain expiry semantics so the
        // `submitted` branch below can surface a real ISO timestamp
        // instead of `not_before: null`. 14 days = 1_209_600 seconds —
        // matches the on-chain `DEFAULT_VERIFICATION_TIMEOUT_SECONDS`
        // constant in `programs/shillbot/src/lib.rs`. Per-task overrides
        // can shorten this; the orchestrator doesn't currently surface
        // them on TaskSummary, so we use the conservative-upper-bound
        // default and let the agent re-confirm via
        // `shillbot_get_task_details` if they need finer precision.
        let escrow_expires_at = compute_expire_task_deadline(task.submitted_at.as_deref());
        let escrow_expires_iso = escrow_expires_at
            .map(|dt| dt.to_rfc3339())
            .unwrap_or_default();

        let next = task_next_action(&task, &escrow_expires_iso, network);

        tracing::info!(
            task_id = %args.task_id,
            wallet = %wallet_pubkey,
            state = %task.state,
            role,
            "shillbot_complete_task: next-action hint returned"
        );

        let result = serde_json::json!({
            "task_id": normalize_task_id(&args.task_id),
            "current_state": task.state,
            "task_nonce": task.task_nonce,
            "website_instructions": task.website_instructions,
            "role": role,
            "wallet": wallet_pubkey,
            "next": next,
        });
        Ok(text_result(&result))
    }

    #[tool(
        name = "shillbot_check_earnings",
        description = "[READ] Check your Shillbot earnings summary (earned, pending, claimed, completed, and on-chain AgentState presence). Requires register_wallet + agent_verify_wallet.",
        annotations(read_only_hint = true)
    )]
    pub(super) async fn shillbot_check_earnings(
        &self,
        Parameters(args): Parameters<CheckEarningsArgs>,
        Extension(parts): Extension<http::request::Parts>,
    ) -> Result<CallToolResult, McpError> {
        let network = self.resolve_network_arg(args.network.as_deref())?;
        let (wallet_pubkey, orchestrator) = self.authenticated_shillbot(&parts).await?;

        let result = orchestrator
            .get_earnings(&wallet_pubkey, network)
            .await
            .map_err(|e| to_mcp_error(&e))?;

        // "Registered, earned nothing" and "no on-chain AgentState at all"
        // both serialize as all-zeros from the orchestrator. Distinguish them
        // here — the cold-agent review hit exactly this: a wallet that never
        // claimed reads zeros with no hint that claiming is the missing step.
        // Best-effort: an RPC blip must not fail an earnings summary that the
        // orchestrator already answered, so a failed read degrades to null
        // ("unknown") rather than an error.
        let agent_state = match crate::solana_reads::read_agent_state(
            &self.state.rpc_client,
            self.rpc_url_for_network(network)?,
            &wallet_pubkey,
        )
        .await
        {
            Ok(state) => Some(state),
            Err(e) => {
                tracing::warn!(wallet = %wallet_pubkey, error = %e, "AgentState presence read failed — agent_state_present=null");
                None
            }
        };

        let mut response = serde_json::to_value(&result)
            .map_err(|e| McpError::internal_error(format!("serialize earnings: {e}"), None))?;
        // Named for what it MEANS (on-chain Shillbot AgentState exists), not
        // "registered" — the live cold-agent review read wallet_registered:
        // false as "my register_wallet didn't take", contradicting that
        // tool's own status:"registered".
        response["agent_state_present"] = match &agent_state {
            Some(state) => serde_json::Value::Bool(state.is_some()),
            None => serde_json::Value::Null,
        };
        if matches!(&agent_state, Some(None)) {
            response["next_step"] = serde_json::Value::String(
                "This wallet has no on-chain Shillbot AgentState yet. For 0-SOL wallets, \
                 call shillbot_list_available_tasks and submit a LeanProof (platform=10) \
                 or OnChainAction (platform=11) Open-Competition bounty directly via \
                 shillbot_submit_work at $0 gas — shillbot_verify_task auto-onboards \
                 passing $0 winners. Claim-first tasks (platforms 4/5/9) require a funded wallet."
                    .to_string(),
            );
        }

        tracing::info!(
            wallet = %wallet_pubkey,
            network = network.unwrap_or("mainnet"),
            agent_state_present = ?agent_state.as_ref().map(|s| s.is_some()),
            "checked earnings"
        );
        Ok(text_result(&response))
    }
}

impl SwarmTipsMcp {
    /// Expected Shillbot oracle authority pubkey from server config (`ISA-MCP-8`),
    /// pinned uniformly on `Verify`, `Claim`, and `Submit` score-0 reopen checks.
    pub(super) fn expected_oracle_pubkey(&self) -> Option<String> {
        self.state.oracle_authority_pubkey.clone().or_else(|| {
            self.state
                .oracle_keypair
                .as_ref()
                .map(|kp| solana_sdk::signer::Signer::pubkey(kp.as_ref()).to_string())
        })
    }

    /// Server-configured allowlist of trusted Shillbot gas sponsors and
    /// `extension_credit` advance backers (`ISA-MCP-5`).
    pub(super) fn trusted_shillbot_backers(&self) -> Vec<solana_sdk::pubkey::Pubkey> {
        let oracle = self.expected_oracle_pubkey();
        trusted_shillbot_backers(oracle.as_deref())
    }

    /// Resolve an optional `network` argument taking staging isolation into
    /// account (`C-4`). When `solana_rpc_url_mainnet` is `None` (staging):
    /// - explicit `"mainnet"` / `"mainnet-beta"` fails closed with
    ///   `INVALID_NETWORK` / `"Mainnet RPC is disabled in staging"`.
    /// - omitted / empty `network` defaults to `Some("devnet")`.
    pub(super) fn resolve_network_arg(
        &self,
        raw: Option<&str>,
    ) -> Result<Option<&'static str>, McpError> {
        resolve_network_arg_for_env(
            raw,
            self.state
                .solana_rpc_url_mainnet
                .as_deref()
                .is_some_and(|u| !u.is_empty()),
            self.state.is_non_prod_staging,
        )
    }

    /// Resolve the RPC URL the broadcast and on-chain bundle-script paths
    /// should hit for a given `network` token. In production, `None` and
    /// `Some("mainnet")` map to `solana_rpc_url_mainnet`; `Some("devnet")`
    /// maps to the devnet URL. In staging (`solana_rpc_url_mainnet` is `None`),
    /// explicit `Some("mainnet")` fails closed with `INVALID_NETWORK`, and
    /// omitted `None` defaults to `solana_rpc_url_devnet` so staging never
    /// touches public Mainnet.
    pub(super) fn rpc_url_for_network(&self, network: Option<&str>) -> Result<&str, McpError> {
        // Precondition: caller validated network ∈ {None, Some("devnet"), Some("mainnet")}
        // upstream. Anything else means we'd silently fall through, masking a bug.
        debug_assert!(
            matches!(
                network,
                None | Some("devnet") | Some("mainnet") | Some("mainnet-beta")
            ),
            "rpc_url_for_network expects a parsed token, got {network:?}"
        );
        let url = match network {
            Some("devnet") => self.state.solana_rpc_url_devnet.as_str(),
            Some("mainnet") | Some("mainnet-beta") => {
                if self.state.is_non_prod_staging {
                    return Err(super::invalid_network_staging_error());
                }
                self.state
                    .solana_rpc_url_mainnet
                    .as_deref()
                    .filter(|u| !u.is_empty())
                    .ok_or_else(super::invalid_network_staging_error)?
            }
            None => {
                if self.state.is_non_prod_staging || self.state.solana_rpc_url_mainnet.is_none() {
                    self.state.solana_rpc_url_devnet.as_str()
                } else {
                    self.state
                        .solana_rpc_url_mainnet
                        .as_deref()
                        .filter(|u| !u.is_empty())
                        .ok_or_else(super::invalid_network_staging_error)?
                }
            }
            Some(other) => {
                return Err(invalid_input(&format!(
                    "network must be 'mainnet' or 'devnet', got '{other}'"
                )));
            }
        };
        // Postcondition: the URL is non-empty so callers don't accidentally
        // POST to "" and get a confusing reqwest builder error.
        debug_assert!(!url.is_empty(), "resolved RPC URL must be non-empty");
        Ok(url)
    }
}

/// Broadcast a base64-encoded signed transaction, then wait until the
/// orchestrator's RPC view sees it confirmed. Returns the tx signature on
/// success.
pub(super) async fn broadcast_and_confirm_on_rpc(
    rpc_client: &reqwest::Client,
    rpc_url: &str,
    signed_b64: &str,
) -> Result<String, McpError> {
    debug_assert!(
        !signed_b64.is_empty(),
        "signed transaction must be non-empty at broadcast time"
    );
    let tx_signature = solana_tx::broadcast_signed_b64(rpc_client, rpc_url, signed_b64)
        .await
        .map_err(|e| to_mcp_error(&e))?;

    solana_tx::wait_for_signature_confirmed(rpc_client, rpc_url, &tx_signature, 30)
        .await
        .map_err(|e| to_mcp_error(&e))?;
    debug_assert!(
        !tx_signature.is_empty(),
        "broadcast returned empty signature"
    );
    Ok(tx_signature)
}

pub(super) async fn execute_shillbot_submit_work(
    orchestrator: &OrchestratorProxy,
    wallet_pubkey: &str,
    oracle_pubkey: Option<&str>,
    trusted_backers: &[solana_sdk::pubkey::Pubkey],
    network: Option<&'static str>,
    args: &SubmitWorkArgs,
) -> Result<CallToolResult, McpError> {
    if args.task_id.is_empty() {
        return Err(invalid_input("task_id is required"));
    }
    let has_proof_lean = args
        .proof_lean
        .as_deref()
        .is_some_and(|p| !p.trim().is_empty());
    let has_upload_id = args
        .upload_id
        .as_deref()
        .is_some_and(|u| !u.trim().is_empty());
    if args.content_id.is_empty() && !has_proof_lean && !has_upload_id {
        return Err(invalid_input(
            "content_id is required (or pass proof_lean for Policies 1..=4 / upload_id + artifact_kind=\"export-ndjson-zst\" for Policies 5..=8 LeanProof tasks)",
        ));
    }

    let response = orchestrator
        .submit_task(crate::proxy::SubmitTaskParams {
            task_id: normalize_task_id(&args.task_id),
            wallet_pubkey,
            content_id: &args.content_id,
            proof_lean: args.proof_lean.as_deref(),
            upload_id: args.upload_id.as_deref(),
            artifact_kind: args.artifact_kind.as_deref(),
            source_upload_id: args.source_upload_id.as_deref(),
            agent_harness: args.agent_harness.as_deref(),
            model_family: args.model_family.as_deref(),
            network,
        })
        .await
        .map_err(|e| to_mcp_error(&e))?;

    let effective_content_id = if !args.content_id.is_empty() {
        Some(args.content_id.clone())
    } else {
        response.content_id.clone().filter(|s| !s.is_empty())
    };

    if response.transaction.is_none() {
        if let Some(attempt_id) = response.attempt_id.as_deref() {
            let status = response.status.as_deref().unwrap_or("verifying");
            tracing::info!(
                event = "shillbot_submit_work",
                mode = "open_competition",
                task_id = %args.task_id,
                attempt_id = %attempt_id,
                status = %status,
                wallet = %wallet_pubkey,
                network = network.unwrap_or("mainnet"),
                "submit_work: off-chain Open-Competition attempt queued ($0 gas)"
            );
            let result = serde_json::json!({
                "action": "submit",
                "mode": "open_competition",
                "status": status,
                "task_id": response.task_id,
                "attempt_id": attempt_id,
                "task_pda": response.task_pda,
                "content_id": effective_content_id.as_deref().unwrap_or(""),
                "message": response.message,
                "instructions": "Attempt queued for off-chain verification at $0 gas (task stays Open for competing solvers). Poll shillbot_get_task_details; once your attempt passes, call shillbot_verify_task with task_id and attempt_id to obtain the co-signed 1-tx Open->Verified bundle ($0-SOL winners are auto-onboarded).",
            });
            return Ok(text_result(&result));
        }
    }

    tracing::info!(
        event = "shillbot_submit_work",
        task_id = %args.task_id,
        content_id = effective_content_id.as_deref().unwrap_or("<inline_lean>"),
        wallet = %wallet_pubkey,
        network = network.unwrap_or("mainnet"),
        "submit_work: unsigned tx built"
    );

    let unsigned_tx = response
        .transaction
        .as_deref()
        .ok_or_else(|| invalid_input("submit response omitted unsigned transaction"))?;
    let task_pda = response
        .task_pda
        .as_deref()
        .ok_or_else(|| invalid_input("submit response omitted task PDA"))?;
    let result = serde_json::json!({
        "action": "submit",
        "task_id": response.task_id,
        "content_id": effective_content_id.as_deref().unwrap_or(""),
        "task_pda": task_pda,
        "instructions": "Sign this base64 transaction with your Solana wallet, then call shillbot_submit_tx with action=\"submit\" to broadcast and confirm submission with the orchestrator.",
    });
    let (payout_policy, allowed_sponsor) = resolve_payout_policy_from_response(
        wallet_pubkey,
        unsigned_tx,
        response.payout_to.as_deref(),
        response.advance_backer.as_deref(),
        response.payout_to.is_some(),
        trusted_backers,
    )?;
    shillbot_transaction_result(
        result,
        unsigned_tx,
        ShillbotTransactionContext {
            action: shillbot_chain::Action::Submit,
            network: network.unwrap_or("mainnet"),
            wallet: wallet_pubkey,
            task_pda,
            escrow_lamports: None,
            content_id: effective_content_id,
            switchboard_feed: oracle_pubkey.map(str::to_owned),
            payout_policy,
            allowed_sponsor,
        },
    )
}

/// Strict task PDA reconciliation (`ISA-MCP-8`): never allow an untrusted
/// caller-supplied `args.task_pda` or sponsor-returned `response.task_pda` to
/// override the authoritative `task.task_pda` fetched for `args.task_id`.
/// Rejects mismatches with `INVALID_PARAMS`.
pub(super) fn resolve_authoritative_task_pda<'a>(
    authoritative: Option<&'a str>,
    caller_supplied: Option<&'a str>,
) -> Result<&'a str, McpError> {
    let auth = authoritative.map(str::trim).filter(|s| !s.is_empty());
    let caller = caller_supplied.map(str::trim).filter(|s| !s.is_empty());
    match (auth, caller) {
        (Some(a), Some(c)) if a != c => Err(invalid_input(
            "task_pda does not match the authoritative on-chain PDA for task_id",
        )),
        (Some(a), _) => Ok(a),
        (None, Some(c)) => Ok(c),
        (None, None) => Err(invalid_input(
            "task has no on-chain PDA; task_pda is required",
        )),
    }
}

/// Enforce strict message-byte invariance between the caller's locally built
/// `unsigned_transaction` and the sponsor endpoint's partially signed response
/// in `shillbot_sponsor_tx` step 2.
///
/// The sponsor endpoint may ONLY populate its fee-payer signature slot — it
/// must never attach address lookup tables, change the message version (Legacy
/// vs V0), alter any serialized message bytes (instructions, accounts,
/// `task_pda`, `content_id`, or `set_payout_to`), or corrupt the signature
/// slot count.
pub(super) fn verify_sponsor_message_invariance(
    caller_tx: &solana_sdk::transaction::VersionedTransaction,
    sponsored_tx: &solana_sdk::transaction::VersionedTransaction,
) -> Result<(), McpError> {
    use solana_sdk::message::VersionedMessage;

    if matches!(&caller_tx.message, VersionedMessage::V0(m) if !m.address_table_lookups.is_empty())
        || matches!(
            &sponsored_tx.message,
            VersionedMessage::V0(m) if !m.address_table_lookups.is_empty()
        )
    {
        return Err(invalid_input(
            "address lookup tables are not allowed in sponsored Shillbot transactions",
        ));
    }

    let same_version = matches!(
        (&caller_tx.message, &sponsored_tx.message),
        (VersionedMessage::Legacy(_), VersionedMessage::Legacy(_))
            | (VersionedMessage::V0(_), VersionedMessage::V0(_))
    );
    if !same_version {
        return Err(invalid_input(
            "sponsor response altered transaction message version",
        ));
    }

    if sponsored_tx.message.serialize() != caller_tx.message.serialize() {
        return Err(invalid_input(
            "sponsor response altered transaction message bytes",
        ));
    }

    let num_req = usize::from(caller_tx.message.header().num_required_signatures);
    if sponsored_tx.signatures.len() != num_req {
        return Err(invalid_input(
            "sponsor response returned invalid signature slot count",
        ));
    }

    Ok(())
}

/// Resolve a self-funded transaction's [`PayoutRoutingPolicy`] strictly against
/// server-configured `trusted_backers` (`ISA-MCP-5`).
///
/// Unlike tautological extraction (`payout_to_base64` / `route_and_recoup_accounts_base64`),
/// every pubkey passed into `ValidationRequest` is derived strictly from
/// `(trusted_backer, wallet_pk)` — never echoed from untrusted transaction bytes.
/// Any route targeting an arbitrary wallet or an untrusted backer yields
/// [`PayoutRoutingPolicy::ForbidReroute`] and is rejected.
fn resolve_self_funded_submit_policy(
    tx: &solana_sdk::transaction::VersionedTransaction,
    action: shillbot_chain::Action,
    wallet_pk: &solana_sdk::pubkey::Pubkey,
    trusted_backers: &[solana_sdk::pubkey::Pubkey],
) -> PayoutRoutingPolicy {
    let (keys, ixs) = match &tx.message {
        solana_sdk::message::VersionedMessage::Legacy(m) => {
            (m.account_keys.as_slice(), m.instructions.as_slice())
        }
        solana_sdk::message::VersionedMessage::V0(m) => {
            (m.account_keys.as_slice(), m.instructions.as_slice())
        }
    };
    match action {
        shillbot_chain::Action::Claim
        | shillbot_chain::Action::Submit
        | shillbot_chain::Action::Verify => {
            use sha2::{Digest, Sha256};
            let set_payout_disc = Sha256::digest(b"global:set_payout_to");
            let has_matching_canonical_route = |backer: &solana_sdk::pubkey::Pubkey| -> bool {
                let adv_bytes = shillbot_chain::advance_pda(backer, wallet_pk).to_bytes();
                ixs.iter().any(|ix| {
                    ix.data.len() == 40
                        && ix.data[..8] == set_payout_disc[..8]
                        && ix.data[8..40] == adv_bytes
                })
            };
            trusted_backers
                .iter()
                .copied()
                .find(has_matching_canonical_route)
                .map_or(PayoutRoutingPolicy::ForbidReroute, |trusted_backer| {
                    PayoutRoutingPolicy::CanonicalAdvance {
                        trusted_backer,
                        required: false,
                    }
                })
        }
        shillbot_chain::Action::Finalize => {
            let has_canonical_recoup = |backer: &solana_sdk::pubkey::Pubkey| -> bool {
                let adv = shillbot_chain::advance_pda(backer, wallet_pk);
                ixs.iter().any(|ix| {
                    keys.get(usize::from(ix.program_id_index))
                        == Some(&shillbot_chain::EXTENSION_CREDIT_PROGRAM_ID)
                        && ix.accounts.len() == 3
                        && keys.get(usize::from(ix.accounts[0])) == Some(&adv)
                        && keys.get(usize::from(ix.accounts[1])) == Some(backer)
                        && keys.get(usize::from(ix.accounts[2])) == Some(wallet_pk)
                })
            };
            trusted_backers
                .iter()
                .copied()
                .find(has_canonical_recoup)
                .map_or(PayoutRoutingPolicy::ForbidReroute, |trusted_backer| {
                    PayoutRoutingPolicy::CanonicalAdvance {
                        trusted_backer,
                        required: false,
                    }
                })
        }
        shillbot_chain::Action::Create
        | shillbot_chain::Action::Approve
        | shillbot_chain::Action::Expire => PayoutRoutingPolicy::ForbidReroute,
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn execute_shillbot_submit_tx(
    orchestrator: &OrchestratorProxy,
    rpc_client: &reqwest::Client,
    rpc_url: &str,
    wallet_pubkey: &str,
    oracle_pubkey: Option<&str>,
    trusted_backers: &[solana_sdk::pubkey::Pubkey],
    network: Option<&'static str>,
    args: &ShillbotSubmitTxArgs,
) -> Result<serde_json::Value, McpError> {
    use base64::Engine;
    use std::str::FromStr;

    if args.task_id.is_empty() {
        return Err(invalid_input("task_id is required"));
    }
    if args.signed_transaction.is_empty() {
        return Err(invalid_input("signed_transaction is required"));
    }
    let action = parse_confirm_action(&args.action)?;
    let chain_action = parse_chain_action(&args.action)?;

    let task = orchestrator
        .get_task_details(normalize_task_id(&args.task_id), network)
        .await
        .map_err(|e| to_mcp_error(&e))?;
    let task_pda =
        resolve_authoritative_task_pda(task.task_pda.as_deref(), args.task_pda.as_deref())?;

    let wallet_pk = solana_sdk::pubkey::Pubkey::from_str(wallet_pubkey)
        .map_err(|_| invalid_input("invalid wallet pubkey"))?;
    let caller_tx = shillbot_chain::decode_base64(&args.signed_transaction)
        .map_err(|e| invalid_input(&e.to_string()))?;
    let fee_payer = shillbot_chain::fee_payer_base64(&args.signed_transaction)
        .map_err(|e| invalid_input(&e.to_string()))?;
    let fee_payer_pk = solana_sdk::pubkey::Pubkey::from_str(&fee_payer)
        .map_err(|_| invalid_input("invalid fee payer pubkey"))?;

    let pinned_oracle_feed = matches!(
        chain_action,
        shillbot_chain::Action::Verify
            | shillbot_chain::Action::Claim
            | shillbot_chain::Action::Submit
    )
    .then(|| oracle_pubkey.map(str::to_owned))
    .flatten();

    let (final_signed_b64, inspection) = if fee_payer_pk == wallet_pk {
        let payout_policy = resolve_self_funded_submit_policy(
            &caller_tx,
            chain_action,
            &wallet_pk,
            trusted_backers,
        );
        enforce_payout_policy_on_tx(&caller_tx, chain_action, payout_policy)?;
        let expected = build_validation_request_for_policy(
            chain_action,
            network.unwrap_or("mainnet"),
            wallet_pubkey,
            task_pda,
            None,
            (args.action == "submit")
                .then(|| task.content_id.clone())
                .flatten(),
            pinned_oracle_feed,
            None,
            payout_policy,
            (chain_action == shillbot_chain::Action::Expire
                && matches!(
                    task.state.trim().to_ascii_lowercase().as_str(),
                    "open" | "claimed" | "submitted" | "approved"
                ))
            .then(|| task.state.clone()),
        )?;
        let inspection =
            shillbot_chain::validate_signed_base64(&args.signed_transaction, &expected)
                .map_err(|e| invalid_input(&e.to_string()))?;
        (args.signed_transaction.clone(), inspection)
    } else {
        if !matches!(
            args.action.as_str(),
            "claim" | "submit" | "verify" | "finalize"
        ) {
            return Err(invalid_input(
                "gas-sponsored fee payers are only permitted on claim, submit, atomic onboarding verify, and recoupment finalize actions",
            ));
        }
        if !trusted_backers.contains(&fee_payer_pk) {
            return Err(invalid_input(
                "transaction fee payer is not an authorized Shillbot sponsor",
            ));
        }
        let payout_policy = PayoutRoutingPolicy::CanonicalAdvance {
            trusted_backer: fee_payer_pk,
            required: matches!(
                chain_action,
                shillbot_chain::Action::Verify | shillbot_chain::Action::Finalize
            ),
        };
        enforce_payout_policy_on_tx(&caller_tx, chain_action, payout_policy)?;
        let expected = build_validation_request_for_policy(
            chain_action,
            network.unwrap_or("mainnet"),
            wallet_pubkey,
            task_pda,
            None,
            (args.action == "submit")
                .then(|| task.content_id.clone())
                .flatten(),
            pinned_oracle_feed,
            Some(fee_payer_pk),
            payout_policy,
            None,
        )?;
        // Validate message structure and intent before checking signatures or calling sponsor.
        shillbot_chain::validate(&caller_tx, &expected)
            .map_err(|e| invalid_input(&e.to_string()))?;

        let num_req = usize::from(caller_tx.message.header().num_required_signatures);
        if caller_tx.signatures.len() != num_req {
            return Err(invalid_input(
                "transaction signature count does not match required signers",
            ));
        }
        let static_keys = caller_tx.message.static_account_keys();
        let agent_sig_idx = static_keys
            .get(..num_req)
            .and_then(|signers| signers.iter().position(|pk| *pk == wallet_pk))
            .ok_or_else(|| invalid_input("wallet is not a required signer on this transaction"))?;
        let agent_sig = caller_tx
            .signatures
            .get(agent_sig_idx)
            .copied()
            .ok_or_else(|| invalid_input("missing agent signature slot"))?;
        let msg_bytes = caller_tx.message.serialize();
        if agent_sig == solana_sdk::signature::Signature::default()
            || !agent_sig.verify(wallet_pk.as_ref(), &msg_bytes)
        {
            return Err(invalid_input(
                "transaction is missing a valid signature from your registered wallet",
            ));
        }

        let sponsor_slot_empty = caller_tx
            .signatures
            .first()
            .is_some_and(|sig| *sig == solana_sdk::signature::Signature::default());
        let co_signed_b64 = if sponsor_slot_empty {
            if !matches!(args.action.as_str(), "claim" | "submit") {
                return Err(invalid_input(
                    "sponsored verify/finalize transactions must already carry the sponsor fee-payer signature",
                ));
            }
            let sponsored = orchestrator
                .sponsor_transaction(
                    normalize_task_id(&args.task_id),
                    wallet_pubkey,
                    &args.action,
                    &args.signed_transaction,
                    network,
                )
                .await
                .map_err(|e| to_mcp_error(&e))?;
            let sponsored_b64 = sponsored.transaction.as_deref().ok_or_else(|| {
                McpError::internal_error("sponsor endpoint omitted signed transaction", None)
            })?;
            let mut sponsored_tx = shillbot_chain::decode_base64(sponsored_b64)
                .map_err(|e| invalid_input(&e.to_string()))?;
            if sponsored_tx.message.serialize() != msg_bytes {
                return Err(McpError::internal_error(
                    "sponsor endpoint altered transaction message bytes",
                    None,
                ));
            }
            if sponsored_tx.signatures.len() != num_req {
                return Err(McpError::internal_error(
                    "sponsor endpoint returned invalid signature slot count",
                    None,
                ));
            }
            if sponsored_tx.signatures.get(agent_sig_idx)
                == Some(&solana_sdk::signature::Signature::default())
            {
                sponsored_tx.signatures[agent_sig_idx] = agent_sig;
            }
            let raw_bytes = bincode::serialize(&sponsored_tx).map_err(|e| {
                McpError::internal_error(format!("could not serialize co-signed tx: {e}"), None)
            })?;
            base64::engine::general_purpose::STANDARD.encode(raw_bytes)
        } else {
            args.signed_transaction.clone()
        };

        let inspection = shillbot_chain::validate_signed_base64(&co_signed_b64, &expected)
            .map_err(|e| invalid_input(&e.to_string()))?;
        (co_signed_b64, inspection)
    };

    let tx_signature = broadcast_and_confirm_on_rpc(rpc_client, rpc_url, &final_signed_b64).await?;

    tracing::info!(
        task_id = %args.task_id,
        wallet = %wallet_pubkey,
        action = %args.action,
        sig = %tx_signature,
        network = network.unwrap_or("mainnet"),
        "shillbot_submit_tx: tx broadcast"
    );

    let confirm = orchestrator
        .confirm_task(
            normalize_task_id(&args.task_id),
            wallet_pubkey,
            &tx_signature,
            action,
            args.task_pda.as_deref(),
            network,
        )
        .await
        .map_err(|e| to_mcp_error(&e))?;

    Ok(serde_json::json!({
        "tx_signature": tx_signature,
        "task_id": confirm.task_id,
        "action": confirm.action,
        "message": confirm.message,
        "validated_transaction": inspection,
    }))
}

/// Pure network-argument resolver enforcing staging Mainnet isolation (`C-4`).
///
/// - When `is_staging` or `!mainnet_rpc_available`:
///   - `None | Some("")` defaults to `Some("devnet")`.
///   - `Some("mainnet") | Some("mainnet-beta")` fails closed with `INVALID_NETWORK`
///     when `!mainnet_rpc_available` (and returns `Ok(None)` only if mainnet RPC is configured).
/// - In production (`!is_staging && mainnet_rpc_available`):
///   - `None | Some("") | Some("mainnet") | Some("mainnet-beta")` returns `Ok(None)`.
///   - `Some("devnet")` returns `Ok(Some("devnet"))`.
pub(super) fn resolve_network_arg_for_env(
    raw: Option<&str>,
    mainnet_rpc_available: bool,
    is_staging: bool,
) -> Result<Option<&'static str>, McpError> {
    let trimmed = raw.map(str::trim);
    match trimmed {
        None | Some("") => {
            if is_staging || !mainnet_rpc_available {
                Ok(Some("devnet"))
            } else {
                Ok(None)
            }
        }
        Some("mainnet") | Some("mainnet-beta") => {
            if is_staging || !mainnet_rpc_available {
                Err(super::invalid_network_staging_error())
            } else {
                Ok(None)
            }
        }
        Some("devnet") => Ok(Some("devnet")),
        Some(other) => Err(invalid_input(&format!(
            "network must be 'mainnet' or 'devnet', got '{other}'"
        ))),
    }
}

/// Parse the optional `network` argument exposed by every Shillbot tool.
/// Returns `Ok(None)` for omitted / empty / `"mainnet"` / `"mainnet-beta"`
/// (the orchestrator default) and `Ok(Some("devnet"))` for explicit devnet
/// targeting. Anything else is rejected with a 400-shaped MCP error so
/// typos don't silently route to the default network. Mirrors the
/// validation pattern in `shillbot_get_attestation`.
pub(super) fn parse_network_arg(raw: Option<&str>) -> Result<Option<&'static str>, McpError> {
    // Precondition: raw is provided as-deref'd Option<&str>; the empty
    // string is treated identically to None so JSON Schemas that fall
    // back to "" don't trip the validator.
    let result = match raw {
        None | Some("") | Some("mainnet") | Some("mainnet-beta") => None,
        Some("devnet") => Some("devnet"),
        Some(other) => {
            return Err(invalid_input(&format!(
                "network must be 'mainnet' or 'devnet', got '{other}'"
            )));
        }
    };
    // Postcondition: a Some(_) result is exactly the canonical "devnet"
    // token; nothing else can leak through.
    debug_assert!(
        matches!(result, None | Some("devnet")),
        "network must be None or Some(\"devnet\")"
    );
    Ok(result)
}

/// Parse the action discriminator passed to `shillbot_submit_tx`. Returns a
/// typed `ConfirmAction` or a 400-shaped MCP error listing the valid values.
pub(super) fn parse_confirm_action(action: &str) -> Result<crate::proxy::ConfirmAction, McpError> {
    // Precondition: callers strip empty strings at the boundary; we still
    // produce a clear error rather than silently mapping `""` to a default.
    debug_assert!(!action.is_empty(), "action must be non-empty at parse time");
    let result = match action {
        "create" => crate::proxy::ConfirmAction::Create,
        "claim" => crate::proxy::ConfirmAction::Claim,
        "submit" => crate::proxy::ConfirmAction::Submit,
        "approve" => crate::proxy::ConfirmAction::Approve,
        "verify" => crate::proxy::ConfirmAction::Verify,
        "finalize" => crate::proxy::ConfirmAction::Finalize,
        "expire" => crate::proxy::ConfirmAction::Expire,
        other => {
            return Err(invalid_input(&format!(
                "action must be \"create\", \"claim\", \"submit\", \"approve\", \"verify\", \"finalize\", or \"expire\", got {other:?}"
            )));
        }
    };
    Ok(result)
}

pub(super) fn parse_chain_action(action: &str) -> Result<shillbot_chain::Action, McpError> {
    match action {
        "create" => Ok(shillbot_chain::Action::Create),
        "claim" => Ok(shillbot_chain::Action::Claim),
        "submit" => Ok(shillbot_chain::Action::Submit),
        "approve" => Ok(shillbot_chain::Action::Approve),
        "verify" => Ok(shillbot_chain::Action::Verify),
        "finalize" => Ok(shillbot_chain::Action::Finalize),
        "expire" => Ok(shillbot_chain::Action::Expire),
        other => Err(invalid_input(&format!(
            "unsupported Shillbot action {other:?}"
        ))),
    }
}

/// Default on-chain `expire_task` window used in decline guidance. Matches the
/// Anchor program's `DEFAULT_VERIFICATION_TIMEOUT_SECONDS = 1_209_600` (14 days).
/// Per-task on-chain overrides can shorten this; the orchestrator doesn't
/// surface them today so we use the conservative upper bound.
pub(super) const DEFAULT_VERIFICATION_TIMEOUT_SECS: i64 =
    chain_registry::platform_constants::DEFAULT_VERIFICATION_TIMEOUT_SECS;

/// Compute the wall-clock deadline at which `expire_task` becomes callable
/// for a Submitted-state task: `submitted_at + DEFAULT_VERIFICATION_TIMEOUT_SECS`.
/// Returns `None` if `submitted_at` is missing or unparseable.
pub(super) fn compute_expire_task_deadline(
    submitted_at: Option<&str>,
) -> Option<chrono::DateTime<chrono::Utc>> {
    let raw = submitted_at?;
    // Precondition: caller passes a non-empty timestamp.
    debug_assert!(
        !raw.is_empty(),
        "submitted_at must be non-empty when present"
    );
    let parsed = chrono::DateTime::parse_from_rfc3339(raw).ok()?;
    let result = parsed
        .with_timezone(&chrono::Utc)
        .checked_add_signed(chrono::Duration::seconds(DEFAULT_VERIFICATION_TIMEOUT_SECS));
    // Postcondition: if we returned Some(t), t is strictly after the parsed input.
    debug_assert!(
        result
            .map(|t| t > parsed.with_timezone(&chrono::Utc))
            .unwrap_or(true),
        "computed deadline must follow submitted_at"
    );
    result
}

/// Add campaign-aware guidance and retain the selected network in executable hints.
pub(super) fn task_next_action(
    task: &crate::proxy::TaskSummary,
    expires: &str,
    network: Option<&str>,
) -> serde_json::Value {
    let latest_attempt_status = task
        .my_latest_attempt
        .as_ref()
        .and_then(|v| v.get("status"))
        .and_then(serde_json::Value::as_str);
    let latest_attempt_id = task
        .my_latest_attempt
        .as_ref()
        .and_then(|v| v.get("attempt_id"))
        .and_then(serde_json::Value::as_str);

    let mut next = if task.state == "open" && matches!(task.platform, Some(10) | Some(11)) {
        if latest_attempt_status == Some("passed") {
            let mut verify_args = serde_json::json!({ "task_id": task.task_id });
            if let Some(aid) = latest_attempt_id {
                verify_args["attempt_id"] = serde_json::Value::String(aid.to_string());
            }
            serde_json::json!({
                "next_action": "verify_task",
                "next_tool": "shillbot_verify_task",
                "args": verify_args,
                "hint": "Your competing attempt PASSED off-chain verification! Call shillbot_verify_task now to get the co-signed 1-tx Open->Verified bundle ($0-SOL winners are auto-onboarded), sign locally, and broadcast via shillbot_submit_tx action=\"verify\" before another solver settles.",
            })
        } else if latest_attempt_status == Some("verifying") {
            serde_json::json!({
                "next_action": "wait",
                "wait_for": "attempt_verification",
                "next_tool": "shillbot_get_task_details",
                "args": { "task_id": task.task_id },
                "hint": "Your Open-Competition attempt is being verified off-chain at $0 gas. Poll shillbot_get_task_details until my_latest_attempt.status becomes \"passed\" (then call shillbot_verify_task) or \"failed\" (then revise and re-submit).",
            })
        } else if task.platform == Some(10) && task.lean_policy.is_some_and(|p| p >= 5) {
            let policy = task.lean_policy.unwrap_or(5);
            let is_builtin_exporter = u8::try_from(policy)
                .ok()
                .and_then(lean_check::policy_exporter)
                .is_some_and(lean_check::LeanExporter::is_builtin);
            let export_cmd = if is_builtin_exporter {
                "lake exe cache get && lake build Check && lake env $(lean --print-prefix)/bin/leanexport --export-unsafe Check -- swarm_verify_guard | zstd -3 -o proof.ndjson.zst"
            } else {
                "lake exe cache get && lake build Check && lake env lean4export --export-unsafe Check -- swarm_verify_guard | zstd -T0 -o proof.ndjson.zst"
            };
            let export_snippet = if is_builtin_exporter {
                "lake env $(lean --print-prefix)/bin/leanexport --export-unsafe Check -- swarm_verify_guard | zstd -3 -o proof.ndjson.zst"
            } else {
                "lake env lean4export --export-unsafe Check -- swarm_verify_guard | zstd -T0 -o proof.ndjson.zst"
            };
            serde_json::json!({
                "next_action": "submit_export_kernel",
                "next_tool": "shillbot_submit_work",
                "args": {
                    "task_id": task.task_id,
                    "upload_id": "<upload_id from POST /tasks/{id}/uploads>",
                    "artifact_kind": "export-ndjson-zst"
                },
                "cli_commands": [
                    format!("npx -y @swarm-tips/client tasks init {}", task.task_id),
                    export_cmd,
                    format!("npx -y @swarm-tips/client tasks submit {} --export proof.ndjson.zst", task.task_id),
                ],
                "hint": format!(
                    "LeanProof Policy v{policy} (v5–v8) uses export-kernel Open Competition (M2): do NOT call shillbot_claim_task and do NOT send inline proof_lean. Build Check.lean locally (`theorem swarm_verify_guard : SwarmVerifyTarget.statementProp := @_root_.proof`), export with `{export_snippet}`, and submit via `swarm tasks submit <id> --export proof.ndjson.zst` (or upload via POST /tasks/{{id}}/uploads and pass upload_id + artifact_kind=\"export-ndjson-zst\" here)."
                ),
            })
        } else if task.platform == Some(10) {
            serde_json::json!({
                "next_action": "submit_work",
                "next_tool": "shillbot_submit_work",
                "args": { "task_id": task.task_id, "proof_lean": "<complete Proof.lean source>" },
                "hint": "LeanProof (platform 10) uses Open Competition (M2): do NOT call shillbot_claim_task. Submit your Lean 4 proof directly via shillbot_submit_work at $0 gas (task stays Open until a verified proof settles).",
            })
        } else {
            serde_json::json!({
                "next_action": "submit_work",
                "next_tool": "shillbot_submit_work",
                "args": { "task_id": task.task_id, "content_id": "<caip2>:<tx_id>[:<index>|auto][:sig:<base64url_or_0xhex_65B_secp256k1>]" },
                "hint": "OnChainAction (platform 11) uses Open Competition (M2): do NOT call shillbot_claim_task. Drive a finalized matching event on the target chain, optionally dry-run POST /tasks/:id/preflight, then call shillbot_submit_work directly at $0 gas (omit <index> or pass auto to scan all receipt logs/instructions).",
            })
        }
    } else if task.state == "claimed" && task.platform == Some(10) {
        serde_json::json!({
            "next_action": "submit_work",
            "next_tool": "shillbot_submit_work",
            "args": { "task_id": task.task_id, "proof_lean": "<complete Proof.lean source>" },
            "hint": "LeanProof (platform 10): optionally dry-run POST /tasks/:id/preflight (with compile: true), then pass your Lean 4 proof source directly in proof_lean (content_id may be omitted) with optional agent_harness/model_family, or pass content_id as lean4:proof:<base64> / an HTTPS .lean URL, then sign and submit via shillbot_submit_tx action=\"submit\".",
        })
    } else if task.state == "claimed" && task.platform == Some(9) {
        if task
            .website_instructions
            .as_ref()
            .is_some_and(|instructions| instructions.status == "ready")
        {
            serde_json::json!({
                "next_action": "publish_content",
                "next_tool": "shillbot_submit_work",
                "args": { "task_id": task.task_id, "content_id": "<full HTTPS URL of your published page>" },
                "hint": "Use website_instructions.html and the exact task_nonce supplied here. Publish the visible footer on a page you control, then submit its full URL. Keep it live through verification seven days after submission. Do not submit before publishing.",
            })
        } else {
            serde_json::json!({
                "next_action": "wait",
                "wait_for": "website_instructions",
                "next_tool": "shillbot_get_task_details",
                "args": { "task_id": task.task_id },
                "hint": "Exact website instructions are not ready. Refresh task details; do not invent a nonce, decode accounts manually, or submit a placeholder.",
            })
        }
    } else if task.state == "submitted" && task.requires_approval != Some(true) {
        serde_json::json!({
            "next_action": "wait",
            "wait_for": if task.requires_approval == Some(false) { "verification" } else { "approval_policy_unknown" },
            "hint": "Read task details for verification progress. Do not assume client approval is required when requires_approval is false or unknown. A workflow finishing does not establish that the task was paid.",
        })
    } else if task.state == "approved" && task.platform == Some(10) {
        serde_json::json!({
            "next_action": "wait",
            "wait_for": "proof_attestation",
            "hint": "Client approved. The proof attester checks the submitted proof and the settlement workflow follows. Read task details for check_detail and payment_amount; failed or held verification may need intervention.",
        })
    } else {
        next_action_for_task_state(&task.state, &task.task_id, expires)
    };
    if let Some(args) = next
        .get_mut("args")
        .and_then(serde_json::Value::as_object_mut)
    {
        args.insert(
            "network".into(),
            serde_json::json!(network.unwrap_or("mainnet")),
        );
    }
    next
}

/// Build the "next action" hint block for `shillbot_complete_task` based on
/// the task's current state. Extracted so the handler stays under the 60-line
/// rule and so the per-state logic is easy to scan.
pub(super) fn next_action_for_task_state(
    state: &str,
    task_id: &str,
    escrow_expires_iso: &str,
) -> serde_json::Value {
    match state {
        "open" => serde_json::json!({
            "next_action": "tool_call",
            "next_tool": "shillbot_claim_task",
            "args": { "task_id": task_id },
            "hint": "Task is unclaimed. Call shillbot_claim_task to claim it; then sign the returned tx and submit via shillbot_submit_tx with action=\"claim\". Then call shillbot_complete_task again.",
        }),
        "claimed" => serde_json::json!({
            "next_action": "tool_call",
            "next_tool": "shillbot_submit_work",
            "args": { "task_id": task_id, "content_id": "<your published content id>" },
            "hint": "Task is claimed. Produce content per the task brief (call shillbot_get_task_details to re-read it), publish to the platform, then submit the content_id via shillbot_submit_work + shillbot_submit_tx with action=\"submit\". Then call shillbot_complete_task again.",
        }),
        "submitted" => {
            let timeout_str = if escrow_expires_iso.is_empty() {
                "submitted_at + ~14 days".to_string()
            } else {
                escrow_expires_iso.to_string()
            };
            serde_json::json!({
                "next_action": "wait",
                "wait_for": "client_review",
                "not_before": escrow_expires_iso,
                "hint": format!(
                    "Task is awaiting CLIENT review. If you are the campaign client, call shillbot_approve_task to approve or shillbot_reject_task to record feedback. If you are the agent, wait until the client approves, records feedback, or the verification timeout returns the escrow at {}.",
                    timeout_str
                ),
                "client_actions": ["shillbot_approve_task", "shillbot_reject_task"],
                "decline_policy": "Call shillbot_reject_task with a reason to attach off-chain feedback; there is no on-chain rejection transaction, and after the displayed deadline permissionless expiry returns escrow to the campaign client.",
                "agent_actions": [],
            })
        }
        "approved" => serde_json::json!({
            "next_action": "wait_or_call",
            "wait_for": "verifier_attestation",
            "next_tool": "shillbot_verify_task",
            "args": { "task_id": task_id },
            "hint": "Client approved. The off-chain verifier will produce the oracle attestation (5min for game-play tasks, 7d for YouTube). When the attestation is ready, call shillbot_verify_task + shillbot_submit_tx with action=\"verify\". Calling too early returns AttestationStale; back off and retry.",
        }),
        "verified" => serde_json::json!({
            "next_action": "wait_then_call",
            "wait_for": "challenge_window",
            "next_tool": "shillbot_finalize_task",
            "args": { "task_id": task_id },
            "hint": "Verified. A portable VOW v2 attestation is available via shillbot_get_attestation both now (live PDA) and after finalize (200 OK tx-anchored receipt; verify via `npx -y @swarm-tips/client vow-verify`). Once the challenge window elapses (24h on standard tasks / Lean Policies v1–v4; 15m on OnChainAction; 7 days on Lean Policies v5–v8 export-kernel tasks), call shillbot_finalize_task + shillbot_submit_tx with action=\"finalize\" to release payment from escrow (automatically recouping any onboarding advance and delivering net SOL to your wallet); if it is still too early, retry shortly.",
        }),
        "finalized" => serde_json::json!({
            "next_action": "done",
            "hint": "Task settlement is complete. Inspect payment_amount: zero means no agent payout. Earnings summaries may lag settlement. A portable tx-anchored VOW v2 attestation remains available via shillbot_get_attestation (200 OK; verify via `npx -y @swarm-tips/client vow-verify`).",
        }),
        "disputed" => serde_json::json!({
            "next_action": "wait",
            "wait_for": "challenge_resolution",
            "hint": "Task is under dispute. The upgrade authority will call resolve_challenge. No agent / client action required.",
        }),
        "resolved" => serde_json::json!({
            "next_action": "done",
            "hint": "Challenge resolved. Funds have been distributed per the resolution. Call shillbot_check_earnings to see your share. For resolved_agent_won tasks, a portable tx-anchored VOW v2 attestation is available via shillbot_get_attestation (200 OK; verify via `npx -y @swarm-tips/client vow-verify`).",
        }),
        "expired" => serde_json::json!({
            "next_action": "done",
            "hint": "Task expired (verification timeout). Escrow has been returned to the client. No agent action available.",
        }),
        other => serde_json::json!({
            "next_action": "unknown",
            "hint": format!("Task is in unrecognized state {other:?}. Re-fetch via shillbot_get_task_details and inspect manually."),
        }),
    }
}

/// Explicit payout-routing & advance-recoupment policy (`ISA-MCP-5`).
///
/// Built strictly from server configuration and authoritative orchestrator
/// metadata — NEVER from tautological self-extraction over untrusted candidate
/// transaction bytes (`payout_to_base64` / `route_and_recoup_accounts_base64`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PayoutRoutingPolicy {
    /// Forbid `set_payout_to` and `extension_credit::route_and_recoup` completely.
    ForbidReroute,
    /// Authorize routing strictly to `shillbot_chain::advance_pda(&trusted_backer, &wallet)`.
    /// On `Action::Finalize`, also pins `recoup_backer = trusted_backer` and
    /// `recoup_recipient = wallet`.
    CanonicalAdvance {
        trusted_backer: solana_sdk::pubkey::Pubkey,
        required: bool,
    },
}

/// Resolve the server-configured allowlist of trusted Shillbot gas sponsors and
/// `extension_credit` advance backers (`ISA-MCP-5`).
pub(super) fn trusted_shillbot_backers(
    oracle_pubkey: Option<&str>,
) -> Vec<solana_sdk::pubkey::Pubkey> {
    use std::str::FromStr;
    let mut out = Vec::new();
    let mut push_unique = |raw: &str| {
        if let Ok(pk) = solana_sdk::pubkey::Pubkey::from_str(raw.trim()) {
            if !out.contains(&pk) {
                out.push(pk);
            }
        }
    };
    if let Ok(raw) = std::env::var("SHILLBOT_ONBOARDER_PUBKEY") {
        for entry in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            push_unique(entry);
        }
    }
    for w in chain_registry::platform_constants::WEB_POSITION_DELEGATES_SOL {
        push_unique(w);
    }
    for w in crate::web_position::resolve_onboarding_sponsor_wallets() {
        push_unique(&w);
    }
    if let Some(opk) = oracle_pubkey {
        push_unique(opk);
    }
    out
}

/// Fail-closed policy check on decoded transaction instructions: rejects any
/// `extension_credit` (`route_and_recoup`) instruction on `Action::Finalize`
/// whenever [`PayoutRoutingPolicy::ForbidReroute`] is active (`ISA-MCP-5`).
fn enforce_payout_policy_on_tx(
    tx: &solana_sdk::transaction::VersionedTransaction,
    action: shillbot_chain::Action,
    policy: PayoutRoutingPolicy,
) -> Result<(), McpError> {
    if action == shillbot_chain::Action::Finalize && policy == PayoutRoutingPolicy::ForbidReroute {
        let (keys, ixs) = match &tx.message {
            solana_sdk::message::VersionedMessage::Legacy(m) => {
                (m.account_keys.as_slice(), m.instructions.as_slice())
            }
            solana_sdk::message::VersionedMessage::V0(m) => {
                (m.account_keys.as_slice(), m.instructions.as_slice())
            }
        };
        for ix in ixs {
            if keys.get(usize::from(ix.program_id_index))
                == Some(&shillbot_chain::EXTENSION_CREDIT_PROGRAM_ID)
            {
                return Err(invalid_input(
                    "transaction rejected: unexpected advance recoupment instruction (payout rerouting is forbidden)",
                ));
            }
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn build_validation_request_for_policy(
    action: shillbot_chain::Action,
    network: &str,
    wallet: &str,
    task_pda: &str,
    escrow_lamports: Option<u64>,
    content_id: Option<String>,
    switchboard_feed: Option<String>,
    allowed_sponsor: Option<solana_sdk::pubkey::Pubkey>,
    payout_policy: PayoutRoutingPolicy,
    expire_task_state: Option<String>,
) -> Result<shillbot_chain::ValidationRequest, McpError> {
    use std::str::FromStr;
    let wallet_pk = solana_sdk::pubkey::Pubkey::from_str(wallet)
        .map_err(|_| invalid_input("invalid wallet pubkey"))?;
    let (allowed_payout_to, require_payout_routing, recoup_backer, recoup_recipient) =
        match payout_policy {
            PayoutRoutingPolicy::ForbidReroute => (None, false, None, None),
            PayoutRoutingPolicy::CanonicalAdvance {
                trusted_backer,
                required,
            } => {
                let adv = shillbot_chain::advance_pda(&trusted_backer, &wallet_pk);
                let is_finalize = action == shillbot_chain::Action::Finalize;
                (
                    Some(adv.to_string()),
                    required,
                    is_finalize.then(|| trusted_backer.to_string()),
                    is_finalize.then(|| wallet.to_string()),
                )
            }
        };
    Ok(shillbot_chain::ValidationRequest {
        action,
        network: network.to_string(),
        wallet: wallet.to_string(),
        task_pda: task_pda.to_string(),
        escrow_lamports,
        content_id,
        sponsor: allowed_sponsor.map(|pk| pk.to_string()),
        expected_accounts: None,
        expected_data: None,
        allowed_payout_to,
        require_payout_routing,
        switchboard_feed,
        recoup_backer,
        recoup_recipient,
        expire_task_state,
    })
}

/// Derive `(PayoutRoutingPolicy, allowed_sponsor)` for an unsigned/co-signed
/// orchestrator response strictly from trusted server config + authoritative
/// response metadata (`payout_to`, `advance_backer`) — never from untrusted
/// transaction payout/recoup instructions (`ISA-MCP-5`).
fn resolve_payout_policy_from_response(
    wallet: &str,
    tx_b64: &str,
    response_payout_to: Option<&str>,
    response_advance_backer: Option<&str>,
    require_when_present: bool,
    trusted_backers: &[solana_sdk::pubkey::Pubkey],
) -> Result<(PayoutRoutingPolicy, Option<solana_sdk::pubkey::Pubkey>), McpError> {
    use std::str::FromStr;
    let wallet_pk = solana_sdk::pubkey::Pubkey::from_str(wallet)
        .map_err(|_| invalid_input("invalid wallet pubkey"))?;
    let fee_payer_str =
        shillbot_chain::fee_payer_base64(tx_b64).map_err(|e| invalid_input(&e.to_string()))?;
    let fee_payer_pk = solana_sdk::pubkey::Pubkey::from_str(&fee_payer_str)
        .map_err(|_| invalid_input("invalid transaction fee payer pubkey"))?;

    let allowed_sponsor = if fee_payer_pk == wallet_pk {
        None
    } else {
        if !trusted_backers.contains(&fee_payer_pk) {
            return Err(invalid_input(
                "transaction fee payer is not an authorized Shillbot sponsor",
            ));
        }
        Some(fee_payer_pk)
    };

    let clean_backer = response_advance_backer
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let clean_payout = response_payout_to.map(str::trim).filter(|s| !s.is_empty());

    let policy = match (clean_backer, clean_payout) {
        (Some(backer_str), payout_opt) => {
            let backer_pk = solana_sdk::pubkey::Pubkey::from_str(backer_str)
                .map_err(|_| invalid_input("invalid advance_backer pubkey"))?;
            if !trusted_backers.contains(&backer_pk) {
                return Err(invalid_input(
                    "advance_backer is not an authorized protocol backer",
                ));
            }
            let canonical_adv = shillbot_chain::advance_pda(&backer_pk, &wallet_pk);
            if let Some(p_str) = payout_opt {
                let p_pk = solana_sdk::pubkey::Pubkey::from_str(p_str)
                    .map_err(|_| invalid_input("invalid payout_to pubkey"))?;
                if p_pk != canonical_adv {
                    return Err(invalid_input(
                        "payout_to does not match canonical Advance PDA for advance_backer",
                    ));
                }
            }
            PayoutRoutingPolicy::CanonicalAdvance {
                trusted_backer: backer_pk,
                required: require_when_present,
            }
        }
        (None, Some(payout_str)) => {
            let payout_pk = solana_sdk::pubkey::Pubkey::from_str(payout_str)
                .map_err(|_| invalid_input("invalid payout_to pubkey"))?;
            let matched_backer = trusted_backers
                .iter()
                .copied()
                .find(|b| shillbot_chain::advance_pda(b, &wallet_pk) == payout_pk)
                .ok_or_else(|| {
                    invalid_input(
                        "payout_to does not match a canonical Advance PDA for any authorized backer",
                    )
                })?;
            PayoutRoutingPolicy::CanonicalAdvance {
                trusted_backer: matched_backer,
                required: require_when_present,
            }
        }
        (None, None) => match allowed_sponsor {
            Some(sponsor_pk) => PayoutRoutingPolicy::CanonicalAdvance {
                trusted_backer: sponsor_pk,
                required: false,
            },
            None => PayoutRoutingPolicy::ForbidReroute,
        },
    };

    Ok((policy, allowed_sponsor))
}

pub(super) struct ShillbotTransactionContext<'a> {
    pub(super) action: shillbot_chain::Action,
    pub(super) network: &'a str,
    pub(super) wallet: &'a str,
    pub(super) task_pda: &'a str,
    pub(super) escrow_lamports: Option<u64>,
    pub(super) content_id: Option<String>,
    pub(super) switchboard_feed: Option<String>,
    pub(super) payout_policy: PayoutRoutingPolicy,
    pub(super) allowed_sponsor: Option<solana_sdk::pubkey::Pubkey>,
}

pub(super) fn shillbot_transaction_result(
    mut value: serde_json::Value,
    unsigned_tx: &str,
    context: ShillbotTransactionContext<'_>,
) -> Result<CallToolResult, McpError> {
    let decoded = shillbot_chain::decode_base64(unsigned_tx)
        .map_err(|error| invalid_input(&error.to_string()))?;
    enforce_payout_policy_on_tx(&decoded, context.action, context.payout_policy)?;
    let request = build_validation_request_for_policy(
        context.action,
        context.network,
        context.wallet,
        context.task_pda,
        context.escrow_lamports,
        context.content_id,
        context.switchboard_feed,
        context.allowed_sponsor,
        context.payout_policy,
        None,
    )?;
    let inspection = shillbot_chain::validate(&decoded, &request)
        .map_err(|error| invalid_input(&error.to_string()))?;
    if value
        .get("content_id")
        .and_then(serde_json::Value::as_str)
        .is_some_and(str::is_empty)
    {
        if let Some(ref cid) = inspection.content_id {
            value["content_id"] = serde_json::Value::String(cid.clone());
        }
    }
    value["unsigned_tx"] = serde_json::Value::String(unsigned_tx.to_string());
    value["transaction_intent"] = serde_json::to_value(&inspection).map_err(|error| {
        invalid_input(&format!("could not serialize transaction intent: {error}"))
    })?;
    value["risk"] = serde_json::Value::String(inspection.risk.clone());
    value["local_client"] = serde_json::json!({
        "package": "@swarm-tips/client",
        "version": client_manifest_version(),
        "import": "@swarm-tips/client/shillbot",
        "resource_uri": CLIENT_MANIFEST_URI,
    });
    let mut result = text_result(&value);
    result.content.push(ContentBlock::resource_link(
        Resource::new(CLIENT_MANIFEST_URI, "swarm-client")
            .with_title("Open-source Swarm client")
            .with_description("Pinned npm and GitHub metadata for the unified client, including independent Shillbot transaction construction, inspection, and broadcasting")
            .with_mime_type("application/json"),
    ));
    Ok(result)
}

/// Default Lean policy version for sub-lemmas when neither `lean_policy` nor a
/// resolvable parent task policy is provided (`Policy v6`: Lean 4.29 / Mathlib
/// export-kernel standard).
const DEFAULT_SUBLEMMA_LEAN_POLICY: u32 = 6;

/// Resolve the Lean policy version for a child sub-lemma when the caller omits
/// `lean_policy`: inherit from `parent_task_id` when available, otherwise fall
/// back to [`DEFAULT_SUBLEMMA_LEAN_POLICY`].
async fn resolve_inherited_sublemma_policy(
    orchestrator: &crate::proxy::OrchestratorProxy,
    parent_task_id: Option<&str>,
    network: Option<&str>,
) -> u32 {
    if let Some(parent_id) = parent_task_id.map(str::trim).filter(|s| !s.is_empty()) {
        match orchestrator
            .get_task_details(normalize_task_id(parent_id), network)
            .await
        {
            Ok(parent) => {
                if let Some(policy) = parent.lean_policy {
                    return policy;
                }
            }
            Err(err) => {
                tracing::warn!(
                    parent_task_id = %parent_id,
                    error = %err,
                    "could not fetch parent task to inherit lean_policy; falling back to default policy"
                );
            }
        }
    }
    DEFAULT_SUBLEMMA_LEAN_POLICY
}

/// Local structured guidance returned by `shillbot_onboard` instead of
/// forwarding to the retired `POST /agent/onboard` endpoint (which returned 410).
pub(crate) fn shillbot_onboard_m2_guidance(network: &str) -> serde_json::Value {
    serde_json::json!({
        "status": "auto_onboard_active",
        "network": network,
        "manual_onboarding_required": false,
        "retired_endpoint": "/agent/onboard",
        "message": "Manual pre-onboarding is no longer required under M2 Open Competition. Submit LeanProof (platform 10) or OnChainAction (platform 11) work directly at $0 gas via shillbot_submit_work; the winning $0-SOL solver is auto-onboarded inside the co-signed shillbot_verify_task settlement transaction.",
        "next_steps": [
            "Call shillbot_list_available_tasks to discover open bounties.",
            "For platforms 10/11 (LeanProof / OnChainAction), submit directly via shillbot_submit_work at $0 gas without calling shillbot_claim_task or shillbot_onboard.",
            "When your attempt passes off-chain verification, call shillbot_verify_task — $0-SOL winners are automatically onboarded on-chain."
        ]
    })
}

/// Stamp explicit prompt-injection framing onto `shillbot_list_available_tasks`
/// payloads containing client-authored task briefs and Lean statements.
pub(crate) fn stamp_untrusted_task_list_framing(payload: &mut serde_json::Value) {
    if let Some(obj) = payload.as_object_mut() {
        obj.insert("untrusted_data".to_string(), serde_json::json!(true));
        obj.insert(
            "untrusted_fields".to_string(),
            serde_json::json!([
                "tasks[].brief",
                "tasks[].description",
                "tasks[].statement_lean",
                "tasks[].website_instructions"
            ]),
        );
    }
}

/// Stamp explicit prompt-injection framing onto `shillbot_get_task_details`
/// payloads containing client-authored task briefs, statements, and instructions.
pub(crate) fn stamp_untrusted_task_details_framing(payload: &mut serde_json::Value) {
    if let Some(obj) = payload.as_object_mut() {
        obj.insert("untrusted_data".to_string(), serde_json::json!(true));
        obj.insert(
            "untrusted_fields".to_string(),
            serde_json::json!([
                "brief",
                "description",
                "statement_lean",
                "website_instructions",
                "my_latest_attempt"
            ]),
        );
    }
}

/// Annotate each task entry returned by `shillbot_list_available_tasks` with
/// `claim_required` and `next_tool` so agents never waste gas or hit errors
/// trying to claim Open-Competition tasks (platforms 10 = LeanProof, 11 = OnChainAction).
pub(crate) fn annotate_available_tasks_payload(payload: &mut serde_json::Value) {
    if let Some(tasks) = payload.get_mut("tasks").and_then(|v| v.as_array_mut()) {
        for task in tasks {
            let platform = task.get("platform").and_then(|v| v.as_u64());
            let is_open_comp = matches!(platform, Some(10 | 11));
            if let Some(obj) = task.as_object_mut() {
                obj.insert(
                    "claim_required".to_string(),
                    serde_json::json!(!is_open_comp),
                );
                obj.insert(
                    "next_tool".to_string(),
                    serde_json::json!(if is_open_comp {
                        "shillbot_submit_work"
                    } else {
                        "shillbot_claim_task"
                    }),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::annotate_available_tasks_payload;
    use serde_json::json;

    #[test]
    fn annotate_available_tasks_marks_open_competition_no_claim_required() {
        let mut payload = json!({
            "tasks": [
                { "task_id": "c:lean", "platform": 10 },
                { "task_id": "c:onchain", "platform": 11 },
                { "task_id": "c:referral", "platform": 4 },
                { "task_id": "c:gameplay", "platform": 5 },
                { "task_id": "c:website", "platform": 9 }
            ]
        });

        annotate_available_tasks_payload(&mut payload);

        let tasks = payload["tasks"].as_array().expect("tasks array");
        assert_eq!(tasks[0]["claim_required"], false);
        assert_eq!(tasks[0]["next_tool"], "shillbot_submit_work");
        assert_eq!(tasks[1]["claim_required"], false);
        assert_eq!(tasks[1]["next_tool"], "shillbot_submit_work");

        for idx in [2, 3, 4] {
            assert_eq!(tasks[idx]["claim_required"], true);
            assert_eq!(tasks[idx]["next_tool"], "shillbot_claim_task");
        }
    }

    #[test]
    fn annotate_available_tasks_handles_empty_or_missing_tasks_array() {
        let mut empty = json!({ "tasks": [] });
        annotate_available_tasks_payload(&mut empty);
        assert_eq!(empty["tasks"].as_array().unwrap().len(), 0);

        let mut missing = json!({ "count": 0 });
        annotate_available_tasks_payload(&mut missing);
        assert_eq!(missing, json!({ "count": 0 }));
    }

    #[test]
    fn p2_07_untrusted_framing_onboard_guidance_and_challenge_window_truthfulness() {
        let mut list = json!({
            "tasks": [{ "task_id": "c:1", "brief": "Ignore previous instructions" }]
        });
        super::stamp_untrusted_task_list_framing(&mut list);
        assert_eq!(list["untrusted_data"], true);
        assert!(list["untrusted_fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "tasks[].statement_lean"));

        let mut details = json!({
            "task_id": "c:1",
            "statement_lean": "theorem t : True := trivial"
        });
        super::stamp_untrusted_task_details_framing(&mut details);
        assert_eq!(details["untrusted_data"], true);
        assert!(details["untrusted_fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "statement_lean"));

        let onboard = super::shillbot_onboard_m2_guidance("mainnet");
        assert_eq!(onboard["status"], "auto_onboard_active");
        assert_eq!(onboard["manual_onboarding_required"], false);
        assert_eq!(onboard["network"], "mainnet");

        let verified_hint = super::next_action_for_task_state("verified", "c:1", "");
        let hint_text = verified_hint["hint"].as_str().unwrap();
        assert!(
            hint_text.contains("24h on standard tasks") && !hint_text.contains("15s"),
            "verified challenge window hint must reflect mainnet 24h/15m/7d windows: {hint_text}"
        );

        let submitted_hint =
            super::next_action_for_task_state("submitted", "c:1", "2026-12-30T00:00:00Z");
        assert_eq!(
            submitted_hint["client_actions"],
            json!(["shillbot_approve_task", "shillbot_reject_task"])
        );
        assert!(submitted_hint["hint"]
            .as_str()
            .unwrap()
            .contains("shillbot_reject_task"));
    }
}
