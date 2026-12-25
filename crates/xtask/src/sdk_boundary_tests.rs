//! Anti-divergence CI guardrails enforcing the Locked Standard in `AGENTS.md`:
//! One Unified JS/TS SDK & CLI (`@swarm-tips/client`), One MCP Server (`services/mcp-server`),
//! and strict directory/auth boundaries across `sdk/` and `examples/`.

use std::path::{Path, PathBuf};

const ALLOWED_SDK_ENTRIES: &[&str] = &["client", "vow-verifier-py"];

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("xtask crate must live at <repo>/crates/xtask")
        .to_path_buf()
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

    // 7. F-P1-76: extension-programs-solana must stay pre_audit / cash_bounty_eligible=false.
    let scope_raw =
        std::fs::read_to_string(root.join("policies/bounty-scope.json")).expect("read scope");
    let scope: serde_json::Value = serde_json::from_str(&scope_raw).expect("parse scope");
    let ext = scope["components"]
        .as_array()
        .expect("components array")
        .iter()
        .find(|c| c["id"].as_str() == Some("extension-programs-solana"))
        .expect("extension-programs-solana component");
    assert_eq!(ext["status"].as_str(), Some("pre_audit"));
    assert_eq!(ext["cash_bounty_eligible"].as_bool(), Some(false));
    let notes = ext["notes"].as_str().expect("notes string");
    assert!(
        notes.contains("Anchor.toml") && notes.contains("pre_audit"),
        "extension-programs-solana notes must document Anchor.toml Mainnet deployment vs pre_audit freeze"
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
