//! CI-enforced parity guards linking `cargo metadata --no-deps --offline`,
//! `policies/ci-path-map.json`, and `.github/workflows/*.yml` `paths:` filters.
//!
//! Prevents silent CI gaps where a Rust/Anchor workflow tests or deploys a
//! workspace package whose transitive local crate dependency is missing from
//! `on.push.paths`, `on.pull_request.paths`, or `dorny/paths-filter`.

use crate::select_e2e::{load_ci_path_map, load_workspace_crate_graph, select_for_files};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone)]
struct ForwardWorkspaceGraph {
    crate_rel_dir: BTreeMap<String, String>,
    dir_to_crate: BTreeMap<String, String>,
    normal_build_deps: BTreeMap<String, BTreeSet<String>>,
    dev_deps: BTreeMap<String, BTreeSet<String>>,
}

impl ForwardWorkspaceGraph {
    fn load(repo_root: &Path) -> Self {
        let cargo_bin = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
        let output = Command::new(&cargo_bin)
            .current_dir(repo_root)
            .args([
                "metadata",
                "--no-deps",
                "--offline",
                "--format-version",
                "1",
            ])
            .output()
            .expect("invoke cargo metadata --no-deps --offline");
        assert!(
            output.status.success(),
            "cargo metadata failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let doc: Value = serde_json::from_slice(&output.stdout).expect("parse cargo metadata JSON");
        let packages = doc["packages"]
            .as_array()
            .expect("cargo metadata packages array");
        let canon_root = fs::canonicalize(repo_root).unwrap_or_else(|_| repo_root.to_path_buf());

        let mut crate_rel_dir = BTreeMap::new();
        let mut dir_to_crate = BTreeMap::new();
        let mut raw_normal_build: Vec<(String, Vec<String>)> = Vec::new();
        let mut raw_dev: Vec<(String, Vec<String>)> = Vec::new();

        for pkg in packages {
            let name = pkg["name"].as_str().expect("package name").to_string();
            let manifest_path = pkg["manifest_path"].as_str().expect("manifest_path");
            let pkg_dir = Path::new(manifest_path).parent().expect("pkg parent dir");
            let canon_pkg = fs::canonicalize(pkg_dir).unwrap_or_else(|_| pkg_dir.to_path_buf());
            let rel_dir = canon_pkg
                .strip_prefix(&canon_root)
                .or_else(|_| pkg_dir.strip_prefix(repo_root))
                .expect("package inside workspace root")
                .to_string_lossy()
                .replace('\\', "/");
            crate_rel_dir.insert(name.clone(), rel_dir.clone());
            dir_to_crate.insert(rel_dir, name.clone());

            let mut nb = Vec::new();
            let mut dv = Vec::new();
            if let Some(deps) = pkg["dependencies"].as_array() {
                for dep in deps {
                    if dep.get("path").and_then(Value::as_str).is_none() {
                        continue;
                    }
                    let Some(dep_name) = dep.get("name").and_then(Value::as_str) else {
                        continue;
                    };
                    if dep.get("kind").and_then(Value::as_str) == Some("dev") {
                        dv.push(dep_name.to_string());
                    } else {
                        nb.push(dep_name.to_string());
                    }
                }
            }
            raw_normal_build.push((name.clone(), nb));
            raw_dev.push((name, dv));
        }

        let mut normal_build_deps: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut dev_deps: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for name in crate_rel_dir.keys() {
            normal_build_deps.entry(name.clone()).or_default();
            dev_deps.entry(name.clone()).or_default();
        }
        for (pkg, deps) in raw_normal_build {
            for dep in deps {
                if crate_rel_dir.contains_key(&dep) {
                    normal_build_deps
                        .entry(pkg.clone())
                        .or_default()
                        .insert(dep);
                }
            }
        }
        for (pkg, deps) in raw_dev {
            for dep in deps {
                if crate_rel_dir.contains_key(&dep) {
                    dev_deps.entry(pkg.clone()).or_default().insert(dep);
                }
            }
        }

        Self {
            crate_rel_dir,
            dir_to_crate,
            normal_build_deps,
            dev_deps,
        }
    }

    /// Compute the reflexive transitive workspace dependency closure for `roots`.
    /// When `include_direct_dev_deps` is true, direct workspace dev-dependencies
    /// of each root package (and their transitive normal/build deps) are included.
    fn transitive_deps(&self, roots: &[&str], include_direct_dev_deps: bool) -> BTreeSet<String> {
        let mut visited = BTreeSet::new();
        let mut queue = VecDeque::new();
        for &root in roots {
            assert!(
                self.crate_rel_dir.contains_key(root),
                "unknown root workspace crate `{root}`"
            );
            if visited.insert(root.to_string()) {
                queue.push_back(root.to_string());
            }
            if include_direct_dev_deps {
                if let Some(ddeps) = self.dev_deps.get(root) {
                    for d in ddeps {
                        if visited.insert(d.clone()) {
                            queue.push_back(d.clone());
                        }
                    }
                }
            }
        }
        while let Some(cur) = queue.pop_front() {
            if let Some(deps) = self.normal_build_deps.get(&cur) {
                for dep in deps {
                    if visited.insert(dep.clone()) {
                        queue.push_back(dep.clone());
                    }
                }
            }
        }
        visited
    }

    /// Resolve a Cargo/Anchor `-p` package token (allowing `_` <-> `-` normalization).
    fn resolve_pkg_name(&self, raw: &str) -> Option<String> {
        if self.crate_rel_dir.contains_key(raw) {
            return Some(raw.to_string());
        }
        let hyphenated = raw.replace('_', "-");
        if self.crate_rel_dir.contains_key(&hyphenated) {
            return Some(hyphenated);
        }
        None
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct WorkflowTriggers {
    has_push: bool,
    push_paths: Option<Vec<String>>,
    has_pull_request: bool,
    pull_request_paths: Option<Vec<String>>,
    has_schedule: bool,
}

fn unquote_yaml_scalar(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix('\'') {
        if let Some(end) = rest.find('\'') {
            return rest[..end].to_string();
        }
    }
    if let Some(rest) = trimmed.strip_prefix('"') {
        if let Some(end) = rest.find('"') {
            return rest[..end].to_string();
        }
    }
    trimmed.split('#').next().unwrap_or("").trim().to_string()
}

fn parse_flow_list(inner: &str) -> Vec<String> {
    inner
        .split(',')
        .map(unquote_yaml_scalar)
        .filter(|s| !s.is_empty())
        .collect()
}

fn parse_workflow_triggers(yaml: &str) -> WorkflowTriggers {
    let mut out = WorkflowTriggers::default();
    let mut in_on = false;
    let mut on_indent = 0usize;
    let mut section: Option<&'static str> = None;
    let mut section_indent = 0usize;
    let mut in_paths = false;
    let mut paths_indent = 0usize;

    for raw_line in yaml.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let indent = raw_line.len() - raw_line.trim_start_matches(' ').len();

        if indent == 0 {
            in_on = trimmed == "on:" || trimmed.starts_with("on: ");
            on_indent = 0;
            section = None;
            in_paths = false;
            continue;
        }
        if !in_on {
            continue;
        }

        if indent <= on_indent {
            in_on = false;
            section = None;
            in_paths = false;
            continue;
        }

        if section.is_none() || indent <= section_indent {
            in_paths = false;
            let key = trimmed.split(':').next().unwrap_or("").trim();
            match key {
                "push" => {
                    out.has_push = true;
                    section = Some("push");
                    section_indent = indent;
                }
                "pull_request" => {
                    out.has_pull_request = true;
                    section = Some("pull_request");
                    section_indent = indent;
                }
                "schedule" => {
                    out.has_schedule = true;
                    section = Some("schedule");
                    section_indent = indent;
                }
                _ => {
                    section = None;
                    section_indent = indent;
                }
            }
            continue;
        }

        let Some(sec) = section else {
            continue;
        };
        if sec != "push" && sec != "pull_request" {
            continue;
        }

        if !in_paths || indent <= paths_indent {
            in_paths = false;
            if let Some(after) = trimmed.strip_prefix("paths:") {
                let rest = after.split('#').next().unwrap_or("").trim();
                let target = if sec == "push" {
                    out.push_paths.get_or_insert_with(Vec::new)
                } else {
                    out.pull_request_paths.get_or_insert_with(Vec::new)
                };
                if rest.starts_with('[') && rest.ends_with(']') {
                    target.extend(parse_flow_list(&rest[1..rest.len() - 1]));
                } else {
                    in_paths = true;
                    paths_indent = indent;
                }
            }
            continue;
        }

        if in_paths && indent > paths_indent {
            if let Some(item) = trimmed.strip_prefix("- ") {
                let val = unquote_yaml_scalar(item);
                if !val.is_empty() {
                    let target = if sec == "push" {
                        out.push_paths.get_or_insert_with(Vec::new)
                    } else {
                        out.pull_request_paths.get_or_insert_with(Vec::new)
                    };
                    target.push(val);
                }
            }
        }
    }

    out
}

fn parse_dorny_program_filter(yaml: &str) -> Option<Vec<String>> {
    let mut in_filters = false;
    let mut filters_indent = 0usize;
    let mut in_program = false;
    let mut program_indent = 0usize;
    let mut out = Vec::new();

    for raw_line in yaml.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let indent = raw_line.len() - raw_line.trim_start_matches(' ').len();

        if !in_filters {
            if trimmed == "filters: |" || trimmed == "filters: |-" {
                in_filters = true;
                filters_indent = indent;
                in_program = false;
            }
            continue;
        }

        if indent <= filters_indent {
            break;
        }

        if !in_program {
            if trimmed == "program:" {
                in_program = true;
                program_indent = indent;
            }
            continue;
        }

        if indent <= program_indent {
            break;
        }

        if let Some(item) = trimmed.strip_prefix("- ") {
            let val = unquote_yaml_scalar(item);
            if !val.is_empty() {
                out.push(val);
            }
        }
    }

    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

/// Match a single GitHub Actions `paths:` glob pattern against a repo-relative path.
fn glob_matches(pattern: &str, path: &str) -> bool {
    let pat: Vec<char> = pattern.chars().collect();
    let txt: Vec<char> = path.chars().collect();
    let mut memo: BTreeMap<(usize, usize), bool> = BTreeMap::new();

    fn rec(
        pat: &[char],
        txt: &[char],
        pi: usize,
        ti: usize,
        memo: &mut BTreeMap<(usize, usize), bool>,
    ) -> bool {
        if let Some(&cached) = memo.get(&(pi, ti)) {
            return cached;
        }
        let ans = if pi == pat.len() {
            ti == txt.len()
        } else if pat[pi] == '*' && pi + 1 < pat.len() && pat[pi + 1] == '*' {
            // `**/` matches zero or more path segments; trailing `**` matches everything.
            let next_pi = if pi + 2 < pat.len() && pat[pi + 2] == '/' {
                pi + 3
            } else {
                pi + 2
            };
            // Try matching zero characters (for `**/` or trailing `**`), or consume one char.
            rec(pat, txt, next_pi, ti, memo) || (ti < txt.len() && rec(pat, txt, pi, ti + 1, memo))
        } else if pat[pi] == '*' {
            rec(pat, txt, pi + 1, ti, memo)
                || (ti < txt.len() && txt[ti] != '/' && rec(pat, txt, pi, ti + 1, memo))
        } else if pat[pi] == '?' {
            ti < txt.len() && txt[ti] != '/' && rec(pat, txt, pi + 1, ti + 1, memo)
        } else {
            ti < txt.len() && pat[pi] == txt[ti] && rec(pat, txt, pi + 1, ti + 1, memo)
        };
        memo.insert((pi, ti), ans);
        ans
    }

    rec(&pat, &txt, 0, 0, &mut memo)
}

fn paths_filter_matches(patterns: &[String], path: &str) -> bool {
    let mut matched = false;
    for pat in patterns {
        if let Some(neg) = pat.strip_prefix('!') {
            if glob_matches(neg, path) {
                matched = false;
            }
        } else if glob_matches(pat, path) {
            matched = true;
        }
    }
    matched
}

fn extract_invoked_workspace_crates(yaml: &str, graph: &ForwardWorkspaceGraph) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    for raw_line in yaml.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.contains("run-mcp-reputation-devnet.sh") {
            found.insert("mcp-server".to_string());
        }
        // Skip prose/echo lines (e.g. error hints mentioning `cargo run -p xtask`).
        if trimmed.starts_with("echo ") || trimmed.contains("echo \"") || trimmed.contains("echo '")
        {
            continue;
        }
        let is_cargo_or_anchor = trimmed.contains("cargo ")
            || trimmed.starts_with("cargo ")
            || trimmed.contains("anchor ")
            || trimmed.starts_with("anchor ");
        if !is_cargo_or_anchor {
            continue;
        }

        let tokens: Vec<&str> = trimmed.split_whitespace().collect();
        let mut i = 0usize;
        while i < tokens.len() {
            let tok = tokens[i].trim_matches(|c| c == '"' || c == '\'' || c == ';');
            if tok == "-p" || tok == "--package" {
                if let Some(next) = tokens.get(i + 1) {
                    let cand = next.trim_matches(|c| c == '"' || c == '\'' || c == ';' || c == ')');
                    if let Some(pkg) = graph.resolve_pkg_name(cand) {
                        found.insert(pkg);
                    }
                    i += 2;
                    continue;
                }
            } else if let Some(cand) = tok.strip_prefix("--package=") {
                if let Some(pkg) = graph.resolve_pkg_name(cand) {
                    found.insert(pkg);
                }
            } else if tok == "--manifest-path" {
                if let Some(next) = tokens.get(i + 1) {
                    let mp = next.trim_matches(|c| c == '"' || c == '\'' || c == ';');
                    if let Some(dir) = mp.strip_suffix("/Cargo.toml") {
                        if let Some(pkg) = graph.dir_to_crate.get(dir) {
                            found.insert(pkg.clone());
                        }
                    }
                    i += 2;
                    continue;
                }
            }
            i += 1;
        }
    }
    found
}

#[derive(Debug, Clone, Copy)]
struct RustWorkflowSpec {
    file: &'static str,
    roots: &'static [&'static str],
    auxiliary_build_only: &'static [&'static str],
    include_dev_deps: bool,
    require_cargo_lock: bool,
    deployed_program: Option<&'static str>,
}

const RUST_WORKFLOW_SPECS: &[RustWorkflowSpec] = &[
    RustWorkflowSpec {
        file: "shillbot-program.yml",
        roots: &["shillbot", "shillbot-core"],
        auxiliary_build_only: &[
            "coordination-game",
            "extension-registry",
            "extension-credit",
        ],
        include_dev_deps: true,
        require_cargo_lock: true,
        deployed_program: Some("shillbot"),
    },
    RustWorkflowSpec {
        file: "coordination-game.yml",
        roots: &["coordination-game", "xchain-core", "game-chain"],
        auxiliary_build_only: &["shillbot", "extension-registry", "extension-credit"],
        include_dev_deps: true,
        require_cargo_lock: true,
        deployed_program: Some("coordination-game"),
    },
    RustWorkflowSpec {
        file: "extension-credit-program.yml",
        roots: &["extension-credit", "extension-credit-core"],
        auxiliary_build_only: &["extension-registry"],
        include_dev_deps: true,
        require_cargo_lock: true,
        deployed_program: Some("extension-credit"),
    },
    RustWorkflowSpec {
        file: "extension-registry-program.yml",
        roots: &["extension-registry"],
        auxiliary_build_only: &[],
        include_dev_deps: true,
        require_cargo_lock: true,
        deployed_program: Some("extension-registry"),
    },
    RustWorkflowSpec {
        file: "mcp-server.yml",
        roots: &[
            "mcp-server",
            "mcp-code-sandbox",
            "safe-http-fetch",
            "mcp-external-egress",
            "shillbot-chain",
        ],
        auxiliary_build_only: &[],
        include_dev_deps: true,
        require_cargo_lock: true,
        deployed_program: None,
    },
    RustWorkflowSpec {
        file: "eigentrust.yml",
        roots: &["eigentrust"],
        auxiliary_build_only: &[],
        include_dev_deps: true,
        require_cargo_lock: true,
        deployed_program: None,
    },
    RustWorkflowSpec {
        file: "evm-ci.yml",
        roots: &["chain-core", "chain-registry"],
        auxiliary_build_only: &[],
        include_dev_deps: true,
        require_cargo_lock: true,
        deployed_program: None,
    },
    RustWorkflowSpec {
        file: "xchain-localnet.yml",
        roots: &["coordination-game"],
        auxiliary_build_only: &[],
        include_dev_deps: false,
        require_cargo_lock: true,
        deployed_program: None,
    },
    RustWorkflowSpec {
        file: "rust-aeneas-extract.yml",
        roots: &[
            "protocol-math",
            "chain-core",
            "shillbot-core",
            "extension-credit-core",
            "xchain-core",
            "aeneas-cert",
            "shillbot",
            "extension-credit",
            "coordination-game",
        ],
        auxiliary_build_only: &["xtask"],
        include_dev_deps: false,
        require_cargo_lock: true,
        deployed_program: None,
    },
    RustWorkflowSpec {
        file: "rust-kani.yml",
        roots: &[
            "protocol-math",
            "chain-core",
            "safe-http-fetch",
            "lean-check",
            "eigentrust",
        ],
        auxiliary_build_only: &[],
        include_dev_deps: false,
        require_cargo_lock: true,
        deployed_program: None,
    },
    RustWorkflowSpec {
        file: "proof-registry-ci.yml",
        roots: &["lean-check", "proof-registry", "protocol-math"],
        auxiliary_build_only: &["xtask"],
        include_dev_deps: true,
        require_cargo_lock: true,
        deployed_program: None,
    },
    RustWorkflowSpec {
        file: "xtask-guards.yml",
        roots: &[
            "aeneas-cert",
            "chain-registry",
            "lean-check",
            "swarm-comms",
            "xtask",
        ],
        auxiliary_build_only: &[],
        include_dev_deps: true,
        require_cargo_lock: true,
        deployed_program: None,
    },
];

/// Path-filtered workflows that invoke `cargo`/`anchor` solely as an auxiliary
/// helper for a non-crate trigger (e.g., EVM Verity extraction, Lean catalog
/// guard, or chain-registry-only stake reconciliation).
const NON_CRATE_SCOPED_CARGO_WORKFLOWS: &[&str] = &[
    "lean-catalog-gate.yml",
    "proof-registry-promote.yml",
    "reconcile-solana-stake.yml",
    "solidity-verity-extract.yml",
];

fn validate_spec_against_workflow_yaml(
    spec: &RustWorkflowSpec,
    yaml: &str,
    graph: &ForwardWorkspaceGraph,
) -> Vec<String> {
    let mut violations = Vec::new();
    let triggers = parse_workflow_triggers(yaml);
    let required_crates = graph.transitive_deps(spec.roots, spec.include_dev_deps);

    // 1. Command-to-spec anti-drift check: any workspace crate built/tested by
    //    the workflow must be covered by `roots` or `auxiliary_build_only`.
    let invoked = extract_invoked_workspace_crates(yaml, graph);
    let declared: BTreeSet<&str> = spec
        .roots
        .iter()
        .chain(spec.auxiliary_build_only.iter())
        .copied()
        .collect();
    for pkg in &invoked {
        if !declared.contains(pkg.as_str()) {
            violations.push(format!(
                "{}: workflow invokes workspace crate `{pkg}` which is not registered in RUST_WORKFLOW_SPECS (add it to `roots` so its transitive deps are enforced)",
                spec.file
            ));
        }
    }

    // 2. Check every declared `paths:` trigger (`push` and `pull_request`).
    let self_rel = format!(".github/workflows/{}", spec.file);
    let check_trigger = |trigger_name: &str, patterns: &[String], violations: &mut Vec<String>| {
        for dep_pkg in &required_crates {
            let rel_dir = &graph.crate_rel_dir[dep_pkg];
            for probe in [
                format!("{rel_dir}/Cargo.toml"),
                format!("{rel_dir}/src/lib.rs"),
            ] {
                if !paths_filter_matches(patterns, &probe) {
                    violations.push(format!(
                        "{} ({trigger_name}.paths): missing transitive workspace crate `{dep_pkg}` (`{rel_dir}/**` does not match `{probe}`)",
                        spec.file
                    ));
                    break;
                }
            }
        }
        if spec.require_cargo_lock {
            for manifest in ["Cargo.toml", "Cargo.lock"] {
                if !paths_filter_matches(patterns, manifest) {
                    violations.push(format!(
                        "{} ({trigger_name}.paths): missing `{manifest}`",
                        spec.file
                    ));
                }
            }
        }
        if !paths_filter_matches(patterns, &self_rel) {
            violations.push(format!(
                "{} ({trigger_name}.paths): workflow does not match itself (`{self_rel}`)",
                spec.file
            ));
        }
    };

    if let Some(push_paths) = &triggers.push_paths {
        check_trigger("push", push_paths, &mut violations);
    }
    if let Some(pr_paths) = &triggers.pull_request_paths {
        check_trigger("pull_request", pr_paths, &mut violations);
    }

    // 3. Push-vs-PR crate parity: if both triggers define `paths:`, any crate
    //    matched on `push` must also be matched on `pull_request`.
    if let (Some(push_paths), Some(pr_paths)) = (&triggers.push_paths, &triggers.pull_request_paths)
    {
        for (pkg, rel_dir) in &graph.crate_rel_dir {
            let probe = format!("{rel_dir}/src/lib.rs");
            if paths_filter_matches(push_paths, &probe) && !paths_filter_matches(pr_paths, &probe) {
                violations.push(format!(
                    "{}: push.paths matches crate `{pkg}` (`{rel_dir}/**`) but pull_request.paths does not",
                    spec.file
                ));
            }
        }
    }

    // 4. For Solana Anchor deploy workflows, `dorny/paths-filter` `program:`
    //    must cover 100% of the deployed program's transitive normal+build deps.
    if let Some(program_pkg) = spec.deployed_program {
        match parse_dorny_program_filter(yaml) {
            None => violations.push(format!(
                "{}: missing dorny/paths-filter `program:` block for deployed program `{program_pkg}`",
                spec.file
            )),
            Some(filter_paths) => {
                let deploy_deps = graph.transitive_deps(&[program_pkg], false);
                for dep_pkg in &deploy_deps {
                    let rel_dir = &graph.crate_rel_dir[dep_pkg];
                    let probe = format!("{rel_dir}/src/lib.rs");
                    if !paths_filter_matches(&filter_paths, &probe) {
                        violations.push(format!(
                            "{} (dorny/paths-filter program:): missing transitive dep `{dep_pkg}` (`{rel_dir}/**`) of deployed program `{program_pkg}`",
                            spec.file
                        ));
                    }
                }
            }
        }
    }

    violations
}

fn repo_root() -> PathBuf {
    crate::workspace_root::resolve_workspace_root()
}

fn strip_yaml_comments(yaml: &str) -> String {
    yaml.lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn workflow_yaml_parser_and_glob_matcher_unit_tests() {
    assert!(glob_matches(
        "crates/chain-core/**",
        "crates/chain-core/src/lib.rs"
    ));
    assert!(glob_matches(
        "crates/chain-core/**",
        "crates/chain-core/Cargo.toml"
    ));
    assert!(!glob_matches(
        "crates/chain-core/**",
        "crates/chain-registry/src/lib.rs"
    ));
    assert!(glob_matches("crates/**", "crates/a/b/c.rs"));
    assert!(glob_matches(
        "tests/shillbot*.ts",
        "tests/shillbot-lifecycle.ts"
    ));
    assert!(!glob_matches("tests/shillbot*.ts", "tests/shillbot/foo.ts"));
    assert!(glob_matches("Cargo.lock", "Cargo.lock"));

    let pats = vec!["crates/**".to_string(), "!crates/xtask/**".to_string()];
    assert!(paths_filter_matches(&pats, "crates/chain-core/src/lib.rs"));
    assert!(!paths_filter_matches(&pats, "crates/xtask/src/main.rs"));

    let sample = r#"
name: Sample
on:
  push:
    branches: [main]
    paths:
      - 'crates/chain-core/**' # inline comment
      - "Cargo.toml"
  pull_request:
    paths: ['crates/chain-core/**', 'Cargo.toml']
jobs:
  changes:
    steps:
      - uses: dorny/paths-filter@deadbeef
        with:
          filters: |
            program:
              - 'programs/coordination-game/**'
              - 'crates/chain-core/**'
"#;
    let t = parse_workflow_triggers(sample);
    assert!(t.has_push);
    assert!(t.has_pull_request);
    assert!(!t.has_schedule);
    assert_eq!(
        t.push_paths.unwrap(),
        vec!["crates/chain-core/**", "Cargo.toml"]
    );
    assert_eq!(
        t.pull_request_paths.unwrap(),
        vec!["crates/chain-core/**", "Cargo.toml"]
    );
    assert_eq!(
        parse_dorny_program_filter(sample).unwrap(),
        vec!["programs/coordination-game/**", "crates/chain-core/**"]
    );
}

#[test]
fn rust_workflows_cover_all_transitive_cargo_metadata_dependencies() {
    let root = repo_root();
    let graph = ForwardWorkspaceGraph::load(&root);
    let wf_dir = root.join(".github/workflows");

    let spec_files: BTreeSet<&str> = RUST_WORKFLOW_SPECS.iter().map(|s| s.file).collect();
    let exempt_files: BTreeSet<&str> = NON_CRATE_SCOPED_CARGO_WORKFLOWS.iter().copied().collect();

    // Exhaustive inventory: every path-filtered workflow that invokes cargo/anchor
    // against workspace crates must be classified.
    let mut unclassified = Vec::new();
    let mut wf_entries: Vec<PathBuf> = fs::read_dir(&wf_dir)
        .expect("read .github/workflows")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| matches!(p.extension().and_then(|s| s.to_str()), Some("yml" | "yaml")))
        .collect();
    wf_entries.sort();

    for path in &wf_entries {
        let fname = path.file_name().unwrap().to_string_lossy().to_string();
        let yaml = fs::read_to_string(path).expect("read workflow yaml");
        let triggers = parse_workflow_triggers(&yaml);
        if triggers.push_paths.is_none() && triggers.pull_request_paths.is_none() {
            continue;
        }
        let invoked = extract_invoked_workspace_crates(&yaml, &graph);
        if invoked.is_empty() {
            continue;
        }
        if !spec_files.contains(fname.as_str()) && !exempt_files.contains(fname.as_str()) {
            unclassified.push(format!("{fname} (invokes workspace crates: {invoked:?})"));
        }
    }
    assert!(
        unclassified.is_empty(),
        "Unclassified path-filtered Rust/Anchor workflow(s) — register in RUST_WORKFLOW_SPECS:\n  - {}",
        unclassified.join("\n  - ")
    );

    // Validate all registered Rust/Anchor workflows against cargo metadata.
    let mut all_violations = Vec::new();
    for spec in RUST_WORKFLOW_SPECS {
        let path = wf_dir.join(spec.file);
        let yaml = fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("failed reading {}: {e}", path.display()));
        all_violations.extend(validate_spec_against_workflow_yaml(spec, &yaml, &graph));
    }
    assert!(
        all_violations.is_empty(),
        "Workflow `paths:` drift vs `cargo metadata --no-deps`:\n  - {}",
        all_violations.join("\n  - ")
    );

    // Negative test 1: removing a transitive dep (`crates/chain-core/**`) from
    // coordination-game.yml must fail closed.
    let cg_spec = RUST_WORKFLOW_SPECS
        .iter()
        .find(|s| s.file == "coordination-game.yml")
        .unwrap();
    let cg_yaml = fs::read_to_string(wf_dir.join("coordination-game.yml")).unwrap();
    let drifted_cg = cg_yaml.replace("      - 'crates/chain-core/**'\n", "");
    let drifted_errs = validate_spec_against_workflow_yaml(cg_spec, &drifted_cg, &graph);
    assert!(
        drifted_errs.iter().any(|e| e.contains("chain-core")),
        "expected missing transitive dep `chain-core` to fail parity check, got: {drifted_errs:?}"
    );

    // Negative test 2: removing `crates/shillbot-chain/**` from mcp-server.yml
    // pull_request.paths only must fail closed.
    let mcp_spec = RUST_WORKFLOW_SPECS
        .iter()
        .find(|s| s.file == "mcp-server.yml")
        .unwrap();
    let mcp_yaml = fs::read_to_string(wf_dir.join("mcp-server.yml")).unwrap();
    let pr_idx = mcp_yaml.find("pull_request:").unwrap();
    let drifted_mcp = format!(
        "{}{}",
        &mcp_yaml[..pr_idx],
        mcp_yaml[pr_idx..].replacen("      - 'crates/shillbot-chain/**'\n", "", 1)
    );
    let mcp_errs = validate_spec_against_workflow_yaml(mcp_spec, &drifted_mcp, &graph);
    assert!(
        mcp_errs
            .iter()
            .any(|e| e.contains("shillbot-chain") && e.contains("pull_request")),
        "expected missing PR dep `shillbot-chain` to fail parity check, got: {mcp_errs:?}"
    );
}

#[test]
fn ci_path_map_suites_match_github_workflow_path_filters() {
    let root = repo_root();
    let manifest = load_ci_path_map(&root).expect("load policies/ci-path-map.json");
    let rev_graph = load_workspace_crate_graph(&root).expect("load reverse crate graph");
    let wf_dir = root.join(".github/workflows");

    let mut parsed_workflows: BTreeMap<String, WorkflowTriggers> = BTreeMap::new();
    for def in manifest.suites.values() {
        for wf in &def.workflows {
            parsed_workflows.entry(wf.clone()).or_insert_with(|| {
                let yaml = fs::read_to_string(wf_dir.join(wf))
                    .unwrap_or_else(|e| panic!("read .github/workflows/{wf}: {e}"));
                parse_workflow_triggers(&yaml)
            });
        }
    }

    let mut violations = Vec::new();
    for (pkg, rel_dir) in &rev_graph.crate_rel_dir {
        let probe = format!("{rel_dir}/src/lib.rs");
        let selection = select_for_files(&manifest, &rev_graph, std::slice::from_ref(&probe));
        for suite in &selection.selected_suites {
            if suite == "onboarding_devnet" {
                // Manual workflow_dispatch-only external Devnet suite (hermetic
                // localnet coverage runs via extension_programs / shillbot_program).
                continue;
            }
            let def = &manifest.suites[suite];
            let push_matched = def.workflows.iter().any(|wf| {
                parsed_workflows[wf]
                    .push_paths
                    .as_deref()
                    .is_some_and(|pats| paths_filter_matches(pats, &probe))
            });
            if !push_matched {
                violations.push(format!(
                    "crate `{pkg}` ({probe}) selects suite `{suite}` in policies/ci-path-map.json, but none of {:?} matches it on push",
                    def.workflows
                ));
            }
            // If any PR-enabled workflow in the suite matches this crate on push,
            // it must also match on pull_request (push-only E2E workflows such as
            // e2e.yml, onboarding-e2e.yml, and xchain-localnet.yml intentionally
            // omit pull_request triggers).
            let matched_by_pr_workflow_on_push = def.workflows.iter().any(|wf| {
                let t = &parsed_workflows[wf];
                t.has_pull_request
                    && t.push_paths
                        .as_deref()
                        .is_some_and(|pats| paths_filter_matches(pats, &probe))
            });
            if matched_by_pr_workflow_on_push {
                let pr_matched = def.workflows.iter().any(|wf| {
                    parsed_workflows[wf]
                        .pull_request_paths
                        .as_deref()
                        .is_some_and(|pats| paths_filter_matches(pats, &probe))
                });
                if !pr_matched {
                    violations.push(format!(
                        "crate `{pkg}` ({probe}) matches a PR-enabled workflow in suite `{suite}` on push, but none of {:?} matches it on pull_request",
                        def.workflows
                    ));
                }
            }
        }
    }

    assert!(
        violations.is_empty(),
        "Drift between policies/ci-path-map.json and .github/workflows/*.yml:\n  - {}",
        violations.join("\n  - ")
    );
}

#[test]
fn wave_a_security_and_trigger_invariants() {
    let root = repo_root();
    let wf_dir = root.join(".github/workflows");

    // 1. P0 keypair isolation in onboarding-e2e.yml: NEVER reference Mainnet
    //    SOLANA_DEPLOY_KEYPAIR; fail closed on DEVNET_ONBOARDING_E2E_KEYPAIR; no cron.
    let onboarding_raw =
        fs::read_to_string(wf_dir.join("onboarding-e2e.yml")).expect("read onboarding-e2e.yml");
    let onboarding_code = strip_yaml_comments(&onboarding_raw);
    assert!(
        !onboarding_code.contains("SOLANA_DEPLOY_KEYPAIR"),
        "onboarding-e2e.yml must NEVER use Mainnet SOLANA_DEPLOY_KEYPAIR"
    );
    assert!(
        onboarding_code.contains("secrets.DEVNET_ONBOARDING_E2E_KEYPAIR"),
        "onboarding-e2e.yml must use dedicated secrets.DEVNET_ONBOARDING_E2E_KEYPAIR"
    );
    assert!(
        onboarding_code.contains("if [ -z \"${DEVNET_ONBOARDING_E2E_KEYPAIR}\" ]"),
        "onboarding-e2e.yml must fail closed when DEVNET_ONBOARDING_E2E_KEYPAIR is unset"
    );
    let onboarding_triggers = parse_workflow_triggers(&onboarding_raw);
    assert!(
        !onboarding_triggers.has_schedule,
        "onboarding-e2e.yml must not carry a redundant weekly cron schedule"
    );

    // 2. Unused standalone Docker build/push removed from mcp-server.yml while
    //    preserving sandbox-and-isolation and test-and-lint jobs.
    let mcp_raw = fs::read_to_string(wf_dir.join("mcp-server.yml")).expect("read mcp-server.yml");
    let mcp_code = strip_yaml_comments(&mcp_raw);
    assert!(
        !mcp_code.contains("docker/build-push-action")
            && !mcp_code.contains("backend/mcp-server"),
        "mcp-server.yml must not build or push the unused standalone backend/mcp-server Docker image"
    );
    assert!(
        mcp_code.contains("\n  sandbox-and-isolation:") && mcp_code.contains("\n  test-and-lint:"),
        "mcp-server.yml must preserve sandbox-and-isolation and test-and-lint jobs"
    );

    // 3. Zero E2E workflows on pull_request & zero automatic external-Devnet push triggers:
    //    - xchain-localnet.yml (hermetic localnet) runs on path-filtered push (main) + workflow_dispatch.
    //    - e2e.yml & onboarding-e2e.yml (external Devnet RPC) are manual workflow_dispatch-only.
    let xchain_raw =
        fs::read_to_string(wf_dir.join("xchain-localnet.yml")).expect("read xchain-localnet.yml");
    let xchain_triggers = parse_workflow_triggers(&xchain_raw);
    assert!(
        xchain_triggers.has_push && xchain_triggers.push_paths.is_some(),
        "xchain-localnet.yml must keep path-filtered push trigger on main"
    );
    assert!(
        !xchain_triggers.has_pull_request && xchain_triggers.pull_request_paths.is_none(),
        "xchain-localnet.yml must NOT trigger on pull_request"
    );

    for devnet_wf in ["e2e.yml", "onboarding-e2e.yml"] {
        let raw = fs::read_to_string(wf_dir.join(devnet_wf))
            .unwrap_or_else(|e| panic!("read {devnet_wf}: {e}"));
        let triggers = parse_workflow_triggers(&raw);
        assert!(
            !triggers.has_push && triggers.push_paths.is_none(),
            "{devnet_wf} must be manual workflow_dispatch-only (zero external Devnet push triggers)"
        );
        assert!(
            !triggers.has_pull_request && triggers.pull_request_paths.is_none(),
            "{devnet_wf} must NOT trigger on pull_request"
        );
        assert!(
            !triggers.has_schedule,
            "{devnet_wf} must NOT run on cron schedule"
        );
    }

    // 4. Scoped policies filter in evm-ci.yml: policies/bounty-scope.json must NOT
    //    trigger EVM Contracts, while EVM-relevant policy files MUST still match.
    let evm_raw = fs::read_to_string(wf_dir.join("evm-ci.yml")).expect("read evm-ci.yml");
    let evm_triggers = parse_workflow_triggers(&evm_raw);
    for (label, pats) in [
        (
            "push",
            evm_triggers.push_paths.as_deref().expect("evm push paths"),
        ),
        (
            "pull_request",
            evm_triggers
                .pull_request_paths
                .as_deref()
                .expect("evm pr paths"),
        ),
    ] {
        assert!(
            !paths_filter_matches(pats, "policies/bounty-scope.json"),
            "evm-ci.yml {label}.paths must NOT trigger on policies/bounty-scope.json"
        );
        for required_policy in [
            "policies/platform-constants.json",
            "policies/toolchains.json",
            "policies/security-floors.json",
            "policies/onchain-action-policy-v1.json",
            "policies/lean-attester-policy-v8.json",
        ] {
            assert!(
                paths_filter_matches(pats, required_policy),
                "evm-ci.yml {label}.paths must still trigger on {required_policy}"
            );
        }
    }
}
