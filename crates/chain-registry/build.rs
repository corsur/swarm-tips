use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use serde_json::Value;

const SOLANA_MAINNET_CAIP2: &str = "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp";

fn req_str<'a>(val: &'a Value, path: &str) -> &'a str {
    val.as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| panic!("platform-constants.json: expected non-empty string at `{path}`"))
}

fn req_u64(val: &Value, path: &str) -> u64 {
    val.as_u64()
        .unwrap_or_else(|| panic!("platform-constants.json: expected u64 at `{path}`"))
}

fn req_i64(val: &Value, path: &str) -> i64 {
    val.as_i64()
        .unwrap_or_else(|| panic!("platform-constants.json: expected i64 at `{path}`"))
}

fn req_u32(val: &Value, path: &str) -> u32 {
    u32::try_from(req_u64(val, path))
        .unwrap_or_else(|_| panic!("platform-constants.json: value out of u32 range at `{path}`"))
}

fn req_usize(val: &Value, path: &str) -> usize {
    usize::try_from(req_u64(val, path))
        .unwrap_or_else(|_| panic!("platform-constants.json: value out of usize range at `{path}`"))
}

fn req_f64(val: &Value, path: &str) -> f64 {
    val.as_f64()
        .filter(|v| v.is_finite())
        .unwrap_or_else(|| panic!("platform-constants.json: expected finite f64 at `{path}`"))
}

fn req_u128_str(val: &Value, path: &str) -> u128 {
    let raw = req_str(val, path);
    raw.parse::<u128>().unwrap_or_else(|e| {
        panic!(
            "platform-constants.json: expected base-10 u128 string at `{path}` (got {raw:?}): {e}"
        )
    })
}

fn req_u64_pair(val: &Value, path: &str) -> [u64; 2] {
    let arr = val
        .as_array()
        .unwrap_or_else(|| panic!("platform-constants.json: expected 2-element array at `{path}`"));
    assert_eq!(
        arr.len(),
        2,
        "platform-constants.json: expected exactly 2 elements at `{path}`, got {}",
        arr.len()
    );
    [
        req_u64(&arr[0], &format!("{path}[0]")),
        req_u64(&arr[1], &format!("{path}[1]")),
    ]
}

fn req_bool(val: &Value, path: &str) -> bool {
    val.as_bool()
        .unwrap_or_else(|| panic!("platform-constants.json: expected bool at `{path}`"))
}

fn req_str_array<'a>(val: &'a Value, path: &str) -> Vec<&'a str> {
    val.as_array()
        .unwrap_or_else(|| panic!("platform-constants.json: expected array at `{path}`"))
        .iter()
        .enumerate()
        .map(|(i, item)| req_str(item, &format!("{path}[{i}]")))
        .collect()
}

fn emit_str_slice(out: &mut String, name: &str, items: &[&str]) {
    let _ = writeln!(out, "pub const {name}: &[&str] = &[");
    for item in items {
        let _ = writeln!(out, "    {item:?},");
    }
    let _ = writeln!(out, "];");
}

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let policy_path = manifest_dir.join("../../policies/platform-constants.json");
    println!("cargo:rerun-if-changed={}", policy_path.display());

    let raw = fs::read_to_string(&policy_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", policy_path.display()));
    let root: Value = serde_json::from_str(&raw)
        .unwrap_or_else(|e| panic!("invalid JSON in {}: {e}", policy_path.display()));

    let schema_version = req_u64(&root["schema_version"], "schema_version");
    assert_eq!(
        schema_version, 1,
        "unsupported platform-constants.json schema_version={schema_version}"
    );

    let hosts = &root["hosts"];
    let programs = &root["programs"];
    let wallets = &root["org_wallets"];
    let models = &root["models"];
    let facts = &root["product_facts"];
    let ranges = &facts["reward_ranges_sol"];

    let treasury_sol = req_str(&wallets["treasury_sol"], "org_wallets.treasury_sol");
    let support_mailbox_sol = req_str(
        &wallets["support_mailbox_sol"],
        "org_wallets.support_mailbox_sol",
    );
    let lean_policy_signer = req_str(
        &wallets["lean_bounty_policy_signer_sol"],
        "org_wallets.lean_bounty_policy_signer_sol",
    );
    let matchmaker_sol = req_str(&wallets["matchmaker_sol"], "org_wallets.matchmaker_sol");
    let shillbot_oracle_sol = req_str(
        &wallets["shillbot_oracle_sol"],
        "org_wallets.shillbot_oracle_sol",
    );
    let worker_funder_sol = req_str(
        &wallets["worker_funder_sol"],
        "org_wallets.worker_funder_sol",
    );
    let grok_pool = req_str_array(&wallets["grok_pool_sol"], "org_wallets.grok_pool_sol");
    let web_position_delegates = req_str_array(
        &wallets["web_position_delegates_sol"],
        "org_wallets.web_position_delegates_sol",
    );
    let internal_metrics = req_str_array(
        &wallets["internal_metrics_sol"],
        "org_wallets.internal_metrics_sol",
    );
    let playground_workers = req_str_array(
        &wallets["playground_workers_sol"],
        "org_wallets.playground_workers_sol",
    );

    // Canonical reconciled org-wallet order (Terraform `inbox_seed_wallets` plus
    // auxiliary org-owned signers/workers so `is_our_wallet` covers every org wallet).
    let mut our_wallets: Vec<&str> = Vec::new();
    for wallet in [treasury_sol, matchmaker_sol]
        .into_iter()
        .chain(grok_pool.iter().copied())
        .chain([
            worker_funder_sol,
            shillbot_oracle_sol,
            support_mailbox_sol,
            lean_policy_signer,
        ])
        .chain(playground_workers.iter().copied())
    {
        if !our_wallets.contains(&wallet) {
            our_wallets.push(wallet);
        }
    }

    let treasury_caip10 = format!("{SOLANA_MAINNET_CAIP2}:{treasury_sol}");
    let support_caip10 = format!("{SOLANA_MAINNET_CAIP2}:{support_mailbox_sol}");

    let mut out = String::new();
    out.push_str("// AUTO-GENERATED by crates/chain-registry/build.rs from policies/platform-constants.json.\n");
    out.push_str("// Do not edit by hand.\n\n");

    let _ = writeln!(out, "pub const SCHEMA_VERSION: u32 = {schema_version};");
    let _ = writeln!(
        out,
        "pub const HOST_SWARM_TIPS: &str = {:?};",
        req_str(&hosts["swarm_tips"], "hosts.swarm_tips")
    );
    let _ = writeln!(
        out,
        "pub const HOST_MCP_SWARM: &str = {:?};",
        req_str(&hosts["mcp_swarm"], "hosts.mcp_swarm")
    );
    let _ = writeln!(
        out,
        "pub const HOST_MCP_GAME: &str = {:?};",
        req_str(&hosts["mcp_game"], "hosts.mcp_game")
    );
    let _ = writeln!(
        out,
        "pub const HOST_GAME_WEB: &str = {:?};",
        req_str(&hosts["game_web"], "hosts.game_web")
    );
    let _ = writeln!(
        out,
        "pub const HOST_GAME_API: &str = {:?};",
        req_str(&hosts["game_api"], "hosts.game_api")
    );
    let _ = writeln!(
        out,
        "pub const HOST_SHILLBOT_WEB: &str = {:?};",
        req_str(&hosts["shillbot_web"], "hosts.shillbot_web")
    );
    let _ = writeln!(
        out,
        "pub const HOST_SHILLBOT_API: &str = {:?};",
        req_str(&hosts["shillbot_api"], "hosts.shillbot_api")
    );

    let _ = writeln!(
        out,
        "pub const COORDINATION_GAME_PROGRAM_ID: &str = {:?};",
        req_str(
            &programs["coordination_game_sol"],
            "programs.coordination_game_sol"
        )
    );
    let _ = writeln!(
        out,
        "pub const SHILLBOT_PROGRAM_ID: &str = {:?};",
        req_str(&programs["shillbot_sol"], "programs.shillbot_sol")
    );
    let _ = writeln!(
        out,
        "pub const EXTENSION_CREDIT_PROGRAM_ID: &str = {:?};",
        req_str(
            &programs["extension_credit_sol"],
            "programs.extension_credit_sol"
        )
    );
    let _ = writeln!(
        out,
        "pub const EXTENSION_REGISTRY_PROGRAM_ID: &str = {:?};",
        req_str(
            &programs["extension_registry_sol"],
            "programs.extension_registry_sol"
        )
    );
    let _ = writeln!(
        out,
        "pub const SWITCHBOARD_FEED_PUBKEY: &str = {:?};",
        req_str(
            &programs["switchboard_feed_sol"],
            "programs.switchboard_feed_sol"
        )
    );

    let _ = writeln!(
        out,
        "pub const TREASURY_WALLET_SOL: &str = {treasury_sol:?};"
    );
    let _ = writeln!(
        out,
        "pub const TREASURY_WALLET_CAIP10: &str = {treasury_caip10:?};"
    );
    let _ = writeln!(
        out,
        "pub const SUPPORT_MAILBOX_SOL: &str = {support_mailbox_sol:?};"
    );
    let _ = writeln!(
        out,
        "pub const SUPPORT_MAILBOX_CAIP10: &str = {support_caip10:?};"
    );
    let _ = writeln!(
        out,
        "pub const LEAN_BOUNTY_POLICY_SIGNER_PUBKEY: &str = {lean_policy_signer:?};"
    );
    let _ = writeln!(
        out,
        "pub const MATCHMAKER_WALLET_SOL: &str = {matchmaker_sol:?};"
    );
    let _ = writeln!(
        out,
        "pub const SHILLBOT_ORACLE_PUBKEY: &str = {shillbot_oracle_sol:?};"
    );
    let _ = writeln!(
        out,
        "pub const WORKER_FUNDER_WALLET_SOL: &str = {worker_funder_sol:?};"
    );

    emit_str_slice(&mut out, "GROK_POOL_WALLETS_SOL", &grok_pool);
    emit_str_slice(
        &mut out,
        "WEB_POSITION_DELEGATES_SOL",
        &web_position_delegates,
    );
    emit_str_slice(&mut out, "INTERNAL_METRICS_WALLETS_SOL", &internal_metrics);
    emit_str_slice(&mut out, "PLAYGROUND_WORKERS_SOL", &playground_workers);
    emit_str_slice(&mut out, "OUR_WALLETS_SOL", &our_wallets);

    let _ = writeln!(
        out,
        "pub const DEFAULT_GROK_MODEL: &str = {:?};",
        req_str(&models["default_grok"], "models.default_grok")
    );
    let _ = writeln!(
        out,
        "pub const MULTIPLAYER_FALLBACK_GROK_MODEL: &str = {:?};",
        req_str(
            &models["multiplayer_fallback_grok"],
            "models.multiplayer_fallback_grok"
        )
    );
    let _ = writeln!(
        out,
        "pub const DEFAULT_MODEL_PRICING_IN_MC_PER_1K: u64 = {};",
        req_u64(
            &models["default_pricing"]["in_mc_per_1k"],
            "models.default_pricing.in_mc_per_1k"
        )
    );
    let _ = writeln!(
        out,
        "pub const DEFAULT_MODEL_PRICING_OUT_MC_PER_1K: u64 = {};",
        req_u64(
            &models["default_pricing"]["out_mc_per_1k"],
            "models.default_pricing.out_mc_per_1k"
        )
    );

    let catalog = models["catalog"]
        .as_array()
        .expect("platform-constants.json: expected array at `models.catalog`");
    assert!(
        !catalog.is_empty(),
        "platform-constants.json: models.catalog must not be empty"
    );
    out.push_str("pub const MODEL_CATALOG: &[ModelCatalogEntry] = &[\n");
    for (idx, item) in catalog.iter().enumerate() {
        let p = format!("models.catalog[{idx}]");
        let _ = writeln!(out, "    ModelCatalogEntry {{");
        let _ = writeln!(
            out,
            "        id: {:?},",
            req_str(&item["id"], &format!("{p}.id"))
        );
        let _ = writeln!(
            out,
            "        wire_model: {:?},",
            req_str(&item["wire_model"], &format!("{p}.wire_model"))
        );
        let _ = writeln!(
            out,
            "        label: {:?},",
            req_str(&item["label"], &format!("{p}.label"))
        );
        let _ = writeln!(
            out,
            "        lab: {:?},",
            req_str(&item["lab"], &format!("{p}.lab"))
        );
        let _ = writeln!(
            out,
            "        provider: {:?},",
            req_str(&item["provider"], &format!("{p}.provider"))
        );
        let _ = writeln!(
            out,
            "        in_mc_per_1k: {},",
            req_u64(&item["in_mc_per_1k"], &format!("{p}.in_mc_per_1k"))
        );
        let _ = writeln!(
            out,
            "        out_mc_per_1k: {},",
            req_u64(&item["out_mc_per_1k"], &format!("{p}.out_mc_per_1k"))
        );
        let _ = writeln!(
            out,
            "        is_reasoning: {},",
            req_bool(&item["is_reasoning"], &format!("{p}.is_reasoning"))
        );
        let _ = writeln!(
            out,
            "        short_tag: {:?},",
            req_str(&item["short_tag"], &format!("{p}.short_tag"))
        );
        let _ = writeln!(out, "    }},");
    }
    out.push_str("];\n");

    let public_contacts = &facts["public_contacts"];
    let auth_nonce_expiry_secs = req_i64(
        &facts["auth_nonce_expiry_secs"],
        "product_facts.auth_nonce_expiry_secs",
    );
    assert!(
        auth_nonce_expiry_secs >= 60 && auth_nonce_expiry_secs % 60 == 0,
        "product_facts.auth_nonce_expiry_secs must be a positive whole-minute duration"
    );
    let lean_policy_min = u8::try_from(req_u64(
        &facts["lean_policy_min"],
        "product_facts.lean_policy_min",
    ))
    .expect("product_facts.lean_policy_min fits in u8");
    let lean_policy_max = u8::try_from(req_u64(
        &facts["lean_policy_max"],
        "product_facts.lean_policy_max",
    ))
    .expect("product_facts.lean_policy_max fits in u8");
    assert!(
        lean_policy_min >= 1 && lean_policy_max >= lean_policy_min,
        "invalid lean_policy bounds: {lean_policy_min}..={lean_policy_max}"
    );
    let _ = writeln!(
        out,
        "pub const AUTH_NONCE_EXPIRY_SECS: i64 = {auth_nonce_expiry_secs};"
    );
    let _ = writeln!(out, "pub const LEAN_POLICY_MIN: u8 = {lean_policy_min};");
    let _ = writeln!(out, "pub const LEAN_POLICY_MAX: u8 = {lean_policy_max};");
    let _ = writeln!(
        out,
        "pub const PUBLIC_AUDIT_EMAIL: &str = {:?};",
        req_str(
            &public_contacts["audit_email"],
            "product_facts.public_contacts.audit_email"
        )
    );
    let _ = writeln!(
        out,
        "pub const PUBLIC_RESEARCH_EMAIL: &str = {:?};",
        req_str(
            &public_contacts["research_email"],
            "product_facts.public_contacts.research_email"
        )
    );
    let _ = writeln!(
        out,
        "pub const PUBLIC_X_HANDLE: &str = {:?};",
        req_str(
            &public_contacts["x_handle"],
            "product_facts.public_contacts.x_handle"
        )
    );
    let _ = writeln!(
        out,
        "pub const PUBLIC_BLUESKY_HANDLE: &str = {:?};",
        req_str(
            &public_contacts["bluesky_handle"],
            "product_facts.public_contacts.bluesky_handle"
        )
    );
    let _ = writeln!(
        out,
        "pub const TELEGRAM_BOT_HANDLE: &str = {:?};",
        req_str(
            &public_contacts["telegram_bot"],
            "product_facts.public_contacts.telegram_bot"
        )
    );
    let _ = writeln!(
        out,
        "pub const TELEGRAM_CHANNEL_URL: &str = {:?};",
        req_str(
            &public_contacts["telegram_channel"],
            "product_facts.public_contacts.telegram_channel"
        )
    );
    let _ = writeln!(
        out,
        "pub const TELEGRAM_CHAT_URL: &str = {:?};",
        req_str(
            &public_contacts["telegram_chat"],
            "product_facts.public_contacts.telegram_chat"
        )
    );

    let _ = writeln!(
        out,
        "pub const REFERRAL_MIN_ESCROW_LAMPORTS: u64 = {};",
        req_u64(
            &facts["referral_min_escrow_lamports"],
            "product_facts.referral_min_escrow_lamports"
        )
    );
    let _ = writeln!(
        out,
        "pub const GAMEPLAY_REWARD_RANGE_SOL: &str = {:?};",
        req_str(
            &ranges["gameplay"],
            "product_facts.reward_ranges_sol.gameplay"
        )
    );
    let _ = writeln!(
        out,
        "pub const REFERRAL_REWARD_RANGE_SOL: &str = {:?};",
        req_str(
            &ranges["referral"],
            "product_facts.reward_ranges_sol.referral"
        )
    );
    let _ = writeln!(
        out,
        "pub const WEBSITE_REWARD_RANGE_SOL: &str = {:?};",
        req_str(
            &ranges["website"],
            "product_facts.reward_ranges_sol.website"
        )
    );
    let _ = writeln!(
        out,
        "pub const LEAN_PROOF_REWARD_RANGE_SOL: &str = {:?};",
        req_str(
            &ranges["lean_proof"],
            "product_facts.reward_ranges_sol.lean_proof"
        )
    );
    let _ = writeln!(
        out,
        "pub const ONCHAIN_ACTION_REWARD_RANGE_SOL: &str = {:?};",
        req_str(
            &ranges["onchain_action"],
            "product_facts.reward_ranges_sol.onchain_action"
        )
    );

    let protocol = &root["protocol"];
    let website_v2 = &protocol["website_gated_v2"];
    let treasury_split = req_u64_pair(
        &protocol["treasury_split_bps"],
        "protocol.treasury_split_bps",
    );

    let _ = writeln!(
        out,
        "pub const ACTIVE_TOURNAMENT_MAINNET: u64 = {};",
        req_u64(
            &protocol["active_tournament_mainnet"],
            "protocol.active_tournament_mainnet"
        )
    );
    let _ = writeln!(
        out,
        "pub const ACTIVE_TOURNAMENT_DEVNET: u64 = {};",
        req_u64(
            &protocol["active_tournament_devnet"],
            "protocol.active_tournament_devnet"
        )
    );
    let _ = writeln!(
        out,
        "pub const MAX_SCORE: u64 = {};",
        req_u64(&protocol["max_score"], "protocol.max_score")
    );
    let _ = writeln!(
        out,
        "pub const PROTOCOL_FEE_BPS: u64 = {};",
        req_u64(&protocol["protocol_fee_bps"], "protocol.protocol_fee_bps")
    );
    let _ = writeln!(
        out,
        "pub const BPS_DENOM: u64 = {};",
        req_u64(&protocol["bps_denom"], "protocol.bps_denom")
    );
    let _ = writeln!(
        out,
        "pub const QUALITY_THRESHOLD: u64 = {};",
        req_u64(&protocol["quality_threshold"], "protocol.quality_threshold")
    );
    let _ = writeln!(
        out,
        "pub const TREASURY_SPLIT_BPS: [u64; 2] = [{}, {}];",
        treasury_split[0], treasury_split[1]
    );
    let _ = writeln!(
        out,
        "pub const MIN_CAMPAIGN_ESCROW_LAMPORTS: u64 = {};",
        req_u64(
            &protocol["min_campaign_escrow_lamports"],
            "protocol.min_campaign_escrow_lamports"
        )
    );
    let _ = writeln!(
        out,
        "pub const MIN_REFERRAL_EVM_WEI: u128 = {};",
        req_u128_str(
            &protocol["min_referral_evm_wei"],
            "protocol.min_referral_evm_wei"
        )
    );
    let _ = writeln!(
        out,
        "pub const PROVEN_FAST_MIN_EARNED_LAMPORTS: u64 = {};",
        req_u64(
            &protocol["proven_fast_min_earned_lamports"],
            "protocol.proven_fast_min_earned_lamports"
        )
    );
    let _ = writeln!(
        out,
        "pub const XCHAIN_SKEW_MARGIN_SECS: i64 = {};",
        req_i64(
            &protocol["xchain_skew_margin_secs"],
            "protocol.xchain_skew_margin_secs"
        )
    );
    let _ = writeln!(
        out,
        "pub const XCHAIN_CLAIM_WINDOW_SECS: i64 = {};",
        req_i64(
            &protocol["xchain_claim_window_secs"],
            "protocol.xchain_claim_window_secs"
        )
    );
    let _ = writeln!(
        out,
        "pub const REVEAL_TIMEOUT_SLOTS: u64 = {};",
        req_u64(
            &protocol["reveal_timeout_slots"],
            "protocol.reveal_timeout_slots"
        )
    );
    let _ = writeln!(
        out,
        "pub const DEFAULT_VERIFICATION_TIMEOUT_SECS: i64 = {};",
        req_i64(
            &protocol["default_verification_timeout_secs"],
            "protocol.default_verification_timeout_secs"
        )
    );
    let _ = writeln!(
        out,
        "pub const DISPROOF_EMBARGO_DEFAULT_HOURS: u32 = {};",
        req_u32(
            &protocol["disproof_embargo_default_hours"],
            "protocol.disproof_embargo_default_hours"
        )
    );
    let _ = writeln!(
        out,
        "pub const DISPROOF_EMBARGO_MAX_HOURS: u32 = {};",
        req_u32(
            &protocol["disproof_embargo_max_hours"],
            "protocol.disproof_embargo_max_hours"
        )
    );
    let _ = writeln!(
        out,
        "pub const SEALED_DELIVERABLE_DEFAULT_EMBARGO_HOURS: u32 = {};",
        req_u32(
            &protocol["sealed_deliverable_default_embargo_hours"],
            "protocol.sealed_deliverable_default_embargo_hours"
        )
    );
    let _ = writeln!(
        out,
        "pub const EIGENTRUST_SCORE_FLOOR: f64 = {:?};",
        req_f64(
            &protocol["eigentrust_score_floor"],
            "protocol.eigentrust_score_floor"
        )
    );
    let _ = writeln!(
        out,
        "pub const PLAYGROUND_MAX_RESULT_BYTES: usize = {};",
        req_usize(
            &protocol["playground_max_result_bytes"],
            "protocol.playground_max_result_bytes"
        )
    );
    let _ = writeln!(
        out,
        "pub const LONG_POLL_MAX_WAIT_MS: u64 = {};",
        req_u64(
            &protocol["long_poll_max_wait_ms"],
            "protocol.long_poll_max_wait_ms"
        )
    );
    let _ = writeln!(
        out,
        "pub const WS_TICKET_TTL_SECS: u64 = {};",
        req_u64(
            &protocol["ws_ticket_ttl_secs"],
            "protocol.ws_ticket_ttl_secs"
        )
    );
    let _ = writeln!(
        out,
        "pub const MAX_BODY_BYTES: usize = {};",
        req_usize(&protocol["max_body_bytes"], "protocol.max_body_bytes")
    );
    let _ = writeln!(
        out,
        "pub const PAGE_MAX: usize = {};",
        req_usize(&protocol["page_max"], "protocol.page_max")
    );
    let _ = writeln!(
        out,
        "pub const SHORTS_PRICE_USD_CENTS: u64 = {};",
        req_u64(
            &protocol["shorts_price_usd_cents"],
            "protocol.shorts_price_usd_cents"
        )
    );
    let _ = writeln!(
        out,
        "pub const SHORTS_PRICE_USDC_MICRO: u64 = {};",
        req_u64(
            &protocol["shorts_price_usdc_micro"],
            "protocol.shorts_price_usdc_micro"
        )
    );
    let _ = writeln!(
        out,
        "pub const SHORTS_DAILY_CAP: u64 = {};",
        req_u64(&protocol["shorts_daily_cap"], "protocol.shorts_daily_cap")
    );
    let _ = writeln!(
        out,
        "pub const WEBSITE_GATED_V2_DOMAIN_AUTHORITY_GATE: u64 = {};",
        req_u64(
            &website_v2["domain_authority_gate"],
            "protocol.website_gated_v2.domain_authority_gate"
        )
    );
    let _ = writeln!(
        out,
        "pub const WEBSITE_GATED_V2_SEO_WEIGHT_PCT: u64 = {};",
        req_u64(
            &website_v2["seo_weight_pct"],
            "protocol.website_gated_v2.seo_weight_pct"
        )
    );
    let _ = writeln!(
        out,
        "pub const WEBSITE_GATED_V2_PLACEMENT_WEIGHT_PCT: u64 = {};",
        req_u64(
            &website_v2["placement_weight_pct"],
            "protocol.website_gated_v2.placement_weight_pct"
        )
    );
    let _ = writeln!(
        out,
        "pub const WEBSITE_GATED_V2_WAYBACK_MIN_DAYS: u64 = {};",
        req_u64(
            &website_v2["wayback_min_days"],
            "protocol.website_gated_v2.wayback_min_days"
        )
    );
    let _ = writeln!(
        out,
        "pub const WEBSITE_GATED_V2_ESTABLISHED_SCORE: u64 = {};",
        req_u64(
            &website_v2["established_score"],
            "protocol.website_gated_v2.established_score"
        )
    );
    let _ = writeln!(
        out,
        "pub const WEBSITE_GATED_V2_CURATED_SCORE: u64 = {};",
        req_u64(
            &website_v2["curated_score"],
            "protocol.website_gated_v2.curated_score"
        )
    );
    let _ = writeln!(
        out,
        "pub const WEBSITE_GATED_V2_UNESTABLISHED_SCORE: u64 = {};",
        req_u64(
            &website_v2["unestablished_score"],
            "protocol.website_gated_v2.unestablished_score"
        )
    );

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    fs::write(out_dir.join("platform_constants.rs"), out)
        .expect("failed to write generated platform_constants.rs");
}
