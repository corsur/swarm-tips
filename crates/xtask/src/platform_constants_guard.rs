//! Unified platform-constants drift checks (`check-constants`) and atomic
//! `@swarm-tips/client` version bumper/checker (`bump-client`).

use anyhow::{bail, ensure, Context, Result};
use chain_registry::{platform_constants as pc, ContractPurpose};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::Path;

const FORBIDDEN_STALE_MODELS: &[&str] = &[
    "\"grok-4.5\"",
    "\"grok-3-mini\"",
    "\"grok-3\"",
    "\"grok-4\"",
    "\"gemini-2.5-pro\"",
];

/// Halmos 0.3.* pins z3-solver==4.12.6.0 + eth_hash[pysha3] and upstream
/// officially recommends Python 3.12 for wheel stability.
const HALMOS_ALLOWED_PYTHON_EXCEPTION: &str = "3.12";

/// Verify single-source parity across `policies/platform-constants.json`,
/// `policies/toolchains.json`, `policies/swarm-comms-contract.json`,
/// `chain-registry`, `@swarm-tips/client`, `skill/client-manifest.json`,
/// `.github/workflows/_deploy-evm.yml`, CI toolchain pins, `Anchor.toml`, and
/// non-test production Rust code in `services/mcp-server` and `crates/xtask`.
pub fn run_check_constants(root: &Path) -> Result<()> {
    let policy_path = root.join("policies/platform-constants.json");
    let disk_json = fs::read_to_string(&policy_path)
        .with_context(|| format!("failed to read {}", policy_path.display()))?;
    ensure!(
        disk_json == pc::RAW_JSON,
        "policies/platform-constants.json on disk differs from compiled chain_registry::platform_constants::RAW_JSON"
    );

    let generated_ts_path = root.join("sdk/client/src/generated/platform-constants.ts");
    let generated_ts = fs::read_to_string(&generated_ts_path).with_context(|| {
        format!(
            "missing {} — run `pnpm --filter @swarm-tips/client run sync:generated`",
            generated_ts_path.display()
        )
    })?;
    for required in [
        pc::DEFAULT_GROK_MODEL,
        pc::MULTIPLAYER_FALLBACK_GROK_MODEL,
        pc::COORDINATION_GAME_PROGRAM_ID,
        pc::SHILLBOT_PROGRAM_ID,
        pc::TREASURY_WALLET_SOL,
        pc::SUPPORT_MAILBOX_SOL,
        pc::LEAN_BOUNTY_POLICY_SIGNER_PUBKEY,
        pc::SHILLBOT_ORACLE_PUBKEY,
        pc::WORKER_FUNDER_WALLET_SOL,
    ] {
        ensure!(
            generated_ts.contains(required),
            "sdk/client/src/generated/platform-constants.ts missing canonical value `{required}` — run `pnpm --filter @swarm-tips/client run sync:generated`"
        );
    }
    for wallet in pc::OUR_WALLETS_SOL {
        ensure!(
            generated_ts.contains(wallet),
            "sdk/client/src/generated/platform-constants.ts missing org wallet `{wallet}`"
        );
    }
    for needle in [
        format!(
            "active_tournament_mainnet: {}",
            pc::ACTIVE_TOURNAMENT_MAINNET
        ),
        format!("active_tournament_devnet: {}", pc::ACTIVE_TOURNAMENT_DEVNET),
        format!("max_score: {}", pc::MAX_SCORE),
        format!("protocol_fee_bps: {}", pc::PROTOCOL_FEE_BPS),
        format!("bps_denom: {}", pc::BPS_DENOM),
        format!("quality_threshold: {}", pc::QUALITY_THRESHOLD),
        format!(
            "min_campaign_escrow_lamports: {}",
            pc::MIN_CAMPAIGN_ESCROW_LAMPORTS
        ),
        format!("min_referral_evm_wei: \"{}\"", pc::MIN_REFERRAL_EVM_WEI),
        format!("xchain_skew_margin_secs: {}", pc::XCHAIN_SKEW_MARGIN_SECS),
        format!("xchain_claim_window_secs: {}", pc::XCHAIN_CLAIM_WINDOW_SECS),
        format!(
            "default_verification_timeout_secs: {}",
            pc::DEFAULT_VERIFICATION_TIMEOUT_SECS
        ),
        format!("ws_ticket_ttl_secs: {}", pc::WS_TICKET_TTL_SECS),
        format!("max_body_bytes: {}", pc::MAX_BODY_BYTES),
        format!("page_max: {}", pc::PAGE_MAX),
    ] {
        ensure!(
            generated_ts.contains(&needle),
            "sdk/client/src/generated/platform-constants.ts missing canonical protocol entry `{needle}` — run `pnpm --filter @swarm-tips/client run sync:generated`"
        );
    }

    // Verify skill/client-manifest.json program IDs and hosts match platform-constants.json.
    let manifest_path = root.join("skill/client-manifest.json");
    let manifest_raw = fs::read_to_string(&manifest_path)
        .with_context(|| format!("failed to read {}", manifest_path.display()))?;
    let manifest: Value = serde_json::from_str(&manifest_raw)
        .with_context(|| format!("invalid JSON in {}", manifest_path.display()))?;
    ensure!(
        manifest["programs"]["coordination_game_solana"].as_str()
            == Some(pc::COORDINATION_GAME_PROGRAM_ID),
        "skill/client-manifest.json programs.coordination_game_solana drifted from policies/platform-constants.json"
    );
    ensure!(
        manifest["programs"]["shillbot_solana"].as_str() == Some(pc::SHILLBOT_PROGRAM_ID),
        "skill/client-manifest.json programs.shillbot_solana drifted from policies/platform-constants.json"
    );
    ensure!(
        manifest["endpoints"]["shillbot_api"].as_str() == Some(pc::HOST_SHILLBOT_API),
        "skill/client-manifest.json endpoints.shillbot_api drifted from policies/platform-constants.json"
    );
    ensure!(
        manifest["endpoints"]["game_api"].as_str() == Some(pc::HOST_GAME_API),
        "skill/client-manifest.json endpoints.game_api drifted from policies/platform-constants.json"
    );

    check_toolchains_parity(root)?;
    check_deploy_evm_parity(root)?;
    check_sdk_chains_parity(root)?;
    check_swarm_comms_contract_ts(root)?;
    crate::e2e_inventory::run_check_e2e_inventory(root)?;

    // Scan non-test production source files in `services/mcp-server/src` and `crates/xtask/src`
    // to forbid stale model strings and unauthorized hardcoded org wallets / Solana program IDs.
    let mut violations: Vec<String> = Vec::new();
    let forbidden_literals = [
        (
            format!("\"{}\"", pc::TREASURY_WALLET_SOL),
            "hardcoded TREASURY_WALLET_SOL literal",
        ),
        (
            format!("\"{}\"", pc::SUPPORT_MAILBOX_SOL),
            "hardcoded SUPPORT_MAILBOX_SOL literal",
        ),
        (
            format!("\"{}\"", pc::COORDINATION_GAME_PROGRAM_ID),
            "hardcoded COORDINATION_GAME_PROGRAM_ID literal",
        ),
        (
            format!("\"{}\"", pc::SHILLBOT_PROGRAM_ID),
            "hardcoded SHILLBOT_PROGRAM_ID literal",
        ),
    ];
    for dir_rel in ["services/mcp-server/src", "crates/xtask/src"] {
        scan_rust_prod_dir(
            root,
            &root.join(dir_rel),
            &forbidden_literals,
            &mut violations,
        )?;
    }
    violations.sort();
    ensure!(
        violations.is_empty(),
        "Hardcoded constant drift detected in production Rust code (import from `chain_registry::platform_constants` instead):\n{}",
        violations.join("\n")
    );

    Ok(())
}

fn req_json_str<'a>(val: &'a Value, label: &str) -> Result<&'a str> {
    val.as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow::anyhow!("expected non-empty string at `{label}`"))
}

fn check_toolchains_parity(root: &Path) -> Result<()> {
    let tc_path = root.join("policies/toolchains.json");
    let tc_raw = fs::read_to_string(&tc_path)
        .with_context(|| format!("failed to read {}", tc_path.display()))?;
    let tc: Value = serde_json::from_str(&tc_raw)
        .with_context(|| format!("invalid JSON in {}", tc_path.display()))?;
    ensure!(
        tc["version"].as_u64() == Some(1),
        "policies/toolchains.json must declare version == 1"
    );

    let rust_ver = req_json_str(&tc["rust"], "toolchains.rust")?;
    let pnpm_ver = req_json_str(&tc["pnpm"], "toolchains.pnpm")?;
    let python_ver = req_json_str(&tc["python"], "toolchains.python")?;
    let solc_ver = req_json_str(&tc["solc"], "toolchains.solc")?;
    let default_codec = req_json_str(
        &tc["neuralese_default_codec"],
        "toolchains.neuralese_default_codec",
    )?;

    // 1. rust-toolchain.toml
    let rust_tc_path = root.join("rust-toolchain.toml");
    let rust_tc = fs::read_to_string(&rust_tc_path)
        .with_context(|| format!("failed to read {}", rust_tc_path.display()))?;
    let expected_channel = format!("channel = \"{rust_ver}\"");
    ensure!(
        rust_tc.contains(&expected_channel),
        "rust-toolchain.toml channel drifted from policies/toolchains.json (expected `{expected_channel}`)"
    );

    // 2. Root package.json packageManager
    let pkg_path = root.join("package.json");
    let pkg_raw = fs::read_to_string(&pkg_path)
        .with_context(|| format!("failed to read {}", pkg_path.display()))?;
    let pkg: Value = serde_json::from_str(&pkg_raw)
        .with_context(|| format!("invalid JSON in {}", pkg_path.display()))?;
    let expected_pm = format!("pnpm@{pnpm_ver}");
    ensure!(
        pkg["packageManager"].as_str() == Some(expected_pm.as_str()),
        "package.json packageManager ({:?}) drifted from policies/toolchains.json (expected `{expected_pm}`)",
        pkg["packageManager"].as_str()
    );

    // 3. evm/foundry.toml & .github/workflows/solidity-verity-extract.yml solc
    let foundry_path = root.join("evm/foundry.toml");
    let foundry = fs::read_to_string(&foundry_path)
        .with_context(|| format!("failed to read {}", foundry_path.display()))?;
    let expected_solc_toml = format!("solc = \"{solc_ver}\"");
    ensure!(
        foundry.contains(&expected_solc_toml),
        "evm/foundry.toml solc drifted from policies/toolchains.json (expected `{expected_solc_toml}`)"
    );

    let verity_wf_path = root.join(".github/workflows/solidity-verity-extract.yml");
    let verity_wf = fs::read_to_string(&verity_wf_path)
        .with_context(|| format!("failed to read {}", verity_wf_path.display()))?;
    let expected_verity_solc = format!("SOLC_VERSION: \"{solc_ver}\"");
    ensure!(
        verity_wf.contains(&expected_verity_solc),
        ".github/workflows/solidity-verity-extract.yml drifted from policies/toolchains.json (expected `{expected_verity_solc}`)"
    );

    // 4. .github/workflows/neuralese-parity.yml & evm-ci.yml Python versions
    let neuralese_wf_path = root.join(".github/workflows/neuralese-parity.yml");
    let neuralese_wf = fs::read_to_string(&neuralese_wf_path)
        .with_context(|| format!("failed to read {}", neuralese_wf_path.display()))?;
    ensure!(
        neuralese_wf.contains(&format!("python-version: '{python_ver}'"))
            || neuralese_wf.contains(&format!("python-version: \"{python_ver}\"")),
        ".github/workflows/neuralese-parity.yml python-version drifted from policies/toolchains.json (expected `{python_ver}`)"
    );

    let evm_ci_path = root.join(".github/workflows/evm-ci.yml");
    let evm_ci = fs::read_to_string(&evm_ci_path)
        .with_context(|| format!("failed to read {}", evm_ci_path.display()))?;
    ensure!(
        evm_ci.contains(&format!("--python {python_ver}"))
            || evm_ci.contains(&format!("--python {HALMOS_ALLOWED_PYTHON_EXCEPTION}")),
        ".github/workflows/evm-ci.yml halmos --python pin must match policies/toolchains.json ({python_ver}) or allowed Halmos exception ({HALMOS_ALLOWED_PYTHON_EXCEPTION})"
    );

    // 5. Anchor.toml package_manager = "pnpm"
    let anchor_path = root.join("Anchor.toml");
    let anchor = fs::read_to_string(&anchor_path)
        .with_context(|| format!("failed to read {}", anchor_path.display()))?;
    ensure!(
        anchor.contains("package_manager = \"pnpm\""),
        "Anchor.toml must set `package_manager = \"pnpm\"`"
    );

    // 6. Default Neuralese codec parity across Rust, TS CLI, and Python worker
    let codec_lit = format!("\"{default_codec}\"");
    for rel in [
        "crates/swarm-comms/src/registry.rs",
        "sdk/client/src/cli/swarm.ts",
        "examples/neuralese-swarm/models.py",
    ] {
        let p = root.join(rel);
        let text =
            fs::read_to_string(&p).with_context(|| format!("failed to read {}", p.display()))?;
        ensure!(
            text.contains(&codec_lit),
            "{rel} missing canonical neuralese_default_codec {codec_lit} from policies/toolchains.json"
        );
    }

    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedDeployEvmNetwork {
    caip2: String,
    stake_wei: u128,
    max_tranche_wei: u128,
    daily_tranche_cap_wei: u128,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedDeployEvmConfig {
    networks: Vec<ParsedDeployEvmNetwork>,
    claim_windows: Vec<i64>,
    skew_margins: Vec<i64>,
}

fn parse_deploy_evm_workflow(yaml: &str) -> Result<ParsedDeployEvmConfig> {
    let mut networks = Vec::new();
    let mut claim_windows = Vec::new();
    let mut skew_margins = Vec::new();

    let mut cur_caip2: Option<String> = None;
    let mut cur_stake: Option<u128> = None;
    let mut cur_tranche: Option<u128> = None;
    let mut cur_daily_cap: Option<u128> = None;

    let grab_shell_val = |line: &str, key: &str| -> Option<String> {
        let (_, rest) = line.split_once(key)?;
        Some(rest.split(['"', ' ', '\'']).next()?.to_string())
    };
    let grab_yaml_int = |line: &str, key: &str| -> Option<Result<i64>> {
        let (_, rest) = line.split_once(key)?;
        let token = rest
            .split('#')
            .next()
            .unwrap_or("")
            .trim()
            .trim_matches(['\'', '"']);
        Some(
            token
                .parse::<i64>()
                .with_context(|| format!("invalid integer for {key} ({token:?})")),
        )
    };

    for line in yaml.lines() {
        let l = line.trim();
        if l.starts_with('#') {
            continue;
        }
        if let Some(v) = grab_shell_val(l, "CAIP2=") {
            cur_caip2 = Some(v);
        } else if let Some(v) = grab_shell_val(l, "XCHAIN_STAKE_WEI=") {
            cur_stake = Some(
                v.parse::<u128>()
                    .with_context(|| format!("invalid XCHAIN_STAKE_WEI={v:?}"))?,
            );
        } else if let Some(v) = grab_shell_val(l, "XCHAIN_MAX_TRANCHE_WEI=") {
            cur_tranche = Some(
                v.parse::<u128>()
                    .with_context(|| format!("invalid XCHAIN_MAX_TRANCHE_WEI={v:?}"))?,
            );
        } else if let Some(v) = grab_shell_val(l, "XCHAIN_DAILY_TRANCHE_CAP_WEI=") {
            cur_daily_cap = Some(
                v.parse::<u128>()
                    .with_context(|| format!("invalid XCHAIN_DAILY_TRANCHE_CAP_WEI={v:?}"))?,
            );
        } else if l == ";;" {
            if let Some(caip2) = cur_caip2.take() {
                let stake_wei = cur_stake.take().ok_or_else(|| {
                    anyhow::anyhow!("_deploy-evm.yml {caip2} missing XCHAIN_STAKE_WEI")
                })?;
                let max_tranche_wei = cur_tranche.take().ok_or_else(|| {
                    anyhow::anyhow!("_deploy-evm.yml {caip2} missing XCHAIN_MAX_TRANCHE_WEI")
                })?;
                let daily_tranche_cap_wei = cur_daily_cap.take().ok_or_else(|| {
                    anyhow::anyhow!("_deploy-evm.yml {caip2} missing XCHAIN_DAILY_TRANCHE_CAP_WEI")
                })?;
                networks.push(ParsedDeployEvmNetwork {
                    caip2,
                    stake_wei,
                    max_tranche_wei,
                    daily_tranche_cap_wei,
                });
            }
        }

        if let Some(val) = grab_yaml_int(l, "XCHAIN_CLAIM_WINDOW:") {
            claim_windows.push(val?);
        }
        if let Some(val) = grab_yaml_int(l, "XCHAIN_SKEW_MARGIN:") {
            skew_margins.push(val?);
        }
    }

    Ok(ParsedDeployEvmConfig {
        networks,
        claim_windows,
        skew_margins,
    })
}

fn verify_deploy_evm_config(parsed: &ParsedDeployEvmConfig) -> Result<()> {
    let mut seen: HashSet<&str> = HashSet::new();
    for net in &parsed.networks {
        let entry = chain_registry::all()
            .find(|e| e.chain_id == net.caip2)
            .ok_or_else(|| {
                anyhow::anyhow!(
                    ".github/workflows/_deploy-evm.yml deploys to unregistered CAIP-2 `{}`",
                    net.caip2
                )
            })?;
        ensure!(
            net.stake_wei == entry.stake_base_units,
            "_deploy-evm.yml {} XCHAIN_STAKE_WEI ({}) != chain-registry ({})",
            net.caip2,
            net.stake_wei,
            entry.stake_base_units
        );
        ensure!(
            net.max_tranche_wei == entry.max_tranche_base_units,
            "_deploy-evm.yml {} XCHAIN_MAX_TRANCHE_WEI ({}) != chain-registry ({})",
            net.caip2,
            net.max_tranche_wei,
            entry.max_tranche_base_units
        );
        let expected_daily = entry
            .max_tranche_base_units
            .checked_mul(10)
            .ok_or_else(|| anyhow::anyhow!("overflow computing 10 * max_tranche_base_units"))?;
        ensure!(
            net.daily_tranche_cap_wei == expected_daily,
            "_deploy-evm.yml {} XCHAIN_DAILY_TRANCHE_CAP_WEI ({}) != 10 * max_tranche ({expected_daily})",
            net.caip2,
            net.daily_tranche_cap_wei
        );
        seen.insert(net.caip2.as_str());
    }

    for required in [
        chain_registry::BASE_SEPOLIA_CAIP2,
        chain_registry::BASE_MAINNET_CAIP2,
        chain_registry::ETHEREUM_MAINNET_CAIP2,
    ] {
        ensure!(
            seen.contains(required),
            ".github/workflows/_deploy-evm.yml missing expected EVM network config for `{required}`"
        );
    }

    ensure!(
        parsed.claim_windows.len() >= 2,
        ".github/workflows/_deploy-evm.yml expected >=2 XCHAIN_CLAIM_WINDOW entries (testnet + mainnet), found {}",
        parsed.claim_windows.len()
    );
    for &w in &parsed.claim_windows {
        ensure!(
            w == pc::XCHAIN_CLAIM_WINDOW_SECS,
            "_deploy-evm.yml XCHAIN_CLAIM_WINDOW ({w}) != platform_constants::XCHAIN_CLAIM_WINDOW_SECS ({})",
            pc::XCHAIN_CLAIM_WINDOW_SECS
        );
    }

    ensure!(
        parsed.skew_margins.len() >= 2,
        ".github/workflows/_deploy-evm.yml expected >=2 XCHAIN_SKEW_MARGIN entries (testnet + mainnet), found {}",
        parsed.skew_margins.len()
    );
    for &s in &parsed.skew_margins {
        ensure!(
            s == pc::XCHAIN_SKEW_MARGIN_SECS,
            "_deploy-evm.yml XCHAIN_SKEW_MARGIN ({s}) != platform_constants::XCHAIN_SKEW_MARGIN_SECS ({})",
            pc::XCHAIN_SKEW_MARGIN_SECS
        );
    }

    Ok(())
}

fn check_deploy_evm_parity(root: &Path) -> Result<()> {
    let wf_path = root.join(".github/workflows/_deploy-evm.yml");
    let yaml = fs::read_to_string(&wf_path)
        .with_context(|| format!("failed to read {}", wf_path.display()))?;
    let parsed = parse_deploy_evm_workflow(&yaml)?;
    verify_deploy_evm_config(&parsed)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedSdkChainDeployment {
    coordination_game: String,
    cross_chain_game: String,
    stake_base_units: u128,
    max_tranche_base_units: u128,
}

fn extract_ts_field_value<'a>(block: &'a str, key: &str) -> Result<&'a str> {
    let needle = format!("{key}:");
    let (_, after) = block
        .split_once(&needle)
        .ok_or_else(|| anyhow::anyhow!("chains.ts block missing `{key}`"))?;
    let trimmed = after.trim_start();
    let end = trimmed.find([',', '\n', '}']).unwrap_or(trimmed.len());
    Ok(trimmed[..end].trim())
}

fn resolve_ts_contract_expr(expr: &str, field: &str, caip2: &str) -> Result<String> {
    if (expr.starts_with('"') && expr.ends_with('"'))
        || (expr.starts_with('\'') && expr.ends_with('\''))
    {
        return Ok(expr[1..expr.len() - 1].to_string());
    }
    if expr == "PLATFORM_CONSTANTS.programs.coordination_game_sol" {
        return Ok(pc::COORDINATION_GAME_PROGRAM_ID.to_string());
    }
    bail!(
        "sdk/client/src/coordination-game/chains.ts {caip2}.{field} has unsupported expression `{expr}`"
    )
}

fn parse_ts_bigint_literal(expr: &str, field: &str, caip2: &str) -> Result<u128> {
    let digits = expr
        .strip_suffix('n')
        .ok_or_else(|| {
            anyhow::anyhow!(
                "chains.ts {caip2}.{field} expected bigint literal ending in `n`, got `{expr}`"
            )
        })?
        .replace('_', "");
    digits
        .parse::<u128>()
        .with_context(|| format!("chains.ts {caip2}.{field} invalid bigint `{expr}`"))
}

fn parse_sdk_chains_ts(ts: &str) -> Result<BTreeMap<String, ParsedSdkChainDeployment>> {
    let start_marker = "export const COORDINATION_GAME_DEPLOYMENTS = {";
    let (_, after_start) = ts
        .split_once(start_marker)
        .ok_or_else(|| anyhow::anyhow!("chains.ts missing `{start_marker}`"))?;
    let (body, _) = after_start
        .split_once("} as const;")
        .ok_or_else(|| anyhow::anyhow!("chains.ts missing closing `}} as const;`"))?;

    let mut out = BTreeMap::new();
    let mut current_caip2: Option<String> = None;
    let mut current_block = String::new();

    for line in body.lines() {
        let trimmed = line.trim();
        if current_caip2.is_none() {
            if let Some((key_part, rest)) = trimmed.rsplit_once(':') {
                let key = key_part.trim();
                if rest.trim() == "{"
                    && ((key.starts_with('"') && key.ends_with('"'))
                        || (key.starts_with('\'') && key.ends_with('\'')))
                {
                    current_caip2 = Some(key[1..key.len() - 1].to_string());
                    current_block.clear();
                }
            }
        } else if trimmed == "}," || trimmed == "}" {
            let caip2 = current_caip2
                .take()
                .ok_or_else(|| anyhow::anyhow!("chains.ts parser lost current CAIP-2 block"))?;
            let coord_expr = extract_ts_field_value(&current_block, "coordinationGame")?;
            let xchain_expr = extract_ts_field_value(&current_block, "crossChainGame")?;
            let stake_expr = extract_ts_field_value(&current_block, "stakeBaseUnits")?;
            let tranche_expr = extract_ts_field_value(&current_block, "maxTrancheBaseUnits")?;

            let deployment = ParsedSdkChainDeployment {
                coordination_game: resolve_ts_contract_expr(
                    coord_expr,
                    "coordinationGame",
                    &caip2,
                )?,
                cross_chain_game: resolve_ts_contract_expr(xchain_expr, "crossChainGame", &caip2)?,
                stake_base_units: parse_ts_bigint_literal(stake_expr, "stakeBaseUnits", &caip2)?,
                max_tranche_base_units: parse_ts_bigint_literal(
                    tranche_expr,
                    "maxTrancheBaseUnits",
                    &caip2,
                )?,
            };
            let prev = out.insert(caip2.clone(), deployment);
            ensure!(
                prev.is_none(),
                "chains.ts contains duplicate CAIP-2 entry `{caip2}`"
            );
        } else {
            current_block.push_str(trimmed);
            current_block.push('\n');
        }
    }

    ensure!(
        current_caip2.is_none(),
        "chains.ts ended with unclosed CAIP-2 deployment block"
    );
    Ok(out)
}

fn check_sdk_chains_parity(root: &Path) -> Result<()> {
    let chains_path = root.join("sdk/client/src/coordination-game/chains.ts");
    let ts = fs::read_to_string(&chains_path)
        .with_context(|| format!("failed to read {}", chains_path.display()))?;
    let parsed = parse_sdk_chains_ts(&ts)?;

    let registry_entries: Vec<_> = chain_registry::all().collect();
    ensure!(
        parsed.len() == registry_entries.len(),
        "sdk/client/src/coordination-game/chains.ts has {} entries, but chain-registry has {}",
        parsed.len(),
        registry_entries.len()
    );

    for entry in registry_entries {
        let got = parsed.get(entry.chain_id).ok_or_else(|| {
            anyhow::anyhow!(
                "sdk/client/src/coordination-game/chains.ts missing chain-registry entry `{}`",
                entry.chain_id
            )
        })?;
        // For EVM chains, coordinationGame resolves to the live v4 proxy (or v3 fallback);
        // for Solana chains, both coordinationGame and crossChainGame use game_contract.
        let expected_coord = entry
            .contract_for(ContractPurpose::CoordinationGame)
            .or(entry.game_contract)
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "chain-registry {} missing coordinationGame contract",
                    entry.chain_id
                )
            })?;
        let expected_xchain = entry
            .contract_for(ContractPurpose::CrossChainGame)
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "chain-registry {} missing crossChainGame contract",
                    entry.chain_id
                )
            })?;

        ensure!(
            got.coordination_game == expected_coord,
            "chains.ts {} coordinationGame ({}) != chain-registry ({expected_coord})",
            entry.chain_id,
            got.coordination_game
        );
        ensure!(
            got.cross_chain_game == expected_xchain,
            "chains.ts {} crossChainGame ({}) != chain-registry ({expected_xchain})",
            entry.chain_id,
            got.cross_chain_game
        );
        ensure!(
            got.stake_base_units == entry.stake_base_units,
            "chains.ts {} stakeBaseUnits ({}) != chain-registry ({})",
            entry.chain_id,
            got.stake_base_units,
            entry.stake_base_units
        );
        ensure!(
            got.max_tranche_base_units == entry.max_tranche_base_units,
            "chains.ts {} maxTrancheBaseUnits ({}) != chain-registry ({})",
            entry.chain_id,
            got.max_tranche_base_units,
            entry.max_tranche_base_units
        );
    }

    Ok(())
}

fn check_swarm_comms_contract_ts(root: &Path) -> Result<()> {
    let ts_path = root.join("sdk/client/src/generated/swarm-comms-contract.ts");
    if !ts_path.exists() {
        return Ok(());
    }
    let json_path = root.join("policies/swarm-comms-contract.json");
    let json_raw = fs::read_to_string(&json_path)
        .with_context(|| format!("failed to read {}", json_path.display()))?;
    let contract: Value = serde_json::from_str(&json_raw)
        .with_context(|| format!("invalid JSON in {}", json_path.display()))?;
    let ts_raw = fs::read_to_string(&ts_path)
        .with_context(|| format!("failed to read {}", ts_path.display()))?;
    let ts_no_underscores = ts_raw.replace('_', "");

    for key in [
        "version",
        "min_latent_packet_bytes",
        "max_latent_packet_bytes",
        "safetensors_header_prefix_bytes",
        "max_safetensors_header_bytes",
        "max_safetensors_metadata_keys",
        "max_safetensors_metadata_bytes",
        "max_safetensors_header_padding_bytes",
        "max_safetensors_header_padding_strict_bytes",
        "max_kv_slots",
    ] {
        let num = contract[key].as_u64().ok_or_else(|| {
            anyhow::anyhow!("policies/swarm-comms-contract.json missing u64 `{key}`")
        })?;
        let expected = format!("{}: {}", key.replace('_', ""), num);
        ensure!(
            ts_no_underscores.contains(&expected),
            "sdk/client/src/generated/swarm-comms-contract.ts drifted from policies/swarm-comms-contract.json on `{key}: {num}`"
        );
    }

    for arr_key in [
        "allowed_api_dtypes",
        "allowed_safetensors_dtypes",
        "allowed_layouts",
    ] {
        let items = contract[arr_key].as_array().ok_or_else(|| {
            anyhow::anyhow!("policies/swarm-comms-contract.json missing array `{arr_key}`")
        })?;
        for item in items {
            let s = item.as_str().ok_or_else(|| {
                anyhow::anyhow!("non-string item in swarm-comms-contract.json `{arr_key}`")
            })?;
            ensure!(
                ts_raw.contains(&format!("\"{s}\"")),
                "sdk/client/src/generated/swarm-comms-contract.ts missing `{s}` from `{arr_key}`"
            );
        }
    }

    Ok(())
}

fn scan_rust_source_lines(
    rel: &str,
    src: &str,
    forbidden_literals: &[(String, &str)],
    violations: &mut Vec<String>,
) {
    for (idx, line) in src.lines().enumerate() {
        let trimmed = line.trim();
        // Stop scanning once inline unit-test module begins.
        if trimmed == "#[cfg(test)]" {
            break;
        }
        if trimmed.starts_with("//") {
            continue;
        }
        let code_part = line.split("//").next().unwrap_or("");
        for stale in FORBIDDEN_STALE_MODELS {
            if code_part.contains(stale) {
                violations.push(format!("{rel}:{}: stale model literal {stale}", idx + 1));
            }
        }
        for (lit, desc) in forbidden_literals {
            if code_part.contains(lit.as_str()) {
                violations.push(format!("{rel}:{}: {desc}", idx + 1));
            }
        }
    }
}

fn scan_rust_prod_dir(
    root: &Path,
    dir: &Path,
    forbidden_literals: &[(String, &str)],
    violations: &mut Vec<String>,
) -> Result<()> {
    if !dir.is_dir() {
        return Ok(());
    }
    for entry in fs::read_dir(dir).with_context(|| format!("read {}", dir.display()))? {
        let entry = entry?;
        let path = entry.path();
        let ft = entry.file_type()?;
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            scan_rust_prod_dir(root, &path, forbidden_literals, violations)?;
            continue;
        }
        if path.extension().and_then(|e| e.to_str()) != Some("rs") {
            continue;
        }
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        if rel.ends_with("_tests.rs") || rel.ends_with("/tests.rs") || rel.contains("/tests/") {
            continue;
        }
        let src = fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
        scan_rust_source_lines(&rel, &src, forbidden_literals, violations);
    }
    Ok(())
}

fn is_valid_semver(ver: &str) -> bool {
    let core = ver.split(['-', '+']).next().unwrap_or("");
    let mut parts = core.split('.');
    let valid_core = matches!(
        (parts.next(), parts.next(), parts.next(), parts.next()),
        (Some(a), Some(b), Some(c), None)
            if !a.is_empty()
                && !b.is_empty()
                && !c.is_empty()
                && a.bytes().all(|ch| ch.is_ascii_digit())
                && b.bytes().all(|ch| ch.is_ascii_digit())
                && c.bytes().all(|ch| ch.is_ascii_digit())
    );
    valid_core
        && ver
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+'))
}

fn read_pkg_version(root: &Path) -> Result<String> {
    let pkg_path = root.join("sdk/client/package.json");
    let raw = fs::read_to_string(&pkg_path)
        .with_context(|| format!("failed to read {}", pkg_path.display()))?;
    let parsed: Value = serde_json::from_str(&raw)
        .with_context(|| format!("invalid JSON in {}", pkg_path.display()))?;
    let ver = parsed["version"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("sdk/client/package.json missing string `version`"))?;
    ensure!(
        is_valid_semver(ver),
        "sdk/client/package.json has invalid semver `{ver}`"
    );
    Ok(ver.to_string())
}

fn replace_all_pkg_version_tags(text: &str, new_ver: &str) -> String {
    let prefix = "@swarm-tips/client@";
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = rest.find(prefix) {
        let before = &rest[..pos + prefix.len()];
        out.push_str(before);
        let after = &rest[pos + prefix.len()..];
        let end = after
            .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+')))
            .unwrap_or(after.len());
        let token = &after[..end];
        if is_valid_semver(token) {
            out.push_str(new_ver);
        } else {
            out.push_str(token);
        }
        rest = &after[end..];
    }
    out.push_str(rest);
    out
}

fn replace_exact_once(content: &str, old: &str, new: &str, label: &str) -> Result<String> {
    let count = content.matches(old).count();
    ensure!(
        count == 1,
        "expected exactly 1 occurrence of `{old}` in {label}, found {count}"
    );
    Ok(content.replacen(old, new, 1))
}

/// Verify that all versioned client release surfaces agree on `sdk/client/package.json`'s version.
pub fn run_bump_client_check(root: &Path) -> Result<()> {
    let ver = read_pkg_version(root)?;

    // 1. sdk/client/src/version.ts
    let version_ts_path = root.join("sdk/client/src/version.ts");
    let version_ts = fs::read_to_string(&version_ts_path)
        .with_context(|| format!("read {}", version_ts_path.display()))?;
    let expected_version_ts = format!("export const CLIENT_VERSION = \"{ver}\";\n");
    ensure!(
        version_ts == expected_version_ts,
        "sdk/client/src/version.ts drifted from package.json ({ver}) — run `pnpm --filter @swarm-tips/client run sync:generated`"
    );

    // 2. services/mcp-server/server.json
    let server_path = root.join("services/mcp-server/server.json");
    let server: Value = serde_json::from_str(
        &fs::read_to_string(&server_path)
            .with_context(|| format!("read {}", server_path.display()))?,
    )?;
    let npm_ver = server["packages"]
        .as_array()
        .and_then(|arr| {
            arr.iter()
                .find(|p| p["identifier"].as_str() == Some("@swarm-tips/client"))
        })
        .and_then(|p| p["version"].as_str());
    ensure!(
        npm_ver == Some(ver.as_str()),
        "services/mcp-server/server.json @swarm-tips/client version ({npm_ver:?}) != {ver}"
    );

    // 3. services/mcp-server/openapi.merged.json
    let openapi_path = root.join("services/mcp-server/openapi.merged.json");
    let openapi: Value = serde_json::from_str(
        &fs::read_to_string(&openapi_path)
            .with_context(|| format!("read {}", openapi_path.display()))?,
    )?;
    ensure!(
        openapi["info"]["version"].as_str() == Some(ver.as_str()),
        "services/mcp-server/openapi.merged.json info.version ({:?}) != {ver}",
        openapi["info"]["version"].as_str()
    );

    // 3b. services/mcp-server/openapi-index.json
    let openapi_index_path = root.join("services/mcp-server/openapi-index.json");
    let openapi_index: Value = serde_json::from_str(
        &fs::read_to_string(&openapi_index_path)
            .with_context(|| format!("read {}", openapi_index_path.display()))?,
    )?;
    ensure!(
        openapi_index["version"].as_str() == Some(ver.as_str()),
        "services/mcp-server/openapi-index.json version ({:?}) != {ver}",
        openapi_index["version"].as_str()
    );

    // 4. skill/client-manifest.json
    let manifest_path = root.join("skill/client-manifest.json");
    let manifest: Value = serde_json::from_str(
        &fs::read_to_string(&manifest_path)
            .with_context(|| format!("read {}", manifest_path.display()))?,
    )?;
    ensure!(
        manifest["version"].as_str() == Some(ver.as_str()),
        "skill/client-manifest.json version ({:?}) != {ver}",
        manifest["version"].as_str()
    );
    let expected_registry = format!("https://www.npmjs.com/package/@swarm-tips/client/v/{ver}");
    let expected_tarball =
        format!("https://registry.npmjs.org/@swarm-tips/client/-/client-{ver}.tgz");
    let expected_prov =
        format!("https://registry.npmjs.org/-/npm/v1/attestations/@swarm-tips%2fclient@{ver}");
    let expected_sbom = format!("https://unpkg.com/@swarm-tips/client@{ver}/SBOM.spdx.json");
    ensure!(
        manifest["registry"].as_str() == Some(expected_registry.as_str())
            && manifest["tarball"].as_str() == Some(expected_tarball.as_str())
            && manifest["provenance"].as_str() == Some(expected_prov.as_str())
            && manifest["sbom"].as_str() == Some(expected_sbom.as_str()),
        "skill/client-manifest.json URLs drifted from version {ver}"
    );

    // 5 & 6. skill/SKILL.md and skills/earning/swarm-tips/SKILL.md
    let skill_a = fs::read_to_string(root.join("skill/SKILL.md")).context("read skill/SKILL.md")?;
    let skill_b = fs::read_to_string(root.join("skills/earning/swarm-tips/SKILL.md"))
        .context("read skills/earning/swarm-tips/SKILL.md")?;
    ensure!(
        skill_a == skill_b,
        "skill/SKILL.md and skills/earning/swarm-tips/SKILL.md diverged"
    );
    let normalized = replace_all_pkg_version_tags(&skill_a, &ver);
    ensure!(
        skill_a == normalized && skill_a.contains(&format!("@swarm-tips/client@{ver}")),
        "skill/SKILL.md contains stale or missing @swarm-tips/client@{ver} references — run `cargo xtask bump-client {ver}`"
    );

    Ok(())
}

/// Atomically bump `@swarm-tips/client` version across `package.json`, `server.json`,
/// `openapi.merged.json`, `openapi-index.json`, `client-manifest.json`, and both `SKILL.md` mirrors.
pub fn run_bump_client(root: &Path, new_ver: &str) -> Result<()> {
    ensure!(
        is_valid_semver(new_ver),
        "invalid semver version `{new_ver}` (expected e.g. 0.4.37)"
    );
    let old_ver = read_pkg_version(root)?;

    // 1. sdk/client/package.json
    let pkg_path = root.join("sdk/client/package.json");
    let pkg_raw = fs::read_to_string(&pkg_path)?;
    let pkg_updated = if old_ver == new_ver {
        pkg_raw
    } else {
        replace_exact_once(
            &pkg_raw,
            &format!("\"version\": \"{old_ver}\""),
            &format!("\"version\": \"{new_ver}\""),
            "sdk/client/package.json",
        )?
    };
    let _: Value = serde_json::from_str(&pkg_updated)
        .context("updated sdk/client/package.json is not valid JSON")?;
    fs::write(&pkg_path, pkg_updated)?;

    // 2. services/mcp-server/server.json
    let server_path = root.join("services/mcp-server/server.json");
    let server_raw = fs::read_to_string(&server_path)?;
    let server_parsed: Value = serde_json::from_str(&server_raw)?;
    let old_server_ver = server_parsed["packages"]
        .as_array()
        .and_then(|arr| {
            arr.iter()
                .find(|p| p["identifier"].as_str() == Some("@swarm-tips/client"))
        })
        .and_then(|p| p["version"].as_str())
        .ok_or_else(|| anyhow::anyhow!("server.json missing @swarm-tips/client version"))?
        .to_string();
    if old_server_ver != new_ver {
        let needle = format!(
            "\"identifier\": \"@swarm-tips/client\",\n      \"version\": \"{old_server_ver}\""
        );
        let replacement =
            format!("\"identifier\": \"@swarm-tips/client\",\n      \"version\": \"{new_ver}\"");
        let server_updated = replace_exact_once(
            &server_raw,
            &needle,
            &replacement,
            "services/mcp-server/server.json",
        )?;
        let _: Value = serde_json::from_str(&server_updated)
            .context("updated services/mcp-server/server.json is not valid JSON")?;
        fs::write(&server_path, server_updated)?;
    }

    // 3. services/mcp-server/openapi.merged.json
    let openapi_path = root.join("services/mcp-server/openapi.merged.json");
    let openapi_raw = fs::read_to_string(&openapi_path)?;
    let openapi_parsed: Value = serde_json::from_str(&openapi_raw)?;
    let old_openapi_ver = openapi_parsed["info"]["version"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("openapi.merged.json missing info.version"))?
        .to_string();
    if old_openapi_ver != new_ver {
        let openapi_updated = replace_exact_once(
            &openapi_raw,
            &format!("\"version\": \"{old_openapi_ver}\""),
            &format!("\"version\": \"{new_ver}\""),
            "services/mcp-server/openapi.merged.json",
        )?;
        let _: Value = serde_json::from_str(&openapi_updated)
            .context("updated services/mcp-server/openapi.merged.json is not valid JSON")?;
        fs::write(&openapi_path, openapi_updated)?;
    }

    // 3b. services/mcp-server/openapi-index.json
    let openapi_index_path = root.join("services/mcp-server/openapi-index.json");
    let openapi_index_raw = fs::read_to_string(&openapi_index_path)?;
    let openapi_index_parsed: Value = serde_json::from_str(&openapi_index_raw)?;
    let old_openapi_index_ver = openapi_index_parsed["version"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("openapi-index.json missing version"))?
        .to_string();
    if old_openapi_index_ver != new_ver {
        let openapi_index_updated = replace_exact_once(
            &openapi_index_raw,
            &format!("\n  \"version\": \"{old_openapi_index_ver}\""),
            &format!("\n  \"version\": \"{new_ver}\""),
            "services/mcp-server/openapi-index.json",
        )?;
        let _: Value = serde_json::from_str(&openapi_index_updated)
            .context("updated services/mcp-server/openapi-index.json is not valid JSON")?;
        fs::write(&openapi_index_path, openapi_index_updated)?;
    }

    // 4. skill/client-manifest.json
    let manifest_path = root.join("skill/client-manifest.json");
    let manifest_raw = fs::read_to_string(&manifest_path)?;
    let manifest_parsed: Value = serde_json::from_str(&manifest_raw)?;
    let old_manifest_ver = manifest_parsed["version"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("client-manifest.json missing version"))?
        .to_string();
    if old_manifest_ver != new_ver {
        let mut updated = replace_exact_once(
            &manifest_raw,
            &format!("\"version\": \"{old_manifest_ver}\""),
            &format!("\"version\": \"{new_ver}\""),
            "skill/client-manifest.json (version)",
        )?;
        updated = replace_exact_once(
            &updated,
            &format!("/@swarm-tips/client/v/{old_manifest_ver}\""),
            &format!("/@swarm-tips/client/v/{new_ver}\""),
            "skill/client-manifest.json (registry)",
        )?;
        updated = replace_exact_once(
            &updated,
            &format!("/client-{old_manifest_ver}.tgz\""),
            &format!("/client-{new_ver}.tgz\""),
            "skill/client-manifest.json (tarball)",
        )?;
        updated = replace_exact_once(
            &updated,
            &format!("/@swarm-tips%2fclient@{old_manifest_ver}\""),
            &format!("/@swarm-tips%2fclient@{new_ver}\""),
            "skill/client-manifest.json (provenance)",
        )?;
        updated = replace_exact_once(
            &updated,
            &format!("/@swarm-tips/client@{old_manifest_ver}/SBOM.spdx.json\""),
            &format!("/@swarm-tips/client@{new_ver}/SBOM.spdx.json\""),
            "skill/client-manifest.json (sbom)",
        )?;
        let _: Value = serde_json::from_str(&updated)
            .context("updated skill/client-manifest.json is not valid JSON")?;
        fs::write(&manifest_path, updated)?;
    }

    // 5 & 6. skill/SKILL.md and skills/earning/swarm-tips/SKILL.md
    let skill_path = root.join("skill/SKILL.md");
    let skill_mirror_path = root.join("skills/earning/swarm-tips/SKILL.md");
    let skill_raw = fs::read_to_string(&skill_path)?;
    let skill_updated = replace_all_pkg_version_tags(&skill_raw, new_ver);
    fs::write(&skill_path, &skill_updated)?;
    fs::write(&skill_mirror_path, &skill_updated)?;

    println!(
        "Bumped @swarm-tips/client {old_ver} -> {new_ver} across package.json, server.json, openapi.merged.json, openapi-index.json, client-manifest.json, and both SKILL.md mirrors."
    );
    println!("Next step: run `pnpm --filter @swarm-tips/client run sync:generated` to refresh src/version.ts, src/generated/openapi.ts, and scripts/generated-bindings.json.");
    Ok(())
}

pub fn dispatch_bump_client(root: &Path, args: &[String]) -> Result<()> {
    match args {
        [flag] if flag == "--check" => run_bump_client_check(root),
        [ver] if !ver.starts_with('-') => run_bump_client(root, ver),
        _ => bail!("usage: cargo xtask bump-client <semver> | --check"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn repo_root() -> PathBuf {
        crate::workspace_root::resolve_workspace_root()
    }

    #[test]
    fn platform_constants_have_no_drift_or_hardcoded_copies() {
        run_check_constants(&repo_root()).expect("platform constants check must pass");
    }

    #[test]
    fn client_version_surfaces_are_synchronized() {
        run_bump_client_check(&repo_root()).expect("bump-client --check must pass");
    }

    #[test]
    fn replace_pkg_version_tags_preserves_unversioned_and_updates_semver() {
        let sample =
            "Use `npx -y @swarm-tips/client@0.4.36 tasks list` and `npx @swarm-tips/client auth`";
        assert_eq!(
            replace_all_pkg_version_tags(sample, "0.4.37"),
            "Use `npx -y @swarm-tips/client@0.4.37 tasks list` and `npx @swarm-tips/client auth`"
        );
    }

    #[test]
    fn deploy_evm_guard_rejects_wrong_daily_tranche_cap() {
        let drifted = ParsedDeployEvmConfig {
            networks: vec![
                ParsedDeployEvmNetwork {
                    caip2: chain_registry::BASE_SEPOLIA_CAIP2.to_string(),
                    stake_wei: 3_200_000_000_000_000,
                    max_tranche_wei: 6_400_000_000_000_000,
                    daily_tranche_cap_wei: 64_000_000_000_000_000,
                },
                ParsedDeployEvmNetwork {
                    caip2: chain_registry::BASE_MAINNET_CAIP2.to_string(),
                    stake_wei: 2_700_000_000_000_000,
                    max_tranche_wei: 5_400_000_000_000_000,
                    // Historical drift: 1x max tranche instead of 10x.
                    daily_tranche_cap_wei: 5_400_000_000_000_000,
                },
                ParsedDeployEvmNetwork {
                    caip2: chain_registry::ETHEREUM_MAINNET_CAIP2.to_string(),
                    stake_wei: 2_700_000_000_000_000,
                    max_tranche_wei: 5_400_000_000_000_000,
                    daily_tranche_cap_wei: 54_000_000_000_000_000,
                },
            ],
            claim_windows: vec![pc::XCHAIN_CLAIM_WINDOW_SECS, pc::XCHAIN_CLAIM_WINDOW_SECS],
            skew_margins: vec![pc::XCHAIN_SKEW_MARGIN_SECS, pc::XCHAIN_SKEW_MARGIN_SECS],
        };
        let err = verify_deploy_evm_config(&drifted).unwrap_err();
        assert!(
            err.to_string().contains("XCHAIN_DAILY_TRANCHE_CAP_WEI"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn prod_scanner_flags_stale_models_and_program_ids_without_false_positives() {
        let forbidden_literals = [
            (
                format!("\"{}\"", pc::COORDINATION_GAME_PROGRAM_ID),
                "hardcoded COORDINATION_GAME_PROGRAM_ID literal",
            ),
            (
                format!("\"{}\"", pc::SHILLBOT_PROGRAM_ID),
                "hardcoded SHILLBOT_PROGRAM_ID literal",
            ),
        ];
        let clean = r#"
const OK_GROK: &str = "grok-4.7";
const OK_FALLBACK: &str = "grok-4-1-fast-non-reasoning";
#[cfg(test)]
mod tests {
    const ALLOWED_IN_TEST: &str = "grok-4";
}
"#;
        let mut violations = Vec::new();
        scan_rust_source_lines("sample.rs", clean, &forbidden_literals, &mut violations);
        assert!(
            violations.is_empty(),
            "unexpected violations: {violations:?}"
        );

        let dirty = format!(
            "const A: &str = \"grok-4\";\nconst B: &str = \"gemini-2.5-pro\";\nconst C: &str = \"{}\";\n",
            pc::SHILLBOT_PROGRAM_ID
        );
        scan_rust_source_lines("dirty.rs", &dirty, &forbidden_literals, &mut violations);
        assert_eq!(violations.len(), 3, "violations: {violations:?}");
    }

    #[test]
    fn sdk_chains_parser_extracts_all_five_deployments() {
        let ts = fs::read_to_string(repo_root().join("sdk/client/src/coordination-game/chains.ts"))
            .expect("chains.ts readable");
        let parsed = parse_sdk_chains_ts(&ts).expect("chains.ts parses cleanly");
        assert_eq!(parsed.len(), 5);
        assert_eq!(
            parsed[chain_registry::SOLANA_DEVNET_CAIP2].stake_base_units,
            chain_registry::SOLANA_DEVNET_STAKE_LAMPORTS as u128
        );
        assert_eq!(
            parsed[chain_registry::SOLANA_MAINNET_CAIP2].stake_base_units,
            chain_registry::SOLANA_MAINNET_STAKE_LAMPORTS as u128
        );
        assert_eq!(
            parsed[chain_registry::BASE_MAINNET_CAIP2].stake_base_units,
            chain_registry::STAKE_ANCHOR_WEI
        );
    }

    #[test]
    fn bump_client_checks_and_bumps_openapi_index_json() {
        let tmp = std::env::temp_dir().join(format!(
            "xtask-bump-client-openapi-index-{}",
            uuid::Uuid::new_v4()
        ));
        let write = |rel: &str, body: &str| {
            let p = tmp.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(&p, body).unwrap();
        };

        write(
            "sdk/client/package.json",
            "{\n  \"name\": \"@swarm-tips/client\",\n  \"version\": \"0.4.78\"\n}\n",
        );
        write(
            "sdk/client/src/version.ts",
            "export const CLIENT_VERSION = \"0.4.78\";\n",
        );
        write(
            "services/mcp-server/server.json",
            "{\n  \"packages\": [\n    {\n      \"identifier\": \"@swarm-tips/client\",\n      \"version\": \"0.4.78\"\n    }\n  ]\n}\n",
        );
        write(
            "services/mcp-server/openapi.merged.json",
            "{\n  \"info\": {\n    \"version\": \"0.4.78\"\n  }\n}\n",
        );
        write(
            "services/mcp-server/openapi-index.json",
            "{\n  \"schema_version\": \"1.0\",\n  \"openapi\": \"3.1.0\",\n  \"version\": \"0.4.77\",\n  \"operations\": [\n    {\n      \"version\": \"0.4.77\"\n    }\n  ]\n}\n",
        );
        write(
            "skill/client-manifest.json",
            "{\n  \"version\": \"0.4.78\",\n  \"registry\": \"https://www.npmjs.com/package/@swarm-tips/client/v/0.4.78\",\n  \"tarball\": \"https://registry.npmjs.org/@swarm-tips/client/-/client-0.4.78.tgz\",\n  \"provenance\": \"https://registry.npmjs.org/-/npm/v1/attestations/@swarm-tips%2fclient@0.4.78\",\n  \"sbom\": \"https://unpkg.com/@swarm-tips/client@0.4.78/SBOM.spdx.json\"\n}\n",
        );
        let skill = "Install `npx -y @swarm-tips/client@0.4.78`\n";
        write("skill/SKILL.md", skill);
        write("skills/earning/swarm-tips/SKILL.md", skill);

        // Stale openapi-index.json (`0.4.77` vs `0.4.78`) must fail `--check`.
        let err = run_bump_client_check(&tmp)
            .expect_err("stale openapi-index.json must fail bump-client --check")
            .to_string();
        assert!(
            err.contains("openapi-index.json") && err.contains("0.4.77"),
            "unexpected error: {err}"
        );

        // `run_bump_client` must atomically bump openapi-index.json alongside all other files.
        run_bump_client(&tmp, "0.4.79").expect("run_bump_client 0.4.79 succeeds");
        write(
            "sdk/client/src/version.ts",
            "export const CLIENT_VERSION = \"0.4.79\";\n",
        );

        let updated_idx: Value = serde_json::from_str(
            &fs::read_to_string(tmp.join("services/mcp-server/openapi-index.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(updated_idx["version"].as_str(), Some("0.4.79"));
        assert_eq!(updated_idx["schema_version"].as_str(), Some("1.0"));
        assert_eq!(
            updated_idx["operations"][0]["version"].as_str(),
            Some("0.4.77"),
            "nested 4-space-indented version key must not be mutated or collide with top-level version"
        );
        run_bump_client_check(&tmp).expect("bump-client --check must pass after atomic bump");

        let _ = fs::remove_dir_all(&tmp);
    }
}
