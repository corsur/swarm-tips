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
    const ARCHIVED_HISTORICAL_PILOT: &str = "examples/neuralese-swarm/NEURALESE_REDTEAM_BOUNTY.md";
    let mut stack = vec![examples_dir];
    let mut forbidden = Vec::new();
    let mut saw_archived = false;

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
                    if rel == ARCHIVED_HISTORICAL_PILOT {
                        saw_archived = true;
                        let body = std::fs::read_to_string(&path)
                            .expect("read archived historical bounty doc");
                        assert!(
                            body.contains("CLOSED HISTORICAL WAVE 1 PILOT"),
                            "{ARCHIVED_HISTORICAL_PILOT} must keep its CLOSED HISTORICAL archive banner"
                        );
                    } else {
                        forbidden.push(rel);
                    }
                }
            }
        }
    }
    assert!(
        saw_archived,
        "expected archived {ARCHIVED_HISTORICAL_PILOT} to remain documented"
    );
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
            if trimmed.contains("pnpm dlx tsx ") || trimmed.contains("npx tsx ") {
                violations.push(format!(
                    "{name}:{line_no}: unpinned tsx invocation (pin `tsx@<version>`)"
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
        "CI supply-chain guardrail violations (P1-38):\n{}",
        violations.join("\n")
    );
}
