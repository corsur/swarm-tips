//! Anti-divergence CI guardrails enforcing the Locked Standard in `AGENTS.md`:
//! One Unified JS/TS SDK & CLI (`@swarm-tips/client`), One MCP Server (`services/mcp-server`),
//! and strict directory/auth boundaries across `sdk/` and `examples/`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

const ALLOWED_SDK_ENTRIES: &[&str] = &["client", "vow-verifier-py"];

fn repo_root() -> PathBuf {
    crate::workspace_root::resolve_workspace_root()
}

#[test]
fn one_unified_sdk_package_boundary() {
    let root = repo_root();
    let sdk_dir = root.join("sdk");
    assert!(sdk_dir.is_dir(), "missing sdk/ directory");

    // 1. Top-level entries in `sdk/` must strictly belong to the narrow allowlist
    // (`client` for `@swarm-tips/client` + `vow-verifier-py` for the Python VOW reference verifier).
    let mut unexpected_sdk_entries = Vec::new();
    for entry in std::fs::read_dir(&sdk_dir).expect("read sdk/").flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || name == "node_modules" {
            continue;
        }
        if !ALLOWED_SDK_ENTRIES.contains(&name.as_str()) {
            unexpected_sdk_entries.push(name);
        }
    }
    unexpected_sdk_entries.sort();
    assert!(
        unexpected_sdk_entries.is_empty(),
        "Parallel SDK packages or loose files under `sdk/` are forbidden (add subpath exports inside `sdk/client` instead — see AGENTS.md): {unexpected_sdk_entries:?}"
    );

    // 2. `pnpm-workspace.yaml` must not register a second SDK package under `sdk/`.
    let ws_yaml = std::fs::read_to_string(root.join("pnpm-workspace.yaml"))
        .expect("read pnpm-workspace.yaml");
    for line in ws_yaml.lines() {
        let trimmed = line
            .trim()
            .trim_start_matches('-')
            .trim()
            .trim_matches(['"', '\'']);
        if trimmed.starts_with("sdk/") && trimmed != "sdk/client" {
            panic!(
                "pnpm-workspace.yaml must not declare a parallel SDK package under `sdk/`: found `{trimmed}`"
            );
        }
    }

    // 3. No `package.json` outside `sdk/client/` may declare a `bin` or a `@swarm-tips/*` package name.
    let mut stack = vec![root.clone()];
    let mut bad_pkg_jsons = Vec::new();
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(rel_path) = path.strip_prefix(&root) else {
                continue;
            };
            let rel = rel_path.to_string_lossy().replace('\\', "/");
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                let name = entry.file_name();
                let name_str = name.to_string_lossy();
                if matches!(
                    name_str.as_ref(),
                    ".git" | "target" | "node_modules" | ".anchor" | "dist" | ".venv" | "evm"
                ) {
                    continue;
                }
                stack.push(path);
            } else if path.file_name().and_then(|s| s.to_str()) == Some("package.json") {
                if rel == "package.json" || rel == "sdk/client/package.json" {
                    continue;
                }
                let raw = std::fs::read_to_string(&path).expect("read package.json");
                let parsed: serde_json::Value =
                    serde_json::from_str(&raw).expect("parse package.json");
                if parsed.get("bin").is_some() {
                    bad_pkg_jsons.push(format!("{rel}: declares `bin` outside sdk/client"));
                }
                if let Some(pkg_name) = parsed.get("name").and_then(|v| v.as_str()) {
                    if pkg_name.starts_with("@swarm-tips/") {
                        bad_pkg_jsons.push(format!(
                            "{rel}: declares `@swarm-tips/*` package `{pkg_name}` outside sdk/client"
                        ));
                    }
                }
            }
        }
    }
    bad_pkg_jsons.sort();
    assert!(
        bad_pkg_jsons.is_empty(),
        "Competing JS/TS SDK or CLI packages detected outside `sdk/client` (see AGENTS.md): {bad_pkg_jsons:#?}"
    );
}

#[test]
fn neuralese_ml_companion_uses_canonical_auth_and_security_conventions() {
    let root = repo_root();
    let proto = std::fs::read_to_string(root.join("examples/neuralese-swarm/protocol.py"))
        .expect("read examples/neuralese-swarm/protocol.py");
    for required in [
        "SWARM_SOLANA_KEYPAIR_PATH",
        "SWARM_AUTH_TOKEN",
        "SWARM_MCP_URL",
        "SWARM_GAME_URL",
        "0o077",
        r"\A[0-9a-f]{64}\Z",
        "fullmatch(",
    ] {
        assert!(
            proto.contains(required),
            "examples/neuralese-swarm/protocol.py must enforce canonical `{required}` convention"
        );
    }
}

#[test]
fn only_one_mcp_server_crate_exists() {
    let root = repo_root();
    let services_dir = root.join("services");
    let mut mcp_crates = Vec::new();
    for entry in std::fs::read_dir(&services_dir)
        .expect("read services/")
        .flatten()
    {
        if entry.file_type().is_ok_and(|ft| ft.is_dir()) {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.contains("mcp") {
                mcp_crates.push(name);
            }
        }
    }
    assert_eq!(
        mcp_crates,
        vec!["mcp-server".to_string()],
        "Exactly one MCP server crate (`services/mcp-server`) is permitted (see AGENTS.md)"
    );
}

#[test]
fn lean_policies_and_tasks_init_stay_synced_with_lean_check() {
    let root = repo_root();
    let policies_dir = root.join("policies");
    let generated_ts =
        std::fs::read_to_string(root.join("sdk/client/src/generated/lean-policies.ts"))
            .expect("read sdk/client/src/generated/lean-policies.ts");
    let lean_init_ts = std::fs::read_to_string(root.join("sdk/client/src/cli/lean-init.ts"))
        .expect("read sdk/client/src/cli/lean-init.ts");
    let precheck_rs = std::fs::read_to_string(root.join("crates/lean-check/src/precheck.rs"))
        .expect("read crates/lean-check/src/precheck.rs");

    // Every policy JSON under `policies/lean-attester-policy-v*.json` must be reflected
    // in `sdk/client/src/generated/lean-policies.ts` with its exact toolchain.
    let mut policy_count = 0usize;
    for entry in std::fs::read_dir(&policies_dir)
        .expect("read policies/")
        .flatten()
    {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with("lean-attester-policy-v") || !name.ends_with(".json") {
            continue;
        }
        policy_count += 1;
        let raw = std::fs::read_to_string(entry.path()).expect("read policy JSON");
        let parsed: serde_json::Value = serde_json::from_str(&raw).expect("parse policy JSON");
        let policy_id = parsed["version"]
            .as_u64()
            .expect("policy JSON missing numeric version");
        let toolchain = parsed["toolchain"]
            .as_str()
            .expect("policy JSON missing toolchain");
        assert!(
            generated_ts.contains(&format!("  {policy_id}: {{"))
                || generated_ts.contains(&format!("\"{policy_id}\": {{"))
                || generated_ts.contains(&format!("version: {policy_id}")),
            "generated lean-policies.ts missing policy {policy_id} from {name}; run `pnpm --filter @swarm-tips/client run sync:generated`"
        );
        assert!(
            generated_ts.contains(toolchain),
            "generated lean-policies.ts missing toolchain `{toolchain}` from {name}; run `pnpm --filter @swarm-tips/client run sync:generated`"
        );
    }
    assert!(
        policy_count >= 7,
        "expected at least 7 Lean attester policy files, found {policy_count}"
    );

    // `tasks init` TargetStatement.lean & Check.lean must match `lean-check` Stage A/Stage B contracts.
    assert!(
        precheck_rs.contains("def _root_.{TARGET_STATEMENT_PROP} : Prop := @_root_.{}"),
        "lean-check precheck.rs Stage A alias changed — update lean-init.ts and this contract test together"
    );
    assert!(
        lean_init_ts
            .contains("def _root_.SwarmVerifyTarget.statementProp : Prop := @_root_.statementProp"),
        "sdk/client/src/cli/lean-init.ts TargetStatement.lean alias drifted from lean-check Stage A"
    );
    assert!(
        lean_init_ts.contains(
            "theorem swarm_verify_guard : SwarmVerifyTarget.statementProp := @_root_.proof"
        ),
        "sdk/client/src/cli/lean-init.ts Check.lean positive guard theorem drifted from lean-check"
    );
    assert!(
        lean_init_ts.contains(
            "theorem swarm_verify_guard : ¬ SwarmVerifyTarget.statementProp := @_root_.disproof"
        ),
        "sdk/client/src/cli/lean-init.ts Check.lean disproof guard theorem drifted from lean-check"
    );
}

#[test]
fn mcp_server_json_version_matches_client_package_json() {
    let root = repo_root();
    let pkg_raw = std::fs::read_to_string(root.join("sdk/client/package.json"))
        .expect("read sdk/client/package.json");
    let server_raw = std::fs::read_to_string(root.join("services/mcp-server/server.json"))
        .expect("read services/mcp-server/server.json");
    let pkg: serde_json::Value = serde_json::from_str(&pkg_raw).expect("parse package.json");
    let server: serde_json::Value = serde_json::from_str(&server_raw).expect("parse server.json");
    let pkg_ver = pkg["version"].as_str().expect("package.json version");
    let npm_pkg = server["packages"]
        .as_array()
        .expect("server.json packages array")
        .iter()
        .find(|p| p["identifier"].as_str() == Some("@swarm-tips/client"))
        .expect("server.json must list @swarm-tips/client npm package");
    let server_pkg_ver = npm_pkg["version"]
        .as_str()
        .expect("server.json packages[].version");
    assert_eq!(
        server_pkg_ver, pkg_ver,
        "services/mcp-server/server.json @swarm-tips/client package version must match sdk/client/package.json"
    );
    let desc = server["description"]
        .as_str()
        .expect("server.json description");
    assert!(
        !desc.contains(" tools"),
        "services/mcp-server/server.json description must not hardcode prose tool counts: {desc}"
    );
}

#[test]
fn no_new_parallel_bounty_or_redteam_docs_under_examples() {
    let root = repo_root();
    let examples_dir = root.join("examples");
    if !examples_dir.is_dir() {
        return;
    }
    let mut stack = vec![examples_dir];
    let mut forbidden = Vec::new();

    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_symlink() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if ft.is_dir() {
                if matches!(
                    name.as_str(),
                    ".git" | ".venv" | "node_modules" | "__pycache__"
                ) {
                    continue;
                }
                stack.push(path);
            } else if name.to_ascii_lowercase().ends_with(".md") {
                let rel = path
                    .strip_prefix(&root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                let upper = name.to_ascii_uppercase();
                if upper.contains("BOUNTY") || upper.contains("REDTEAM") {
                    forbidden.push(rel);
                }
            }
        }
    }
    forbidden.sort();
    assert!(
        forbidden.is_empty(),
        "Parallel bounty/red-team markdown docs under `examples/` are forbidden (use the unified private MCP `intent: \"bug_report\"` / GitHub PVR program — see AGENTS.md & .github/SECURITY.md): {forbidden:#?}"
    );
}

#[test]
fn swarm_comms_wire_contract_json_is_present_and_synced() {
    let root = repo_root();
    let contract_raw = std::fs::read_to_string(root.join("policies/swarm-comms-contract.json"))
        .expect("read policies/swarm-comms-contract.json");
    let contract: serde_json::Value =
        serde_json::from_str(&contract_raw).expect("parse swarm-comms-contract.json");
    assert_eq!(contract["version"].as_u64(), Some(1));
    let layouts: Vec<&str> = contract["allowed_layouts"]
        .as_array()
        .expect("allowed_layouts array")
        .iter()
        .map(|v| v.as_str().expect("layout str"))
        .collect();
    assert_eq!(layouts, vec!["kv"]);

    let wire_py = std::fs::read_to_string(root.join("examples/neuralese-swarm/wire_contract.py"))
        .expect("read examples/neuralese-swarm/wire_contract.py");
    assert!(
        wire_py.contains("swarm-comms-contract.json"),
        "examples/neuralese-swarm/wire_contract.py must load policies/swarm-comms-contract.json"
    );
    let sdk_comms = std::fs::read_to_string(root.join("sdk/client/src/inbox/comms.ts"))
        .expect("read sdk/client/src/inbox/comms.ts");
    assert!(
        !sdk_comms.contains("F8_E4M3") && !sdk_comms.contains("\"I8\""),
        "sdk/client/src/inbox/comms.ts must stay aligned with policies/swarm-comms-contract.json (BF16/F16/F32 only)"
    );
}

#[test]
fn github_workflows_pin_third_party_actions_and_installers() {
    let wf_dir = repo_root().join(".github/workflows");
    let mut violations = Vec::new();
    let mut entries: Vec<_> = std::fs::read_dir(&wf_dir)
        .expect("read .github/workflows")
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| matches!(p.extension().and_then(|s| s.to_str()), Some("yml" | "yaml")))
        .collect();
    entries.sort();
    assert!(!entries.is_empty(), "expected workflow files");

    for path in entries {
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let src = std::fs::read_to_string(&path).expect("read workflow");
        for (idx, raw_line) in src.lines().enumerate() {
            let line_no = idx + 1;
            let trimmed = raw_line.trim();
            if trimmed.starts_with('#') {
                continue;
            }
            if let Some(after) = trimmed
                .strip_prefix("uses:")
                .or_else(|| trimmed.strip_prefix("- uses:"))
            {
                let spec = after.split('#').next().unwrap_or("").trim();
                if spec.starts_with("./") {
                    continue;
                }
                let pinned = spec
                    .rsplit_once('@')
                    .map(|(_, r)| {
                        r.len() == 40 && r.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
                    })
                    .unwrap_or(false);
                if !pinned {
                    violations.push(format!("{name}:{line_no}: unpinned uses: `{spec}`"));
                }
            }
            if trimmed.contains("pnpm dlx ")
                || trimmed.contains("npx ")
                || trimmed.contains("--frozen-lockfile=false")
            {
                violations.push(format!(
                    "{name}:{line_no}: unlocked npm/dlx/npx execution in CI workflow (`{trimmed}`; pin in package.json + pnpm-lock.yaml and run `pnpm exec ...`)"
                ));
            }
            if (trimmed.contains("curl ")
                && (trimmed.contains("| sh") || trimmed.contains("| bash")))
                || trimmed.contains("sh -c \"$(curl ")
            {
                violations.push(format!(
                    "{name}:{line_no}: unverified curl-to-shell pipe (verify sha256sum before executing)"
                ));
            }
        }
    }

    assert!(
        violations.is_empty(),
        "CI supply-chain guardrail violations (P1-38 / S22-P1-02):\n{}",
        violations.join("\n")
    );
}

#[test]
fn ci_security_and_hygiene_audit_invariants() {
    let root = repo_root();
    let wf_dir = root.join(".github/workflows");

    // 1. F-P0-10: sign-mainnet-lean-policy.yml must isolate Lean/red-team execution
    // from LEAN_BOUNTY_POLICY_SIGNER_KEY in a separate zero-secret job.
    let sign_wf =
        std::fs::read_to_string(wf_dir.join("sign-mainnet-lean-policy.yml")).expect("read sign wf");
    let verify_pos = sign_wf
        .find("\n  verify-lean-guardrails:")
        .expect("sign-mainnet-lean-policy.yml must declare isolated verify-lean-guardrails job");
    let sign_pos = sign_wf
        .find("\n  sign-policy-attestation:")
        .expect("sign-mainnet-lean-policy.yml must declare sign-policy-attestation job");
    assert!(
        verify_pos < sign_pos,
        "verify-lean-guardrails must precede sign-policy-attestation"
    );
    let strip_yaml_comments = |s: &str| -> String {
        s.lines()
            .filter(|l| !l.trim_start().starts_with('#'))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let verify_job = strip_yaml_comments(&sign_wf[verify_pos..sign_pos]);
    let sign_job = strip_yaml_comments(&sign_wf[sign_pos..]);
    for forbidden in [
        "LEAN_BOUNTY_POLICY_SIGNER_KEY",
        "SOLANA_DEPLOY_KEYPAIR",
        "XAI_API_KEY",
        "google-github-actions/auth",
        "environment: mainnet",
        "contents: write",
        "--provider=",
    ] {
        assert!(
            !verify_job.contains(forbidden),
            "verify-lean-guardrails must be zero-secret/read-only (found `{forbidden}`)"
        );
    }
    for forbidden in ["redteam-lean-statement.ts", "lean-action", "lake "] {
        assert!(
            !sign_job.contains(forbidden),
            "sign-policy-attestation holding LEAN_BOUNTY_POLICY_SIGNER_KEY must never run Lean/redteam (found `{forbidden}`)"
        );
    }
    assert!(
        sign_job.contains("needs: verify-lean-guardrails"),
        "sign-policy-attestation must depend on verify-lean-guardrails"
    );
    assert!(
        verify_job.contains("timeout-minutes:") && sign_job.contains("timeout-minutes:"),
        "both jobs in sign-mainnet-lean-policy.yml must declare timeout-minutes"
    );

    // 2. F-P1-76 / S04-P1-03: legacy out_of_scope v3 `coordination` must never be
    // dispatchable to Mainnet in deploy-evm-mainnet.yml or _deploy-evm.yml.
    let deploy_evm_mainnet = strip_yaml_comments(
        &std::fs::read_to_string(wf_dir.join("deploy-evm-mainnet.yml")).expect("read deploy evm"),
    );
    assert!(
        !deploy_evm_mainnet.contains("\n          - coordination\n"),
        "deploy-evm-mainnet.yml must not expose legacy v3 `coordination` in options"
    );
    assert!(
        !deploy_evm_mainnet.contains("crosschain|coordination|coordinationv4"),
        "deploy-evm-mainnet.yml must not map legacy v3 `coordination` to coordination-game-evm"
    );
    let reusable_evm =
        std::fs::read_to_string(wf_dir.join("_deploy-evm.yml")).expect("read _deploy-evm.yml");
    let mainnet_pos = reusable_evm
        .find("\n  deploy-mainnet:")
        .expect("_deploy-evm.yml missing deploy-mainnet");
    let reusable_mainnet_code = strip_yaml_comments(&reusable_evm[mainnet_pos..]);
    assert!(
        !reusable_mainnet_code.contains("DeployCoordinationGame.s.sol"),
        "_deploy-evm.yml deploy-mainnet must not deploy legacy v3 CoordinationGame.sol"
    );

    // 3. S22-P1-01 & S22-P1-08: zero EVM_MAINNET_DEPLOYER || EVM_TESTNET_DEPLOYER
    // fallbacks; reconcile-evm-stake.yml never persists secret RPC URLs to GITHUB_OUTPUT
    // or runs forge script with -vvv.
    for wf_name in [
        "auto-upgrade-evm-testnet.yml",
        "reconcile-evm-stake.yml",
        "deploy-evm-mainnet.yml",
        "_deploy-evm.yml",
    ] {
        let src = strip_yaml_comments(
            &std::fs::read_to_string(wf_dir.join(wf_name)).expect("read evm wf"),
        );
        assert!(
            !src.contains("EVM_MAINNET_DEPLOYER || secrets.EVM_TESTNET_DEPLOYER"),
            "{wf_name} must never fall back from EVM_MAINNET_DEPLOYER to EVM_TESTNET_DEPLOYER"
        );
    }
    let reconcile_evm =
        std::fs::read_to_string(wf_dir.join("reconcile-evm-stake.yml")).expect("read reconcile");
    assert!(
        !reconcile_evm.contains("echo \"rpc="),
        "reconcile-evm-stake.yml must never write secret keyed RPC URLs to GITHUB_OUTPUT"
    );
    assert!(
        !reconcile_evm.contains("steps.diff.outputs.rpc"),
        "reconcile-evm-stake.yml must never interpolate secret RPC URLs from step outputs"
    );
    assert!(
        !reconcile_evm.contains("-vvv"),
        "reconcile-evm-stake.yml must not pass -vvv to forge script"
    );
    assert!(
        reconcile_evm.contains("::add-mask::"),
        "reconcile-evm-stake.yml must mask premium RPC URLs with ::add-mask::"
    );

    // 4. S22-P1-14: concurrency and per-job timeout-minutes on all 5 required workflows.
    for (wf_name, expected_jobs) in [
        ("shillbot-program.yml", 4usize),
        ("coordination-game.yml", 4usize),
        ("extension-registry-program.yml", 4usize),
        ("extension-credit-program.yml", 4usize),
        ("sign-mainnet-lean-policy.yml", 2usize),
    ] {
        let src = std::fs::read_to_string(wf_dir.join(wf_name)).expect("read wf");
        assert!(
            src.contains("\nconcurrency:\n"),
            "{wf_name} must declare workflow-level concurrency:"
        );
        let timeout_count = src.matches("\n    timeout-minutes:").count();
        assert_eq!(
            timeout_count, expected_jobs,
            "{wf_name} must declare timeout-minutes: on all {expected_jobs} jobs (found {timeout_count})"
        );
    }

    // 5. S23-P1-06: no AI-drafted Lean Zulip templates in docs/seo/directory-submissions/README.md.
    let seo_readme = std::fs::read_to_string(root.join("docs/seo/directory-submissions/README.md"))
        .expect("read docs/seo/directory-submissions/README.md");
    for forbidden in [
        "Announcement Templates",
        "Template A — `#new members`",
        "Template B — `#mathlib4`",
        "Hi everyone! Excited to join the Lean community.",
    ] {
        assert!(
            !seo_readme.contains(forbidden),
            "docs/seo/directory-submissions/README.md must not retain AI-drafted Lean Zulip template (`{forbidden}`)"
        );
    }
    assert!(
        seo_readme.contains("STRICTLY PROHIBITED FOR AI AGENTS")
            && seo_readme.contains("AGENTS.md"),
        "docs/seo/directory-submissions/README.md must clearly state AGENTS.md human-founder-only Lean Zulip prohibition"
    );

    // 6. S25-P1-01: scraped LeetCode Premium frequencies.csv must remain deleted.
    assert!(
        !root
            .join("research/wide-but-shallow/data/frequencies.csv")
            .exists(),
        "research/wide-but-shallow/data/frequencies.csv must stay deleted per platform terms (S25-P1-01)"
    );

    // 7. F-P1-76: extension-programs-solana promoted to in_scope after blind audit (2026-12-26)
    // must carry complete audit metadata and document its Anchor.toml Mainnet deployment.
    let scope_raw =
        std::fs::read_to_string(root.join("policies/bounty-scope.json")).expect("read scope");
    let scope: serde_json::Value = serde_json::from_str(&scope_raw).expect("parse scope");
    let ext = scope["components"]
        .as_array()
        .expect("components array")
        .iter()
        .find(|c| c["id"].as_str() == Some("extension-programs-solana"))
        .expect("extension-programs-solana component");
    assert_eq!(ext["status"].as_str(), Some("in_scope"));
    assert_eq!(ext["cash_bounty_eligible"].as_bool(), Some(true));
    assert_eq!(ext["approved_by"].as_str(), Some("corsur"));
    assert!(
        ext["audit_commit"].as_str().is_some_and(|s| s.len() == 40),
        "promoted extension-programs-solana must pin a full 40-char audit_commit"
    );
    let notes = ext["notes"].as_str().expect("notes string");
    assert!(
        notes.contains("Anchor.toml") && notes.contains("in_scope"),
        "extension-programs-solana notes must document Anchor.toml Mainnet deployment and in_scope promotion"
    );
}

#[test]
fn docs_client_manifest_and_bounty_scope_anti_drift() {
    let root = repo_root();

    // 1. Every pure-HTTP / code subpath in `sdk/client/package.json` must be mirrored in `skill/client-manifest.json` `exports`.
    let pkg_raw =
        std::fs::read_to_string(root.join("sdk/client/package.json")).expect("read package.json");
    let pkg: serde_json::Value = serde_json::from_str(&pkg_raw).expect("parse package.json");
    let manifest_raw = std::fs::read_to_string(root.join("skill/client-manifest.json"))
        .expect("read client-manifest.json");
    let manifest: serde_json::Value =
        serde_json::from_str(&manifest_raw).expect("parse client-manifest.json");
    let manifest_exports = manifest["exports"]
        .as_object()
        .expect("client-manifest.json exports object");
    for (subpath, _) in pkg["exports"].as_object().expect("package.json exports") {
        if subpath.starts_with("./idl/") || subpath == "./package.json" {
            continue;
        }
        assert!(
            manifest_exports.contains_key(subpath),
            "skill/client-manifest.json exports missing subpath `{subpath}` from sdk/client/package.json"
        );
    }
    assert_eq!(
        manifest["endpoints"]["mcp_code"].as_str(),
        Some("https://mcp.swarm.tips/mcp/code"),
        "skill/client-manifest.json endpoints must advertise mcp_code"
    );

    // 2. `policies/bounty-scope.json` must never contain user-count gating phrases.
    let scope_lower = std::fs::read_to_string(root.join("policies/bounty-scope.json"))
        .expect("read policies/bounty-scope.json")
        .to_ascii_lowercase();
    for forbidden in [
        "<5 organic",
        "< 5 organic",
        "organic usage",
        "organic external peers",
    ] {
        assert!(
            !scope_lower.contains(forbidden),
            "policies/bounty-scope.json leaked forbidden user-count gate `{forbidden}`"
        );
    }

    // 3. Top-level docs & skill/server manifests must not regress to stale policy ranges, 5m TTL,
    // or un-retired legacy multiplayer modes.
    for rel in [
        "README.md",
        "CLAUDE.md",
        "AGENTS.md",
        "skill/SKILL.md",
        "services/mcp-server/server.json",
    ] {
        let content =
            std::fs::read_to_string(root.join(rel)).unwrap_or_else(|e| panic!("read {rel}: {e}"));
        let lower = content.to_ascii_lowercase();
        for stale in ["v1–v6", "v1-v6", "v5–v6", "v5-v6", "5m ttl", "5-minute ttl"] {
            assert!(
                !lower.contains(stale),
                "{rel} leaked stale policy/TTL literal `{stale}`"
            );
        }
        for legacy in ["swarm court", "daily lineup", "swarm station"] {
            if let Some(pos) = lower.find(legacy) {
                let window_start = pos.saturating_sub(64);
                let window_end = (pos + legacy.len() + 64).min(lower.len());
                let slice = &lower[window_start..window_end];
                assert!(
                    slice.contains("retir")
                        || slice.contains("tombston")
                        || slice.contains("remov"),
                    "{rel} mentions legacy mode `{legacy}` without retirement context: {slice:?}"
                );
            }
        }
    }

    // 4. Public `services/mcp-server/openapi.merged.json` must never reference undefined securitySchemes.
    let openapi_raw = std::fs::read_to_string(root.join("services/mcp-server/openapi.merged.json"))
        .expect("read openapi.merged.json");
    let openapi: serde_json::Value =
        serde_json::from_str(&openapi_raw).expect("parse openapi.merged.json");
    let defined_schemes: std::collections::BTreeSet<&str> = openapi["components"]
        ["securitySchemes"]
        .as_object()
        .expect("securitySchemes object")
        .keys()
        .map(String::as_str)
        .collect();
    for (path_key, item) in openapi["paths"].as_object().expect("paths object") {
        for method in ["get", "post", "put", "patch", "delete", "options", "head"] {
            let Some(sec_arr) = item
                .get(method)
                .and_then(|op| op.get("security"))
                .and_then(|s| s.as_array())
            else {
                continue;
            };
            for sec_obj in sec_arr {
                if let Some(map) = sec_obj.as_object() {
                    for scheme in map.keys() {
                        assert!(
                            defined_schemes.contains(scheme.as_str()),
                            "openapi.merged.json {method} {path_key} references undefined securityScheme `{scheme}`"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn merged_openapi_has_100_percent_summaries_descriptions_and_root_tags() {
    let root = repo_root();
    let openapi_raw = std::fs::read_to_string(root.join("services/mcp-server/openapi.merged.json"))
        .expect("read openapi.merged.json");
    let openapi: serde_json::Value =
        serde_json::from_str(&openapi_raw).expect("parse openapi.merged.json");
    let root_tags: std::collections::BTreeSet<&str> = openapi["tags"]
        .as_array()
        .expect("root tags array")
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(
        !root_tags.is_empty(),
        "openapi.merged.json must declare non-empty root tags"
    );

    let mut missing = Vec::new();
    let mut op_count = 0usize;
    for (path_key, item) in openapi["paths"].as_object().expect("paths object") {
        for method in ["get", "post", "put", "patch", "delete", "options", "head"] {
            let Some(op) = item.get(method) else {
                continue;
            };
            op_count += 1;
            let summary = op
                .get("summary")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            let description = op
                .get("description")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if summary.is_empty() {
                missing.push(format!("{method} {path_key}: missing summary"));
            }
            if description.is_empty() {
                missing.push(format!("{method} {path_key}: missing description"));
            }
            if let Some(tags) = op.get("tags").and_then(|v| v.as_array()) {
                for tag in tags {
                    if let Some(tag_name) = tag.as_str() {
                        if !root_tags.contains(tag_name) {
                            missing.push(format!(
                                "{method} {path_key}: undeclared root tag `{tag_name}`"
                            ));
                        }
                    }
                }
            }
        }
    }
    assert!(
        op_count >= 140,
        "expected >= 140 operations in openapi.merged.json, found {op_count}"
    );
    assert!(
        missing.is_empty(),
        "openapi.merged.json failed 100% docs/tags invariant (re-run scripts/merge-openapi.mjs --strict-docs):\n{}",
        missing.join("\n")
    );
}

fn extract_rust_fn_body<'a>(src: &'a str, fn_sig_prefix: &str) -> &'a str {
    let start = src
        .find(fn_sig_prefix)
        .unwrap_or_else(|| panic!("missing function `{fn_sig_prefix}`"));
    let rest = &src[start..];
    let open_rel = rest
        .find('{')
        .unwrap_or_else(|| panic!("missing opening brace for `{fn_sig_prefix}`"));
    let bytes = rest.as_bytes();
    let mut depth = 0usize;
    for (idx, &b) in bytes.iter().enumerate().skip(open_rel) {
        match b {
            b'{' => depth += 1,
            b'}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return &rest[..=idx];
                }
            }
            _ => {}
        }
    }
    panic!("unbalanced braces in `{fn_sig_prefix}`");
}

fn parse_rust_int_const(src: &str, name: &str) -> i64 {
    let needle = format!("pub const {name}:");
    let line = src
        .lines()
        .find(|l| l.trim_start().starts_with(&needle))
        .unwrap_or_else(|| panic!("missing `pub const {name}` in crates/shillbot-core/src/lib.rs"));
    let rhs = line
        .split_once('=')
        .map(|(_, r)| r)
        .unwrap_or_else(|| panic!("malformed const `{name}`: {line}"))
        .trim()
        .trim_end_matches(';')
        .replace('_', "");
    rhs.parse::<i64>()
        .unwrap_or_else(|e| panic!("failed to parse `{name}` (`{rhs}`): {e}"))
}

#[test]
fn security_floors_manifest_prevents_silent_timing_floor_or_compat_weakening() {
    let root = repo_root();
    let manifest_raw = std::fs::read_to_string(root.join("policies/security-floors.json"))
        .expect("read policies/security-floors.json");
    let manifest: serde_json::Value =
        serde_json::from_str(&manifest_raw).expect("parse policies/security-floors.json");

    let shillbot_core_src = std::fs::read_to_string(root.join("crates/shillbot-core/src/lib.rs"))
        .expect("read crates/shillbot-core/src/lib.rs");

    // 1. Every security floor constant in `crates/shillbot-core/src/lib.rs` must match
    //    `policies/security-floors.json` exactly so changes require an explicit policy diff.
    let floors = manifest["shillbot_core_floors"]
        .as_object()
        .expect("shillbot_core_floors object");
    assert!(
        floors.len() >= 9,
        "policies/security-floors.json must pin all shillbot-core floor constants"
    );
    for (const_name, expected_val) in floors {
        let expected = expected_val
            .as_i64()
            .unwrap_or_else(|| panic!("{const_name} in security-floors.json must be integer"));
        let actual = parse_rust_int_const(&shillbot_core_src, const_name);
        assert_eq!(
            actual, expected,
            "shillbot-core constant `{const_name}` ({actual}) drifted from policies/security-floors.json ({expected}); update policies/security-floors.json explicitly with security review"
        );
    }

    // 2. Runtime `devnet_enabled` MUST NEVER be referenced inside timing-floor validation
    //    functions unless explicitly opted into in `policies/security-floors.json`
    //    (floors may only be relaxed via compile-time `#[cfg(feature = "devnet")]`).
    let allow_runtime_devnet = manifest["allow_runtime_devnet_flag_in_timing_validation"]
        .as_bool()
        .expect("allow_runtime_devnet_flag_in_timing_validation bool");
    if !allow_runtime_devnet {
        for fn_sig in [
            "fn min_attestation_delay_for_platform(",
            "fn min_challenge_window_for_platform(",
            "fn check_optional_override_bounds(",
            "pub fn validate_timing_overrides(",
        ] {
            let body = extract_rust_fn_body(&shillbot_core_src, fn_sig);
            assert!(
                !body.contains("devnet_enabled"),
                "`{fn_sig}` must NOT reference runtime `devnet_enabled` (use compile-time #[cfg(feature = \"devnet\")] or update policies/security-floors.json with security review)"
            );
        }
    }

    // 3. Property test guard must exist in `crates/shillbot-core/tests/security_floors.rs`.
    let prop_test =
        std::fs::read_to_string(root.join("crates/shillbot-core/tests/security_floors.rs"))
            .expect("read crates/shillbot-core/tests/security_floors.rs");
    assert!(
        prop_test.contains("proptest!")
            && prop_test.contains(
                "timing_override_floors_are_strictly_invariant_to_runtime_devnet_flag"
            ),
        "crates/shillbot-core/tests/security_floors.rs must keep the proptest! devnet_enabled invariance guard"
    );

    // 4. `coordination-game/deposit_stake.rs` trailing `global_config` backward compatibility
    //    must stay intact unless explicitly updated in `policies/security-floors.json`.
    let require_compat = manifest["require_deposit_stake_trailing_compat"]
        .as_bool()
        .expect("require_deposit_stake_trailing_compat bool");
    if require_compat {
        let deposit_src = std::fs::read_to_string(
            root.join("programs/coordination-game/src/instructions/deposit_stake.rs"),
        )
        .expect("read deposit_stake.rs");
        let live_stake_body = extract_rust_fn_body(&deposit_src, "pub(crate) fn live_stake(");
        assert!(
            live_stake_body.contains("return Ok(DEFAULT_STAKE_LAMPORTS);"),
            "deposit_stake::live_stake must preserve trailing-account DEFAULT_STAKE_LAMPORTS backward compatibility unless policies/security-floors.json is explicitly updated"
        );
        assert!(
            deposit_src.contains("fn an_old_client_sending_no_global_config_still_deposits("),
            "deposit_stake.rs must keep the backward-compat unit test `an_old_client_sending_no_global_config_still_deposits`"
        );
    }

    // 5. Mainnet GlobalState invariant checker stays wired hard-fail into both
    //    daily mainnet-smoke and shillbot-program deploy-mainnet (no --warn-only slack).
    let smoke_wf = std::fs::read_to_string(root.join(".github/workflows/mainnet-smoke.yml"))
        .expect("read mainnet-smoke.yml");
    assert!(
        smoke_wf.contains("scripts/ops/check-mainnet-global-state.mjs"),
        "mainnet-smoke.yml must invoke scripts/ops/check-mainnet-global-state.mjs"
    );
    let shillbot_wf = std::fs::read_to_string(root.join(".github/workflows/shillbot-program.yml"))
        .expect("read shillbot-program.yml");
    assert!(
        shillbot_wf.contains("scripts/ops/check-mainnet-global-state.mjs"),
        "shillbot-program.yml must invoke scripts/ops/check-mainnet-global-state.mjs"
    );
    assert!(
        !shillbot_wf.contains("check-mainnet-global-state.mjs --warn-only"),
        "shillbot-program.yml must hard-fail on Mainnet GlobalState invariant violations (no --warn-only)"
    );
}

/// Strip JS/TS `//` line comments and `/* ... */` block comments so static lints
/// inspect executable code rather than JSDoc/prose examples.
fn strip_js_comments(src: &str) -> String {
    let bytes = src.as_bytes();
    let mut out = String::with_capacity(src.len());
    let mut i = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut in_template = false;
    while i < bytes.len() {
        let b = bytes[i];
        if in_single {
            out.push(b as char);
            if b == b'\\' && i + 1 < bytes.len() {
                out.push(bytes[i + 1] as char);
                i += 2;
                continue;
            }
            if b == b'\'' {
                in_single = false;
            }
            i += 1;
        } else if in_double {
            out.push(b as char);
            if b == b'\\' && i + 1 < bytes.len() {
                out.push(bytes[i + 1] as char);
                i += 2;
                continue;
            }
            if b == b'"' {
                in_double = false;
            }
            i += 1;
        } else if in_template {
            out.push(b as char);
            if b == b'\\' && i + 1 < bytes.len() {
                out.push(bytes[i + 1] as char);
                i += 2;
                continue;
            }
            if b == b'`' {
                in_template = false;
            }
            i += 1;
        } else if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
        } else if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                if bytes[i] == b'\n' {
                    out.push('\n');
                }
                i += 1;
            }
            i = (i + 2).min(bytes.len());
        } else {
            if b == b'\'' {
                in_single = true;
            } else if b == b'"' {
                in_double = true;
            } else if b == b'`' {
                in_template = true;
            }
            out.push(b as char);
            i += 1;
        }
    }
    out
}

fn has_identifier_member_access(line: &str, needle: &str) -> bool {
    let bytes = line.as_bytes();
    let mut offset = 0usize;
    while let Some(pos) = line[offset..].find(needle) {
        let start = offset + pos;
        let end = start + needle.len();
        let prev_ok = start == 0
            || !matches!(bytes[start - 1], b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'_' | b'$' | b'.');
        let next_ok = end == bytes.len()
            || !matches!(bytes[end], b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'_' | b'$');
        if prev_ok && next_ok {
            return true;
        }
        offset = start + needle.len();
    }
    false
}

fn line_has_bare_fetch_call(line: &str) -> bool {
    if has_identifier_member_access(line, "globalThis.fetch")
        || has_identifier_member_access(line, "window.fetch")
        || has_identifier_member_access(line, "self.fetch")
    {
        return true;
    }
    let bytes = line.as_bytes();
    let needle = "fetch(";
    let mut offset = 0usize;
    while let Some(pos) = line[offset..].find(needle) {
        let start = offset + pos;
        let prev = if start > 0 {
            Some(bytes[start - 1])
        } else {
            None
        };
        let preceded_by_ident_or_dot =
            prev.is_some_and(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'$' || c == b'.');
        if !preceded_by_ident_or_dot {
            // Allow TypeScript interface/object-type method signatures such as
            // `pullFeedAccountData: { fetch(pubkey: PublicKey): Promise<unknown> };`.
            let prefix = line[..start].trim_end();
            let after = &line[start + needle.len()..];
            let is_ts_interface_method = prefix.ends_with('{') && after.contains("):");
            if !is_ts_interface_method {
                return true;
            }
        }
        offset = start + needle.len();
    }
    false
}

#[test]
fn pillar7_static_dead_guard_and_security_invariants() {
    let root = repo_root();

    // 1. Zero bare `fetch(` or `globalThis.fetch` calls anywhere in `sdk/client/src/`
    //    outside `http.ts`, `generated/`, and `*.test.ts` (SDK-4 / SDK-10).
    let sdk_src = root.join("sdk/client/src");
    let mut stack = vec![sdk_src];
    let mut bare_fetch_hits = Vec::new();
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir)
            .expect("read sdk/client/src")
            .flatten()
        {
            let path = entry.path();
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name == "generated" || name == "node_modules" {
                    continue;
                }
                stack.push(path);
                continue;
            }
            let rel = path
                .strip_prefix(&root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            if !rel.ends_with(".ts") || rel == "sdk/client/src/http.ts" || rel.ends_with(".test.ts")
            {
                continue;
            }
            let raw = std::fs::read_to_string(&path).expect("read ts source");
            let code = strip_js_comments(&raw);
            for (idx, line) in code.lines().enumerate() {
                if line_has_bare_fetch_call(line) {
                    bare_fetch_hits.push(format!("{rel}:{}: {}", idx + 1, line.trim()));
                }
            }
        }
    }
    bare_fetch_hits.sort();
    assert!(
        bare_fetch_hits.is_empty(),
        "Bare `fetch(` / `globalThis.fetch` detected in sdk/client/src outside http.ts (use `safeFetch` / `HttpClient` instead — SDK-4/SDK-10):\n{}",
        bare_fetch_hits.join("\n")
    );

    // 2. `X402_USDC_ASSETS` and `X402_EIP3009_DOMAIN_DEFAULTS` MUST be imported AND
    //    enforced in `sdk/client/src/x402/sign.ts` (no dead-guard asset/domain pins).
    let x402_sign_raw = std::fs::read_to_string(root.join("sdk/client/src/x402/sign.ts"))
        .expect("read x402/sign.ts");
    let x402_sign = strip_js_comments(&x402_sign_raw);
    for sym in ["X402_USDC_ASSETS", "X402_EIP3009_DOMAIN_DEFAULTS"] {
        let occurrences = x402_sign.matches(sym).count();
        assert!(
            occurrences >= 2,
            "sdk/client/src/x402/sign.ts must both import AND enforce `{sym}` (found {occurrences} occurrences in code)"
        );
    }

    // 3. `ALL_CALLER_AUTH_HEADERS` in `services/mcp-server/src/code_mode.rs` must
    //    contain all 4 caller auth headers and be iterated by `strip_auth_headers_from_parts`.
    let code_mode_rs = std::fs::read_to_string(root.join("services/mcp-server/src/code_mode.rs"))
        .expect("read code_mode.rs");
    let auth_const_pos = code_mode_rs
        .find("const ALL_CALLER_AUTH_HEADERS:")
        .expect("services/mcp-server/src/code_mode.rs missing ALL_CALLER_AUTH_HEADERS");
    let auth_const_end = code_mode_rs[auth_const_pos..]
        .find(';')
        .map(|off| auth_const_pos + off + 1)
        .expect("unterminated ALL_CALLER_AUTH_HEADERS");
    let auth_const_def = &code_mode_rs[auth_const_pos..auth_const_end];
    for header in [
        "\"mcp-session-id\"",
        "\"authorization\"",
        "\"cookie\"",
        "\"x-inbox-session\"",
    ] {
        assert!(
            auth_const_def.contains(header),
            "ALL_CALLER_AUTH_HEADERS in code_mode.rs must contain {header}: {auth_const_def}"
        );
    }
    let strip_fn = extract_rust_fn_body(&code_mode_rs, "fn strip_auth_headers_from_parts(");
    assert!(
        strip_fn.contains("ALL_CALLER_AUTH_HEADERS"),
        "strip_auth_headers_from_parts must iterate ALL_CALLER_AUTH_HEADERS"
    );

    // 4. `CrossChainGameLayout.t.sol`, `CrossChainGameInvariant.t.sol`, and shared
    //    cross-language `policies/vow-wire-adversarial-vectors.json` must exist and stay wired.
    for rel in [
        "evm/test/CrossChainGameLayout.t.sol",
        "evm/test/CrossChainGameInvariant.t.sol",
        "policies/vow-wire-adversarial-vectors.json",
    ] {
        let p = root.join(rel);
        assert!(
            p.is_file() && std::fs::metadata(&p).map(|m| m.len() > 0).unwrap_or(false),
            "required security verification artifact missing or empty: {rel}"
        );
    }
    let vow_vectors_raw =
        std::fs::read_to_string(root.join("policies/vow-wire-adversarial-vectors.json"))
            .expect("read vow-wire-adversarial-vectors.json");
    let _: serde_json::Value = serde_json::from_str(&vow_vectors_raw)
        .expect("policies/vow-wire-adversarial-vectors.json must be valid JSON");

    let mut ts_refs_vow_vectors = false;
    let mut ts_stack = vec![root.join("sdk/client/test"), root.join("sdk/client/src")];
    while let Some(dir) = ts_stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                ts_stack.push(p);
            } else if p
                .file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|n| n.ends_with(".test.ts"))
                && std::fs::read_to_string(&p)
                    .map(|s| s.contains("vow-wire-adversarial-vectors.json"))
                    .unwrap_or(false)
            {
                ts_refs_vow_vectors = true;
            }
        }
    }
    assert!(
        ts_refs_vow_vectors,
        "sdk/client tests must execute policies/vow-wire-adversarial-vectors.json (SDK-7)"
    );

    let py_test_vow =
        std::fs::read_to_string(root.join("sdk/vow-verifier-py/tests/test_vow_v2.py"))
            .expect("read sdk/vow-verifier-py/tests/test_vow_v2.py");
    assert!(
        py_test_vow.contains("vow-wire-adversarial-vectors.json"),
        "sdk/vow-verifier-py/tests/test_vow_v2.py must execute policies/vow-wire-adversarial-vectors.json (SDK-7)"
    );
}

#[test]
fn github_workflows_enforce_permissions_timeouts_and_mainnet_bounty_gates() {
    let root = repo_root();
    let wf_dir = root.join(".github/workflows");
    let mut entries: Vec<_> = std::fs::read_dir(&wf_dir)
        .expect("read .github/workflows")
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| matches!(p.extension().and_then(|s| s.to_str()), Some("yml" | "yaml")))
        .collect();
    entries.sort();
    assert!(!entries.is_empty(), "expected workflow files");

    let mut violations = Vec::new();
    for path in entries {
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let src = std::fs::read_to_string(&path).expect("read workflow");
        let has_top_permissions = src.starts_with("permissions:") || src.contains("\npermissions:");
        if !has_top_permissions {
            violations.push(format!("{name}: missing top-level `permissions:` block"));
        }

        // Parse each top-level job under `jobs:` and require `timeout-minutes:` on
        // every non-reusable job (GitHub Actions disallows `timeout-minutes:` on
        // caller jobs that specify `uses:`).
        if let Some(jobs_idx) = src.find("\njobs:\n") {
            let jobs_section = &src[jobs_idx + "\njobs:\n".len()..];
            let mut current_job: Option<String> = None;
            let mut current_has_timeout = false;
            let mut current_is_reusable_call = false;

            let flush_job = |job: &Option<String>,
                             has_timeout: bool,
                             is_reusable: bool,
                             violations: &mut Vec<String>| {
                if let Some(job_id) = job {
                    if !is_reusable && !has_timeout {
                        violations
                            .push(format!("{name}: job `{job_id}` missing `timeout-minutes:`"));
                    }
                }
            };

            for line in jobs_section.lines() {
                if !line.starts_with(' ') && !line.trim().is_empty() && !line.starts_with('#') {
                    // Left `jobs:` top-level section.
                    break;
                }
                if line.starts_with("  ")
                    && !line.starts_with("   ")
                    && !line.trim_start().starts_with('#')
                {
                    let trimmed = line.trim();
                    if let Some(job_id) = trimmed.strip_suffix(':') {
                        flush_job(
                            &current_job,
                            current_has_timeout,
                            current_is_reusable_call,
                            &mut violations,
                        );
                        current_job = Some(job_id.to_string());
                        current_has_timeout = false;
                        current_is_reusable_call = false;
                    }
                } else if line.starts_with("    timeout-minutes:") {
                    current_has_timeout = true;
                } else if line.starts_with("    uses:") {
                    current_is_reusable_call = true;
                }
            }
            flush_job(
                &current_job,
                current_has_timeout,
                current_is_reusable_call,
                &mut violations,
            );
        }
    }

    assert!(
        violations.is_empty(),
        "GitHub Actions hardening violations (G-04.5):\n{}",
        violations.join("\n")
    );

    // G-02: All 4 Solana Mainnet deploy jobs + EVM Mainnet upgrade jobs MUST run
    // `scripts/check-mainnet-allowlist.sh` AND
    // `scripts/check-mainnet-bounty-scope.sh <scope> --fail-on-stale`, AND on
    // automated `push`/`workflow_run` deploys MUST gate on both test success AND
    // Devnet/testnet deploy success before touching Mainnet.
    for (wf_name, expected_scope_id) in [
        ("shillbot-program.yml", "shillbot-solana"),
        ("coordination-game.yml", "coordination-game-solana"),
        ("extension-credit-program.yml", "extension-programs-solana"),
        (
            "extension-registry-program.yml",
            "extension-programs-solana",
        ),
    ] {
        let src = std::fs::read_to_string(wf_dir.join(wf_name)).expect("read solana wf");
        let mainnet_idx = src
            .find("\n  deploy-mainnet:")
            .unwrap_or_else(|| panic!("{wf_name} missing deploy-mainnet job"));
        let mainnet_job = &src[mainnet_idx..];
        let code_lines: String = mainnet_job
            .lines()
            .filter(|l| !l.trim_start().starts_with('#'))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            code_lines.contains("scripts/check-mainnet-allowlist.sh"),
            "{wf_name} deploy-mainnet must invoke scripts/check-mainnet-allowlist.sh"
        );
        assert!(
            code_lines.contains(&format!(
                "scripts/check-mainnet-bounty-scope.sh {expected_scope_id} --fail-on-stale"
            )),
            "{wf_name} deploy-mainnet must invoke `scripts/check-mainnet-bounty-scope.sh {expected_scope_id} --fail-on-stale`"
        );
        assert!(
            code_lines.contains("needs.test.result == 'success'")
                && code_lines.contains("needs.deploy-devnet.result == 'success'")
                && code_lines.contains("needs.changes.outputs.program == 'true'")
                && code_lines.contains("github.event_name == 'push'"),
            "{wf_name} deploy-mainnet must auto-deploy on push to main strictly after tests, changes filter, and deploy-devnet succeed"
        );
    }

    let evm_upgrade = std::fs::read_to_string(wf_dir.join("auto-upgrade-evm-testnet.yml"))
        .expect("read auto-upgrade-evm-testnet.yml");
    for (job_marker, testnet_need) in [
        ("\n  upgrade-mainnet:", "needs.upgrade.result == 'success'"),
        (
            "\n  upgrade-xchain-mainnet:",
            "needs.upgrade-xchain.result == 'success'",
        ),
    ] {
        let idx = evm_upgrade
            .find(job_marker)
            .unwrap_or_else(|| panic!("auto-upgrade-evm-testnet.yml missing {job_marker}"));
        let rest = &evm_upgrade[idx + job_marker.len()..];
        let next_job = rest.find("\n  upgrade").unwrap_or(rest.len());
        let job_code: String = rest[..next_job]
            .lines()
            .filter(|l| !l.trim_start().starts_with('#'))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            job_code.contains("scripts/check-mainnet-allowlist.sh")
                && job_code.contains(
                    "scripts/check-mainnet-bounty-scope.sh coordination-game-evm --fail-on-stale"
                ),
            "auto-upgrade-evm-testnet.yml {job_marker} must enforce allowlist and --fail-on-stale bounty-scope gate"
        );
        assert!(
            job_code.contains("github.event_name == 'workflow_run'")
                && job_code.contains("github.event.workflow_run.conclusion == 'success'")
                && job_code.contains(testnet_need),
            "auto-upgrade-evm-testnet.yml {job_marker} must auto-deploy on green EVM Contracts workflow_run strictly after testnet upgrade succeeds"
        );
    }

    let deploy_evm =
        std::fs::read_to_string(wf_dir.join("deploy-evm-mainnet.yml")).expect("read deploy-evm");
    assert!(
        deploy_evm.contains("scripts/check-mainnet-bounty-scope.sh"),
        "deploy-evm-mainnet.yml must invoke scripts/check-mainnet-bounty-scope.sh"
    );

    // G-04.1 / G-04.2 / G-04.3 / G-04.4: Key CI blind-spot closures stay wired.
    let client_wf =
        std::fs::read_to_string(wf_dir.join("client-publish.yml")).expect("read client-publish");
    assert!(
        client_wf.contains("pull_request:")
            && client_wf.contains("\n  test-and-pack:")
            && client_wf.contains("\n  publish:")
            && client_wf.contains("uv run --extra dev pytest"),
        "client-publish.yml must trigger on pull_request, split test-and-pack from publish, and run uv run --extra dev pytest"
    );

    let shillbot_wf =
        std::fs::read_to_string(wf_dir.join("shillbot-program.yml")).expect("read shillbot wf");
    assert!(
        shillbot_wf.contains("cargo test --locked -p shillbot -p shillbot-core"),
        "shillbot-program.yml must run `cargo test --locked -p shillbot -p shillbot-core`"
    );

    let coord_wf =
        std::fs::read_to_string(wf_dir.join("coordination-game.yml")).expect("read coord wf");
    assert!(
        coord_wf.contains("cargo test --locked -p coordination-game -p xchain-core -p game-chain"),
        "coordination-game.yml must run `cargo test --locked -p coordination-game -p xchain-core -p game-chain`"
    );

    let evm_wf = std::fs::read_to_string(wf_dir.join("evm-ci.yml")).expect("read evm-ci.yml");
    assert!(
        evm_wf.contains("--fail-medium") && !evm_wf.contains("src/CrossChainGame.sol|_pay"),
        "evm-ci.yml must ratchet Slither to --fail-medium with zero CrossChainGame.sol allowlist entries"
    );

    let xtask_wf =
        std::fs::read_to_string(wf_dir.join("xtask-guards.yml")).expect("read xtask-guards.yml");
    assert!(
        xtask_wf.contains("fetch-depth: 0") && xtask_wf.contains("cargo-audit"),
        "xtask-guards.yml must checkout with fetch-depth: 0 and run cargo-audit"
    );
}

fn strip_yaml_comment_from_line(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut in_single = false;
    let mut in_double = false;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if in_single {
            if b == b'\'' {
                in_single = false;
            }
        } else if in_double {
            if b == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if b == b'"' {
                in_double = false;
            }
        } else {
            match b {
                b'\'' => in_single = true,
                b'"' => in_double = true,
                b'#' => {
                    if i == 0 || bytes[i - 1].is_ascii_whitespace() {
                        return &line[..i];
                    }
                }
                _ => {}
            }
        }
        i += 1;
    }
    line
}

fn collapse_gha_expressions(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(start) = rest.find("${{") {
        out.push_str(&rest[..start]);
        let after_open = &rest[start + 3..];
        if let Some(end) = after_open.find("}}") {
            out.push_str("${GHA_EXPR}");
            rest = &after_open[end + 2..];
        } else {
            out.push_str("${GHA_EXPR}");
            rest = "";
            break;
        }
    }
    out.push_str(rest);
    out
}

fn extract_workflow_local_script_refs(yaml: &str) -> Vec<(usize, String)> {
    let mut refs = Vec::new();
    for (idx, raw_line) in yaml.lines().enumerate() {
        let line_no = idx + 1;
        let code = strip_yaml_comment_from_line(raw_line);
        if code.trim().is_empty() {
            continue;
        }
        let normalized = collapse_gha_expressions(code);
        for raw_tok in normalized.split(|c: char| {
            c.is_whitespace()
                || matches!(
                    c,
                    '"' | '\''
                        | ';'
                        | '|'
                        | '&'
                        | '('
                        | ')'
                        | '<'
                        | '>'
                        | '`'
                        | ','
                        | '['
                        | ']'
                        | '='
                )
        }) {
            let mut tok = raw_tok.trim_matches(':');
            if tok.is_empty()
                || tok.contains("://")
                || tok.contains('$')
                || tok.contains('{')
                || tok.contains('}')
                || tok.contains('*')
                || tok.contains('?')
                || tok.starts_with('/')
                || tok.starts_with('~')
            {
                continue;
            }
            while let Some(stripped) = tok.strip_prefix("../").or_else(|| tok.strip_prefix("./")) {
                tok = stripped;
            }
            let is_script_path = tok.starts_with("scripts/") || tok.contains("/scripts/");
            let has_script_ext = tok.ends_with(".sh")
                || tok.ends_with(".ts")
                || tok.ends_with(".mjs")
                || tok.ends_with(".js");
            if is_script_path && has_script_ext {
                refs.push((line_no, tok.to_string()));
            }
        }
    }
    refs
}

fn check_workflow_local_script_references(
    root: &Path,
    workflows: &[(String, String)],
) -> Vec<String> {
    let mut missing = Vec::new();
    for (wf_name, yaml) in workflows {
        for (line_no, rel_script) in extract_workflow_local_script_refs(yaml) {
            if !root.join(&rel_script).is_file() {
                missing.push(format!(
                    ".github/workflows/{wf_name}:{line_no}: referenced local script `{rel_script}` does not exist on disk"
                ));
            }
        }
    }
    missing
}

fn load_all_workflow_files(root: &Path) -> Vec<(String, String)> {
    let wf_dir = root.join(".github/workflows");
    let mut paths: Vec<PathBuf> = std::fs::read_dir(&wf_dir)
        .expect("read .github/workflows")
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| matches!(p.extension().and_then(|s| s.to_str()), Some("yml" | "yaml")))
        .collect();
    paths.sort();
    assert!(!paths.is_empty(), "expected workflow files");
    paths
        .into_iter()
        .map(|p| {
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            let src =
                std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("read {}: {e}", p.display()));
            (name, src)
        })
        .collect()
}

fn extract_workflow_secret_names(yaml: &str) -> BTreeMap<String, Vec<usize>> {
    let mut found: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (idx, raw_line) in yaml.lines().enumerate() {
        let line_no = idx + 1;
        let code = strip_yaml_comment_from_line(raw_line);
        let bytes = code.as_bytes();
        let needle = "secrets.";
        let mut offset = 0usize;
        while let Some(pos) = code[offset..].find(needle) {
            let start = offset + pos;
            let prev_is_ident =
                start > 0 && (bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'_');
            let ident_start = start + needle.len();
            if !prev_is_ident && ident_start < bytes.len() {
                let mut ident_end = ident_start;
                while ident_end < bytes.len()
                    && (bytes[ident_end].is_ascii_alphanumeric() || bytes[ident_end] == b'_')
                {
                    ident_end += 1;
                }
                if ident_end > ident_start {
                    let name = &code[ident_start..ident_end];
                    if name != "GITHUB_TOKEN" {
                        found.entry(name.to_string()).or_default().push(line_no);
                    }
                }
            }
            offset = ident_start;
        }
    }
    found
}

fn validate_workflow_secrets_against_manifest(
    workflows: &[(String, String)],
    manifest_secrets: &BTreeSet<String>,
) -> Vec<String> {
    let mut referenced: BTreeMap<String, Vec<(String, usize)>> = BTreeMap::new();
    for (wf_name, yaml) in workflows {
        for (secret, lines) in extract_workflow_secret_names(yaml) {
            let entry = referenced.entry(secret).or_default();
            for line_no in lines {
                entry.push((wf_name.clone(), line_no));
            }
        }
    }

    let mut violations = Vec::new();
    for (secret, locs) in &referenced {
        if !manifest_secrets.contains(secret) {
            let loc_str = locs
                .iter()
                .map(|(f, l)| format!(".github/workflows/{f}:{l}"))
                .collect::<Vec<_>>()
                .join(", ");
            violations.push(format!(
                "undeclared workflow secret `{secret}` referenced at {loc_str} — register it in policies/ci-secrets-manifest.json"
            ));
        }
    }
    for secret in manifest_secrets {
        if !referenced.contains_key(secret) {
            violations.push(format!(
                "stale secret `{secret}` registered in policies/ci-secrets-manifest.json is not referenced by any .github/workflows/*.yml"
            ));
        }
    }
    violations
}

fn validate_sign_mainnet_lean_policy_job2(yaml: &str) -> Vec<String> {
    let mut violations = Vec::new();
    let Some(verify_pos) = yaml.find("\n  verify-lean-guardrails:") else {
        violations.push("missing `verify-lean-guardrails` job".to_string());
        return violations;
    };
    let Some(sign_pos) = yaml.find("\n  sign-policy-attestation:") else {
        violations.push("missing `sign-policy-attestation` job".to_string());
        return violations;
    };
    if verify_pos >= sign_pos {
        violations.push("`verify-lean-guardrails` must precede `sign-policy-attestation`".into());
    }
    let sign_job: String = yaml[sign_pos..]
        .lines()
        .map(strip_yaml_comment_from_line)
        .collect::<Vec<_>>()
        .join("\n");

    if !sign_job.contains("needs: verify-lean-guardrails") {
        violations.push("Job 2 must declare `needs: verify-lean-guardrails`".to_string());
    }
    if !sign_job.contains("scripts/ops/sign-mainnet-policy.ts") {
        violations.push("Job 2 must invoke `scripts/ops/sign-mainnet-policy.ts`".to_string());
    }
    if !sign_job.contains("--nonvacuous-verified-by-isolated-job") {
        violations.push(
            "Job 2 (`sign-policy-attestation`) must pass `--nonvacuous-verified-by-isolated-job` (F-P0-10 zero-Lean signing VM invariant)".to_string(),
        );
    }
    for forbidden in [
        "elan-init.sh",
        "lean-action",
        "lake ",
        "lean --version",
        "SWARM_AENEAS_LAKE_ROOT",
        "SWARM_VERITY_LAKE_ROOT",
        "redteam-lean-statement.ts",
    ] {
        if sign_job.contains(forbidden) {
            violations.push(format!(
                "Job 2 (`sign-policy-attestation`) must NOT install or execute Lean (`{forbidden}` found)"
            ));
        }
    }
    violations
}

#[test]
fn workflow_referenced_local_scripts_exist_on_disk() {
    let root = repo_root();
    let workflows = load_all_workflow_files(&root);

    let missing = check_workflow_local_script_references(&root, &workflows);
    assert!(
        missing.is_empty(),
        "GitHub Actions workflows reference missing local script file(s):\n{}",
        missing.join("\n")
    );

    // Negative & edge-case tests on the helper itself.
    let synthetic = vec![(
        "synthetic.yml".to_string(),
        "\
jobs:
  test:
    steps:
      # bash scripts/commented-out-missing.sh
      - run: bash scripts/e2e/discovery-aggregation-missing.sh # inline scripts/ignored.sh
      - run: node scripts/missing-helper.mjs
      - run: bash scripts/${{ inputs.script_name }}.sh
      - run: bash scripts/$DYNAMIC_SCRIPT.sh
      - run: echo 'scripts/finalize-season*.ts'
      - run: bash ../scripts/check-mainnet-allowlist.sh
      - run: node sdk/client/scripts/check-readme-snippets.mjs
"
        .to_string(),
    )];
    let errs = check_workflow_local_script_references(&root, &synthetic);
    assert_eq!(
        errs.len(),
        2,
        "expected exactly 2 missing synthetic scripts, got: {errs:#?}"
    );
    assert!(errs
        .iter()
        .any(|e| e.contains("scripts/e2e/discovery-aggregation-missing.sh")));
    assert!(errs
        .iter()
        .any(|e| e.contains("scripts/missing-helper.mjs")));
}

#[test]
fn workflow_secrets_are_registered_in_ci_secrets_manifest() {
    let root = repo_root();
    let manifest_path = root.join("policies/ci-secrets-manifest.json");
    let raw =
        std::fs::read_to_string(&manifest_path).expect("read policies/ci-secrets-manifest.json");
    let doc: serde_json::Value =
        serde_json::from_str(&raw).expect("parse policies/ci-secrets-manifest.json");
    assert_eq!(
        doc["version"].as_u64(),
        Some(1),
        "policies/ci-secrets-manifest.json must declare version: 1"
    );
    let secrets_obj = doc["secrets"]
        .as_object()
        .expect("policies/ci-secrets-manifest.json missing `secrets` object");
    assert!(
        !secrets_obj.is_empty(),
        "policies/ci-secrets-manifest.json `secrets` object must not be empty"
    );

    // Ensure raw JSON keys under `"secrets"` stay sorted alphabetically.
    let raw_secret_keys: Vec<String> = raw
        .lines()
        .filter_map(|line| {
            let trimmed = line.strip_prefix("    \"")?;
            let (key, rest) = trimmed.split_once("\": {")?;
            if rest.trim().is_empty() {
                Some(key.to_string())
            } else {
                None
            }
        })
        .collect();
    let mut sorted_keys = raw_secret_keys.clone();
    sorted_keys.sort();
    assert_eq!(
        raw_secret_keys, sorted_keys,
        "policies/ci-secrets-manifest.json secret names must be sorted alphabetically"
    );
    assert_eq!(
        raw_secret_keys.len(),
        secrets_obj.len(),
        "expected every secret in policies/ci-secrets-manifest.json to be formatted as a 4-space indented object entry"
    );

    let mut manifest_secrets = BTreeSet::new();
    for (name, meta) in secrets_obj {
        assert_ne!(
            name, "GITHUB_TOKEN",
            "built-in GITHUB_TOKEN should not be listed in policies/ci-secrets-manifest.json"
        );
        assert!(
            !name.is_empty()
                && name
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_'),
            "invalid secret identifier `{name}` in policies/ci-secrets-manifest.json"
        );
        assert!(
            meta["scope"].as_str().is_some_and(|s| !s.trim().is_empty()),
            "secret `{name}` in policies/ci-secrets-manifest.json must have non-empty `scope`"
        );
        assert!(
            meta["description"]
                .as_str()
                .is_some_and(|s| !s.trim().is_empty()),
            "secret `{name}` in policies/ci-secrets-manifest.json must have non-empty `description`"
        );
        manifest_secrets.insert(name.clone());
    }

    let workflows = load_all_workflow_files(&root);
    let violations = validate_workflow_secrets_against_manifest(&workflows, &manifest_secrets);
    assert!(
        violations.is_empty(),
        "CI secret manifest mismatch between .github/workflows/*.yml and policies/ci-secrets-manifest.json:\n{}",
        violations.join("\n")
    );

    // Negative test 1: undeclared secret fails closed; GITHUB_TOKEN and comments are ignored.
    let synthetic_wfs = vec![(
        "synthetic.yml".to_string(),
        "\
jobs:
  deploy:
    steps:
      # token: ${{ secrets.COMMENTED_OUT_SECRET }}
      - env:
          TOK: ${{ secrets.GITHUB_TOKEN }}
          ROGUE: ${{ secrets.UNDECLARED_ROGUE_SECRET }}
"
        .to_string(),
    )];
    let empty_manifest = BTreeSet::new();
    let undeclared_errs =
        validate_workflow_secrets_against_manifest(&synthetic_wfs, &empty_manifest);
    assert_eq!(
        undeclared_errs.len(),
        1,
        "expected exactly 1 undeclared secret error, got: {undeclared_errs:#?}"
    );
    assert!(undeclared_errs[0].contains("UNDECLARED_ROGUE_SECRET"));

    // Negative test 2: stale secret registered in manifest but unused by any workflow fails.
    let mut stale_manifest = manifest_secrets.clone();
    stale_manifest.insert("OBSOLETE_UNUSED_SECRET".to_string());
    let stale_errs = validate_workflow_secrets_against_manifest(&workflows, &stale_manifest);
    assert_eq!(
        stale_errs.len(),
        1,
        "expected exactly 1 stale secret error, got: {stale_errs:#?}"
    );
    assert!(stale_errs[0].contains("OBSOLETE_UNUSED_SECRET"));
}

#[test]
fn sign_mainnet_lean_policy_job2_is_zero_lean_and_passes_isolated_flag() {
    let root = repo_root();
    let wf = std::fs::read_to_string(root.join(".github/workflows/sign-mainnet-lean-policy.yml"))
        .expect("read sign-mainnet-lean-policy.yml");
    let violations = validate_sign_mainnet_lean_policy_job2(&wf);
    assert!(
        violations.is_empty(),
        "F-P0-10 Job 2 invariant failed on sign-mainnet-lean-policy.yml:\n{}",
        violations.join("\n")
    );

    // Negative test 1: stripping `--nonvacuous-verified-by-isolated-job` from Job 2 fails.
    let missing_flag = wf.replace("--nonvacuous-verified-by-isolated-job", "");
    let errs_flag = validate_sign_mainnet_lean_policy_job2(&missing_flag);
    assert!(
        errs_flag
            .iter()
            .any(|e| e.contains("--nonvacuous-verified-by-isolated-job")),
        "expected missing isolated flag to fail guard, got: {errs_flag:#?}"
    );

    // Negative test 2: installing Lean/elan inside Job 2 fails.
    let with_lean_in_job2 = format!("{wf}\n      - run: sh /tmp/elan-init.sh -y\n");
    let errs_lean = validate_sign_mainnet_lean_policy_job2(&with_lean_in_job2);
    assert!(
        errs_lean.iter().any(|e| e.contains("elan-init.sh")),
        "expected Lean installation in Job 2 to fail guard, got: {errs_lean:#?}"
    );
}

fn walk_files_recursive(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut items: Vec<_> = entries.filter_map(Result::ok).collect();
    items.sort_by_key(|e| e.file_name());
    for entry in items {
        let path = entry.path();
        if path.is_dir() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name != "node_modules" && !name.starts_with('.') {
                walk_files_recursive(&path, out);
            }
        } else if path.is_file() {
            out.push(path);
        }
    }
}

/// Strip `// ...` and `/* ... */` comments from JS/TS source while preserving
/// string literals (so `https://...` inside quotes is never truncated).
fn strip_js_ts_comments(src: &str) -> String {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0;
    while i < len {
        let b = bytes[i];
        // String literal (`"`, `'`, `` ` ``): copy verbatim including escapes.
        if b == b'"' || b == b'\'' || b == b'`' {
            let quote = b;
            out.push(b as char);
            i += 1;
            while i < len {
                let c = bytes[i];
                out.push(c as char);
                i += 1;
                if c == b'\\' && i < len {
                    out.push(bytes[i] as char);
                    i += 1;
                } else if c == quote {
                    break;
                }
            }
            continue;
        }
        // Single-line comment `// ...`
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Block comment `/* ... */`
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                if bytes[i] == b'\n' {
                    out.push('\n');
                }
                i += 1;
            }
            i = (i + 2).min(len);
            continue;
        }
        // Copy UTF-8 char cleanly.
        let ch = src[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn contains_forbidden_id_json_reference(code_without_comments: &str) -> bool {
    if code_without_comments.contains("~/.config/solana/id.json")
        || code_without_comments.contains(".config/solana/id.json")
        || code_without_comments.contains("loadKeypair(\"id.json\")")
        || code_without_comments.contains("loadKeypair('id.json')")
    {
        return true;
    }
    // Catch segmented path joins like `join(homedir(), ".config", "solana", "id.json")`
    let has_id_json_literal = code_without_comments.contains("\"id.json\"")
        || code_without_comments.contains("'id.json'");
    if has_id_json_literal
        && (code_without_comments.contains(".config")
            || code_without_comments.contains("solana")
            || code_without_comments.contains("loadKeypair"))
    {
        return true;
    }
    false
}

#[test]
fn e2e_and_live_scripts_enforce_cluster_and_wallet_isolation_guards() {
    let root = repo_root();
    let e2e_dir = root.join("scripts/e2e");
    let ops_dir = root.join("scripts/ops");
    let live_dir = root.join("tests/live");

    assert!(
        e2e_dir.join("_guard.ts").is_file(),
        "scripts/e2e/_guard.ts must exist as the canonical E2E cluster & wallet isolation guard"
    );

    // 1. Scan scripts/e2e/** recursively:
    //    - No Mainnet ops/seeding scripts (`seed-*`, `sign-mainnet-*`, `redteam-*`, `lean-policy-attestation*`, `set-devnet-challenge-window*`)
    //    - No `~/.config/solana/id.json`, `loadKeypair("id.json")`, or segmented `id.json` path joins (except `_guard.ts` which enforces the blocklist)
    //    - No ambient `process.env.SOLANA_RPC_URL` or `process.env.RPC_URL` in TS scripts
    //    - Every mutating TS script must wire `_guard`, `connectDevnet`, `getGenesisHash`, or `getChainId` in non-comment code
    //    - Every mutating TS script targeting prod off-chain hosts (`api.shillbot.org` / `api.coordination.game` / `mcp.swarm.tips`)
    //      must call `requireOffchainWritesAllowed(` (except `zero-funds-onboarding-devnet.ts`, verified read-only GET on `/internal/agent-reputation`)
    let prod_offchain_hosts = [
        "api.shillbot.org",
        "api.coordination.game",
        "mcp.swarm.tips",
    ];
    let targets_prod_offchain =
        |code: &str| -> bool { prod_offchain_hosts.iter().any(|host| code.contains(host)) };
    let readonly_e2e_ts = ["mcp-reputation-devnet.ts", "test-lean-catalog-gate.ts"];
    let readonly_offchain_e2e_ts = ["zero-funds-onboarding-devnet.ts"];
    let mut e2e_files = Vec::new();
    walk_files_recursive(&e2e_dir, &mut e2e_files);
    for path in e2e_files {
        let rel = path
            .strip_prefix(&e2e_dir)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        for forbidden_prefix in [
            "seed-",
            "sign-mainnet-",
            "redteam-",
            "lean-policy-attestation",
            "set-devnet-challenge-window",
        ] {
            assert!(
                !name.starts_with(forbidden_prefix),
                "Mainnet/ops script `{rel}` must live in scripts/ops/, not scripts/e2e/"
            );
        }
        let src = std::fs::read_to_string(&path).expect("read scripts/e2e file");
        let code = if name.ends_with(".ts") || name.ends_with(".js") || name.ends_with(".mjs") {
            strip_js_ts_comments(&src)
        } else {
            src.clone()
        };
        if rel != "_guard.ts" {
            assert!(
                !contains_forbidden_id_json_reference(&code),
                "scripts/e2e/{rel} must NOT reference id.json (use loadE2eWallet from ./_guard)"
            );
        }
        if name == "run-mcp-reputation-devnet.sh" {
            assert!(
                !src.contains("${SOLANA_RPC_URL:-"),
                "scripts/e2e/run-mcp-reputation-devnet.sh must NOT silently inherit ambient SOLANA_RPC_URL under SOLANA_NETWORK=devnet"
            );
        }
        if name.ends_with(".ts") {
            assert!(
                !code.contains("process.env.SOLANA_RPC_URL")
                    && !code.contains("process.env.RPC_URL"),
                "scripts/e2e/{rel} must NOT read ambient process.env.SOLANA_RPC_URL or process.env.RPC_URL (use resolveDevnetSolanaRpc from ./_guard)"
            );
            if !readonly_e2e_ts.contains(&rel.as_str()) {
                let has_guard = code.contains("./_guard")
                    || code.contains("assertClusterAndWalletGuard")
                    || code.contains("connectDevnet")
                    || code.contains("getGenesisHash")
                    || code.contains("getChainId");
                assert!(
                    has_guard,
                    "mutating scripts/e2e/{rel} must enforce _guard / getGenesisHash / getChainId in executable code before sending transactions"
                );
                if rel != "_guard.ts" && targets_prod_offchain(&code) {
                    if readonly_offchain_e2e_ts.contains(&rel.as_str()) {
                        assert!(
                            !code.contains("method: \"POST\"")
                                && !code.contains("method: 'POST'")
                                && !code.contains("method: \"PUT\"")
                                && !code.contains("method: 'PUT'")
                                && !code.contains("method: \"PATCH\"")
                                && !code.contains("method: 'PATCH'")
                                && !code.contains("method: \"DELETE\"")
                                && !code.contains("method: 'DELETE'")
                                && !code.contains("WalletTokenManager")
                                && !code.contains("McpHttpClient"),
                            "scripts/e2e/{rel} is allowlisted as read-only off-chain HTTP; if it writes off-chain, it must call requireOffchainWritesAllowed("
                        );
                    } else {
                        assert!(
                            code.contains("requireOffchainWritesAllowed("),
                            "non-mainnet mutating scripts/e2e/{rel} targeting prod API/MCP hosts must call requireOffchainWritesAllowed("
                        );
                    }
                }
            }
        }
    }

    // 2. Scan scripts/ops/seed-*.ts recursively:
    //    - Must NOT auto-escalate to Mainnet via `SOLANA_NETWORK === "mainnet"`
    //    - Must enforce `getGenesisHash` / `assertClusterAndWalletGuard` before seeding
    let mut ops_files = Vec::new();
    walk_files_recursive(&ops_dir, &mut ops_files);
    let mut seed_count = 0usize;
    for path in ops_files {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if !name.starts_with("seed-") || !name.ends_with(".ts") {
            continue;
        }
        seed_count += 1;
        let src = std::fs::read_to_string(&path).expect("read scripts/ops/seed-*");
        let code = strip_js_ts_comments(&src);
        assert!(
            !code.contains("SOLANA_NETWORK === \"mainnet\"")
                && !code.contains("SOLANA_NETWORK === 'mainnet'"),
            "scripts/ops/{name} must NOT auto-escalate to mainnet from env SOLANA_NETWORK; require explicit --mainnet CLI flag"
        );
        assert!(
            code.contains("assertClusterAndWalletGuard") || code.contains("getGenesisHash"),
            "scripts/ops/{name} must verify live getGenesisHash() cluster parity before seeding"
        );
    }
    assert!(
        seed_count >= 2,
        "expected at least 2 seed-*.ts scripts in scripts/ops/, found {seed_count}"
    );

    // 3. Scan tests/live/**/*.ts recursively:
    //    - Devnet/testnet scripts must NOT reference `~/.config/solana/id.json`, `loadKeypair("id.json")`, or segmented `id.json` path joins
    //    - Every mutating live script (all except pure helper `rpc-endpoints.ts`) must wire `_guard`, `connectDevnet`, `getGenesisHash`, or `getChainId` in non-comment code
    let mut live_files = Vec::new();
    walk_files_recursive(&live_dir, &mut live_files);
    for path in live_files {
        let rel = path
            .strip_prefix(&live_dir)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if !name.ends_with(".ts") || rel == "rpc-endpoints.ts" {
            continue;
        }
        let src = std::fs::read_to_string(&path).expect("read tests/live file");
        let code = strip_js_ts_comments(&src);
        let is_mainnet_script = name.contains("mainnet");
        if !is_mainnet_script {
            assert!(
                !contains_forbidden_id_json_reference(&code),
                "devnet/testnet tests/live/{rel} must NOT reference id.json (use loadE2eWallet from ../../scripts/e2e/_guard)"
            );
            assert!(
                !code.contains("process.env.SOLANA_RPC_URL"),
                "devnet/testnet tests/live/{rel} must NOT read bare process.env.SOLANA_RPC_URL (use resolveDevnetSolanaRpc from ../../scripts/e2e/_guard)"
            );
            if targets_prod_offchain(&code) {
                assert!(
                    code.contains("requireOffchainWritesAllowed("),
                    "devnet/testnet tests/live/{rel} targeting prod API/MCP hosts must call requireOffchainWritesAllowed("
                );
            }
        }
        let has_guard = code.contains("scripts/e2e/_guard")
            || code.contains("assertClusterAndWalletGuard")
            || code.contains("connectDevnet")
            || code.contains("getGenesisHash")
            || code.contains("getChainId");
        assert!(
            has_guard,
            "mutating tests/live/{rel} must enforce _guard / getGenesisHash / getChainId in executable code before sending transactions"
        );
    }
}

#[test]
fn solana_deploy_and_reconcile_workflows_verify_genesis_hash_before_keypair_write() {
    let root = repo_root();
    let wf_dir = root.join(".github/workflows");

    const DEVNET_GENESIS: &str = "EtWTRABZaYq6iMfeYKouRu166VU2xqa1wcaWoxPkrZBG";
    const MAINNET_GENESIS: &str = "5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d";

    // Helper: slice a top-level job body from a workflow YAML file (comment-stripped).
    let extract_job = |yaml: &str, job_name: &str| -> String {
        let marker = format!("\n  {job_name}:\n");
        let start = yaml
            .find(&marker)
            .unwrap_or_else(|| panic!("missing job `{job_name}`"));
        let rest = &yaml[start + marker.len()..];
        let mut out = String::new();
        for line in rest.lines() {
            // Next top-level job starts at 2-space indent with non-space, non-comment key.
            if line.starts_with("  ")
                && !line.starts_with("   ")
                && !line.trim_start().starts_with('#')
                && line.contains(':')
            {
                break;
            }
            let stripped = strip_yaml_comment_from_line(line);
            out.push_str(stripped);
            out.push('\n');
        }
        out
    };

    // Find the LAST occurrence of any JS dependency install command (LOW-1).
    let last_js_install_pos = |job: &str| -> Option<usize> {
        [
            "pnpm install",
            "pnpm i ",
            "pnpm i\n",
            "npm ci",
            "npm install",
        ]
        .into_iter()
        .filter_map(|needle| job.rfind(needle))
        .max()
    };

    for wf_name in [
        "coordination-game.yml",
        "shillbot-program.yml",
        "extension-credit-program.yml",
        "extension-registry-program.yml",
    ] {
        let yaml = std::fs::read_to_string(wf_dir.join(wf_name)).expect("read workflow");
        for (job_name, expected_genesis) in [
            ("deploy-devnet", DEVNET_GENESIS),
            ("deploy-mainnet", MAINNET_GENESIS),
        ] {
            let job = extract_job(&yaml, job_name);
            let genesis_pos = job.find("solana genesis-hash").unwrap_or_else(|| {
                panic!("{wf_name}:{job_name} must verify `solana genesis-hash` before keyfile write/deploy")
            });
            assert!(
                job.contains(expected_genesis),
                "{wf_name}:{job_name} must pin exact expected genesis hash {expected_genesis}"
            );
            let keypair_pos = job.find("SOLANA_DEPLOY_KEYPAIR").unwrap_or_else(|| {
                panic!("{wf_name}:{job_name} missing SOLANA_DEPLOY_KEYPAIR step")
            });
            assert!(
                genesis_pos < keypair_pos,
                "{wf_name}:{job_name} must run `solana genesis-hash` BEFORE writing SOLANA_DEPLOY_KEYPAIR"
            );
            if let Some(last_install_pos) = last_js_install_pos(&job) {
                assert!(
                    last_install_pos < keypair_pos,
                    "{wf_name}:{job_name} must run all pnpm/npm install steps BEFORE writing SOLANA_DEPLOY_KEYPAIR"
                );
            }
        }
    }

    // reconcile-solana-stake.yml: verifies both genesis hashes BEFORE writing keypair AND all pnpm/npm installs BEFORE keypair write.
    let reconcile_yaml =
        std::fs::read_to_string(wf_dir.join("reconcile-solana-stake.yml")).expect("read reconcile");
    let reconcile_job = extract_job(&reconcile_yaml, "reconcile");
    let genesis_pos = reconcile_job
        .find("solana genesis-hash")
        .expect("reconcile-solana-stake.yml must run `solana genesis-hash`");
    assert!(
        reconcile_job.contains(DEVNET_GENESIS) && reconcile_job.contains(MAINNET_GENESIS),
        "reconcile-solana-stake.yml must pin both Devnet and Mainnet genesis hashes"
    );
    let keypair_pos = reconcile_job
        .find("SOLANA_DEPLOY_KEYPAIR")
        .expect("reconcile-solana-stake.yml missing SOLANA_DEPLOY_KEYPAIR");
    assert!(
        genesis_pos < keypair_pos,
        "reconcile-solana-stake.yml must verify `solana genesis-hash` BEFORE writing SOLANA_DEPLOY_KEYPAIR"
    );
    let last_install_pos = last_js_install_pos(&reconcile_job)
        .expect("reconcile-solana-stake.yml missing pnpm/npm install");
    assert!(
        last_install_pos < keypair_pos,
        "reconcile-solana-stake.yml must run all pnpm/npm install steps BEFORE writing SOLANA_DEPLOY_KEYPAIR"
    );
}
