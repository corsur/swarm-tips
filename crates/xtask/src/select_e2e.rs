//! Impact-graph CI/E2E suite selector (`cargo xtask select-e2e`) backed by the
//! canonical exhaustive manifest `policies/ci-path-map.json` and automatic
//! transitive reverse-dependency resolution from `cargo metadata --no-deps --offline`.
//!
//! Design invariants:
//! 1. **Compile/CI-time fail-closed exhaustiveness:** Every `programs/*`,
//!    `crates/*`, `services/*`, `evm/*` (including every `evm/src/*` and
//!    `evm/src/base/*` contract), `sdk/*` (including every 2nd-level
//!    `sdk/client/src/*` feature vertical), `examples/*`, `proofs/*` (including
//!    `proofs/SoftwareFV/*`), `policies/*`, `scripts/*` (including every
//!    `scripts/e2e/*`), `tests/*` (including `tests/fixtures/*` and
//!    `tests/helpers/*`), `.github/workflows/*`, root files, and Cargo workspace
//!    member MUST be explicitly mapped in `policies/ci-path-map.json`.
//! 2. **Runtime fail-open safety:** Unreachable `--base` SHAs, shallow clones,
//!    missing merge-base, or unexpected/unmapped changed paths fail open to every
//!    canonical suite (never silently skipping CI/localnet verification).
//! 3. **Automatic Cargo transitive reverse-dependency resolution:** Editing any
//!    shared crate propagates automatically across workspace normal/build
//!    reverse dependents derived from `cargo metadata --no-deps --offline`.

use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const CI_PATH_MAP_REL_PATH: &str = "policies/ci-path-map.json";

/// Canonical deterministic suite order matching `--github-output` keys.
pub const CANONICAL_SUITES: &[&str] = &[
    "shillbot_program",
    "coordination_game",
    "evm_anvil",
    "xchain_dual",
    "extension_programs",
    "mcp_server",
    "sdk_client",
    "neuralese",
    "lean_catalog",
    "aeneas_verity",
    "vow_verifier_py",
    "onboarding_devnet",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SuiteDef {
    pub workflows: Vec<String>,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PathRule {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exact: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix: Option<String>,
    #[serde(rename = "crate", default, skip_serializing_if = "Option::is_none")]
    pub crate_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suites: Option<Vec<String>>,
    #[serde(default)]
    pub fan_out_all: bool,
    #[serde(default)]
    pub ignore: bool,
}

impl PathRule {
    fn matches_path(&self, path: &str) -> Option<(bool, usize)> {
        if let Some(exact) = &self.exact {
            if path == exact {
                return Some((true, exact.len()));
            }
        }
        if let Some(prefix) = &self.prefix {
            if path.starts_with(prefix) {
                return Some((false, prefix.len()));
            }
        }
        None
    }

    fn matcher_label(&self) -> String {
        match (&self.exact, &self.prefix) {
            (Some(e), None) => format!("exact:{e}"),
            (None, Some(p)) => format!("prefix:{p}"),
            (Some(e), Some(p)) => format!("exact:{e}+prefix:{p}"),
            (None, None) => "<empty-matcher>".to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CiPathMap {
    pub version: u32,
    pub repo: String,
    pub suites: BTreeMap<String, SuiteDef>,
    pub crate_suites: BTreeMap<String, Vec<String>>,
    pub path_rules: Vec<PathRule>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceCrateGraph {
    /// Workspace package name -> relative directory (e.g. `"xchain-core"` -> `"crates/xchain-core"`).
    pub crate_rel_dir: BTreeMap<String, String>,
    /// Dependency workspace package name -> direct reverse-dependent workspace package names
    /// (normal & build dependencies only; dev-dependencies excluded).
    pub reverse_deps: BTreeMap<String, BTreeSet<String>>,
}

impl WorkspaceCrateGraph {
    /// Compute the starting package plus all transitive reverse dependents in the
    /// Cargo workspace (normal and build dependencies).
    pub fn affected_crates(&self, start_pkg: &str) -> BTreeSet<String> {
        let mut visited = BTreeSet::new();
        let mut queue = VecDeque::new();
        visited.insert(start_pkg.to_string());
        queue.push_back(start_pkg.to_string());

        while let Some(pkg) = queue.pop_front() {
            if let Some(dependents) = self.reverse_deps.get(&pkg) {
                for dependent in dependents {
                    if visited.insert(dependent.clone()) {
                        queue.push_back(dependent.clone());
                    }
                }
            }
        }
        visited
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelectionResult {
    pub run_any: bool,
    pub run_shillbot_program: bool,
    pub run_coordination_game: bool,
    pub run_evm_anvil: bool,
    pub run_xchain_dual: bool,
    pub run_extension_programs: bool,
    pub run_mcp_server: bool,
    pub run_sdk_client: bool,
    pub run_neuralese: bool,
    pub run_lean_catalog: bool,
    pub run_aeneas_verity: bool,
    pub run_vow_verifier_py: bool,
    pub run_onboarding_devnet: bool,
    pub matched_files_count: usize,
    pub reason: String,
    pub changed_files_count: usize,
    pub selected_suites: Vec<String>,
    pub affected_crates: Vec<String>,
    pub unmapped_files: Vec<String>,
}

struct SelectionInputs<'a> {
    selected: &'a BTreeSet<String>,
    matched_files_count: usize,
    changed_files_count: usize,
    affected_crates: &'a BTreeSet<String>,
    unmapped_files: &'a [String],
    reason: String,
}

impl SelectionResult {
    fn from_inputs(inputs: SelectionInputs<'_>) -> Self {
        let has = |suite: &str| inputs.selected.contains(suite);
        let selected_suites: Vec<String> = CANONICAL_SUITES
            .iter()
            .filter(|&&s| inputs.selected.contains(s))
            .map(|&s| s.to_string())
            .collect();
        let run_any = !selected_suites.is_empty();

        Self {
            run_any,
            run_shillbot_program: has("shillbot_program"),
            run_coordination_game: has("coordination_game"),
            run_evm_anvil: has("evm_anvil"),
            run_xchain_dual: has("xchain_dual"),
            run_extension_programs: has("extension_programs"),
            run_mcp_server: has("mcp_server"),
            run_sdk_client: has("sdk_client"),
            run_neuralese: has("neuralese"),
            run_lean_catalog: has("lean_catalog"),
            run_aeneas_verity: has("aeneas_verity"),
            run_vow_verifier_py: has("vow_verifier_py"),
            run_onboarding_devnet: has("onboarding_devnet"),
            matched_files_count: inputs.matched_files_count,
            reason: inputs.reason,
            changed_files_count: inputs.changed_files_count,
            selected_suites,
            affected_crates: inputs.affected_crates.iter().cloned().collect(),
            unmapped_files: inputs.unmapped_files.to_vec(),
        }
    }

    pub fn to_github_output_lines(&self) -> String {
        let safe_reason = self.reason.replace(['\r', '\n'], " ");
        format!(
            "run_any={}\n\
             run_shillbot_program={}\n\
             run_coordination_game={}\n\
             run_evm_anvil={}\n\
             run_xchain_dual={}\n\
             run_extension_programs={}\n\
             run_mcp_server={}\n\
             run_sdk_client={}\n\
             run_neuralese={}\n\
             run_lean_catalog={}\n\
             run_aeneas_verity={}\n\
             run_vow_verifier_py={}\n\
             run_onboarding_devnet={}\n\
             matched_files_count={}\n\
             reason={}\n",
            self.run_any,
            self.run_shillbot_program,
            self.run_coordination_game,
            self.run_evm_anvil,
            self.run_xchain_dual,
            self.run_extension_programs,
            self.run_mcp_server,
            self.run_sdk_client,
            self.run_neuralese,
            self.run_lean_catalog,
            self.run_aeneas_verity,
            self.run_vow_verifier_py,
            self.run_onboarding_devnet,
            self.matched_files_count,
            safe_reason
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectE2eArgs {
    pub base: Option<String>,
    pub head: String,
    pub files: Option<Vec<String>>,
    pub all: bool,
    pub check: bool,
    pub github_output: Option<PathBuf>,
    pub json: bool,
}

pub fn normalize_rel_path(raw: &str) -> String {
    let replaced = raw.trim().replace('\\', "/");
    let stripped = replaced
        .strip_prefix("./")
        .unwrap_or(&replaced)
        .trim_start_matches('/');
    stripped.to_string()
}

pub fn load_ci_path_map(repo_root: &Path) -> Result<CiPathMap> {
    let path = repo_root.join(CI_PATH_MAP_REL_PATH);
    let raw =
        fs::read_to_string(&path).with_context(|| format!("failed to read {}", path.display()))?;
    serde_json::from_str(&raw).with_context(|| format!("failed to parse {}", path.display()))
}

pub fn load_workspace_crate_graph(repo_root: &Path) -> Result<WorkspaceCrateGraph> {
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
        .with_context(|| format!("failed to invoke `{cargo_bin} metadata`"))?;
    ensure!(
        output.status.success(),
        "`cargo metadata --no-deps --offline` failed: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );

    let doc: Value =
        serde_json::from_slice(&output.stdout).context("failed to parse `cargo metadata` JSON")?;
    let packages = doc
        .get("packages")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow::anyhow!("missing `packages` array in cargo metadata"))?;

    let canon_root = fs::canonicalize(repo_root).unwrap_or_else(|_| repo_root.to_path_buf());
    let mut crate_rel_dir: BTreeMap<String, String> = BTreeMap::new();
    let mut raw_deps: Vec<(String, Vec<String>)> = Vec::new();

    for pkg in packages {
        let name = pkg
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow::anyhow!("workspace package missing `name`"))?
            .to_string();
        let manifest_path = pkg
            .get("manifest_path")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow::anyhow!("workspace package `{name}` missing `manifest_path`"))?;
        let pkg_dir = Path::new(manifest_path).parent().ok_or_else(|| {
            anyhow::anyhow!("invalid manifest_path for `{name}`: {manifest_path}")
        })?;
        let canon_pkg_dir = fs::canonicalize(pkg_dir).unwrap_or_else(|_| pkg_dir.to_path_buf());
        let rel_dir = canon_pkg_dir
            .strip_prefix(&canon_root)
            .or_else(|_| pkg_dir.strip_prefix(repo_root))
            .map_err(|_| {
                anyhow::anyhow!(
                    "package `{name}` dir {} is outside workspace root {}",
                    pkg_dir.display(),
                    repo_root.display()
                )
            })?
            .to_string_lossy()
            .replace('\\', "/");

        crate_rel_dir.insert(name.clone(), rel_dir);

        let mut ws_deps = Vec::new();
        if let Some(deps) = pkg.get("dependencies").and_then(Value::as_array) {
            for dep in deps {
                let kind = dep.get("kind").and_then(Value::as_str);
                if kind == Some("dev") {
                    continue;
                }
                if dep.get("path").and_then(Value::as_str).is_some() {
                    if let Some(dep_name) = dep.get("name").and_then(Value::as_str) {
                        ws_deps.push(dep_name.to_string());
                    }
                }
            }
        }
        raw_deps.push((name, ws_deps));
    }

    let mut reverse_deps: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for pkg_name in crate_rel_dir.keys() {
        reverse_deps.entry(pkg_name.clone()).or_default();
    }
    for (dependent, deps) in raw_deps {
        for dep_name in deps {
            if crate_rel_dir.contains_key(&dep_name) {
                reverse_deps
                    .entry(dep_name)
                    .or_default()
                    .insert(dependent.clone());
            }
        }
    }

    Ok(WorkspaceCrateGraph {
        crate_rel_dir,
        reverse_deps,
    })
}

fn find_best_rule<'a>(rules: &'a [PathRule], rel_path: &str) -> Option<&'a PathRule> {
    let mut best: Option<(&'a PathRule, bool, usize)> = None;
    for rule in rules {
        if let Some((is_exact, len)) = rule.matches_path(rel_path) {
            let replace = match best {
                None => true,
                Some((_, best_exact, best_len)) => {
                    (is_exact && !best_exact) || (is_exact == best_exact && len > best_len)
                }
            };
            if replace {
                best = Some((rule, is_exact, len));
            }
        }
    }
    best.map(|(rule, _, _)| rule)
}

fn validate_rule_list(
    rules: &[PathRule],
    valid_suites: &BTreeSet<&str>,
    crate_graph: &WorkspaceCrateGraph,
    crate_suites: &BTreeMap<String, Vec<String>>,
    repo_root: &Path,
) -> Result<()> {
    let mut seen_exact = BTreeSet::new();
    let mut seen_prefix = BTreeSet::new();

    for rule in rules {
        let matcher_count = usize::from(rule.exact.is_some()) + usize::from(rule.prefix.is_some());
        ensure!(
            matcher_count == 1,
            "path_rules: rule `{}` must set exactly one of `exact` or `prefix`",
            rule.matcher_label()
        );

        if let Some(exact) = &rule.exact {
            ensure!(
                !exact.is_empty()
                    && !exact.starts_with('/')
                    && !exact.ends_with('/')
                    && !exact.contains("..")
                    && !exact.contains('\\'),
                "path_rules: invalid exact matcher `{exact}`"
            );
            ensure!(
                seen_exact.insert(exact.clone()),
                "path_rules: duplicate exact matcher `{exact}`"
            );
            ensure!(
                repo_root.join(exact).is_file(),
                "path_rules: exact rule `{exact}` does not refer to an existing file"
            );
        }

        if let Some(prefix) = &rule.prefix {
            ensure!(
                !prefix.is_empty()
                    && !prefix.starts_with('/')
                    && prefix.ends_with('/')
                    && !prefix.contains("..")
                    && !prefix.contains('\\'),
                "path_rules: invalid prefix matcher `{prefix}` (must end with '/')"
            );
            ensure!(
                seen_prefix.insert(prefix.clone()),
                "path_rules: duplicate prefix matcher `{prefix}`"
            );
            let dir_rel = prefix.trim_end_matches('/');
            ensure!(
                repo_root.join(dir_rel).is_dir(),
                "path_rules: prefix rule `{prefix}` does not refer to an existing directory"
            );
        }

        let action_count = usize::from(rule.crate_name.is_some())
            + usize::from(rule.suites.is_some())
            + usize::from(rule.fan_out_all)
            + usize::from(rule.ignore);
        ensure!(
            action_count == 1,
            "path_rules: rule `{}` must set exactly one action (`crate`, `suites`, `fan_out_all`, or `ignore`)",
            rule.matcher_label()
        );

        if let Some(crate_name) = &rule.crate_name {
            ensure!(
                crate_suites.contains_key(crate_name),
                "path_rules: rule `{}` references unknown crate `{crate_name}` (not in crate_suites)",
                rule.matcher_label()
            );
            let expected_dir = crate_graph.crate_rel_dir.get(crate_name).ok_or_else(|| {
                anyhow::anyhow!(
                    "path_rules: rule `{}` references `{crate_name}` missing from cargo metadata",
                    rule.matcher_label()
                )
            })?;
            let expected_prefix = format!("{expected_dir}/");
            ensure!(
                rule.prefix.as_deref() == Some(expected_prefix.as_str()),
                "path_rules: crate rule for `{crate_name}` must use prefix `{expected_prefix}`, got `{}`",
                rule.matcher_label()
            );
        }

        if let Some(suites) = &rule.suites {
            ensure!(
                !suites.is_empty(),
                "path_rules: rule `{}` has empty `suites` array (use `ignore: true` instead)",
                rule.matcher_label()
            );
            let mut seen_suites = BTreeSet::new();
            for suite in suites {
                ensure!(
                    valid_suites.contains(suite.as_str()),
                    "path_rules: rule `{}` references unknown suite `{suite}`",
                    rule.matcher_label()
                );
                ensure!(
                    seen_suites.insert(suite.as_str()),
                    "path_rules: rule `{}` lists duplicate suite `{suite}`",
                    rule.matcher_label()
                );
            }
        }
    }

    Ok(())
}

fn sorted_dir_entries(dir: &Path) -> Result<Vec<fs::DirEntry>> {
    let mut items: Vec<_> = fs::read_dir(dir)
        .with_context(|| format!("failed reading {}", dir.display()))?
        .collect::<std::io::Result<Vec<_>>>()
        .with_context(|| format!("failed iterating {}", dir.display()))?;
    items.sort_by_key(|e| e.file_name());
    Ok(items)
}

fn walk_files_rel(repo_root: &Path, rel_dir: &str, skip_dirs: &[&str], out: &mut Vec<String>) {
    let dir = repo_root.join(rel_dir);
    let Ok(entries) = fs::read_dir(&dir) else {
        return;
    };
    let mut items: Vec<_> = entries.flatten().collect();
    items.sort_by_key(|e| e.file_name());
    for entry in items {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == ".DS_Store" {
            continue;
        }
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        let child_rel = if rel_dir.is_empty() {
            name.clone()
        } else {
            format!("{rel_dir}/{name}")
        };
        if ft.is_dir() {
            if skip_dirs.contains(&name.as_str()) {
                continue;
            }
            walk_files_rel(repo_root, &child_rel, skip_dirs, out);
        } else if ft.is_file() {
            out.push(child_rel);
        }
    }
}

pub fn validate_ci_path_map(
    repo_root: &Path,
    manifest: &CiPathMap,
    crate_graph: &WorkspaceCrateGraph,
) -> Result<()> {
    ensure!(
        manifest.version == 1,
        "{CI_PATH_MAP_REL_PATH} version must be 1, got {}",
        manifest.version
    );
    ensure!(
        manifest.repo == "swarm-tips",
        "{CI_PATH_MAP_REL_PATH} repo must be \"swarm-tips\", got {:?}",
        manifest.repo
    );

    // 1. Validate canonical suites set and verify each suite's workflow references exist.
    let canonical_set: BTreeSet<&str> = CANONICAL_SUITES.iter().copied().collect();
    let declared_set: BTreeSet<&str> = manifest.suites.keys().map(String::as_str).collect();
    if declared_set != canonical_set {
        let missing: Vec<_> = canonical_set.difference(&declared_set).copied().collect();
        let extra: Vec<_> = declared_set.difference(&canonical_set).copied().collect();
        bail!(
            "{CI_PATH_MAP_REL_PATH} suites mismatch canonical set (missing={missing:?}, extra={extra:?})"
        );
    }
    let workflows_dir = repo_root.join(".github/workflows");
    for (suite, def) in &manifest.suites {
        ensure!(
            !def.description.trim().is_empty(),
            "{CI_PATH_MAP_REL_PATH}: suite `{suite}` must have a non-empty description"
        );
        ensure!(
            !def.workflows.is_empty(),
            "{CI_PATH_MAP_REL_PATH}: suite `{suite}` must list at least one workflow"
        );
        for wf in &def.workflows {
            ensure!(
                workflows_dir.join(wf).is_file(),
                "{CI_PATH_MAP_REL_PATH}: suite `{suite}` references missing workflow .github/workflows/{wf}"
            );
        }
    }

    // 2. Validate crate_suites against cargo metadata workspace packages.
    for pkg_name in crate_graph.crate_rel_dir.keys() {
        ensure!(
            manifest.crate_suites.contains_key(pkg_name),
            "{CI_PATH_MAP_REL_PATH}: workspace crate `{pkg_name}` (from cargo metadata) is missing from `crate_suites`"
        );
    }
    for (pkg_name, suites) in &manifest.crate_suites {
        ensure!(
            crate_graph.crate_rel_dir.contains_key(pkg_name),
            "{CI_PATH_MAP_REL_PATH}: `crate_suites` entry `{pkg_name}` does not exist in cargo metadata"
        );
        let mut seen = BTreeSet::new();
        for suite in suites {
            ensure!(
                canonical_set.contains(suite.as_str()),
                "{CI_PATH_MAP_REL_PATH}: crate_suites[`{pkg_name}`] references unknown suite `{suite}`"
            );
            ensure!(
                seen.insert(suite.as_str()),
                "{CI_PATH_MAP_REL_PATH}: crate_suites[`{pkg_name}`] has duplicate suite `{suite}`"
            );
        }
    }

    // 3. Reject overly broad catch-all prefixes that would mask newly added files/components.
    const FORBIDDEN_CATCHALL_PREFIXES: &[&str] = &[
        "programs/",
        "crates/",
        "services/",
        "evm/",
        "evm/src/",
        "evm/src/base/",
        "sdk/",
        "sdk/client/src/",
        "examples/",
        "proofs/",
        "proofs/SoftwareFV/",
        "policies/",
        "scripts/",
        "scripts/e2e/",
        "tests/",
        "tests/fixtures/",
        "tests/helpers/",
        ".github/",
        ".github/workflows/",
    ];
    for rule in &manifest.path_rules {
        if let Some(prefix) = &rule.prefix {
            if FORBIDDEN_CATCHALL_PREFIXES.contains(&prefix.as_str()) {
                bail!(
                    "{CI_PATH_MAP_REL_PATH}: overly broad catch-all prefix `{prefix}` is forbidden (map each entry explicitly so new programs/crates/contracts/tests/workflows fail exhaustiveness)"
                );
            }
        }
    }

    // 4. Structural rule validation for path_rules.
    validate_rule_list(
        &manifest.path_rules,
        &canonical_set,
        crate_graph,
        &manifest.crate_suites,
        repo_root,
    )?;

    // 5. Verify every Cargo workspace member has a dedicated `crate` rule in path_rules.
    for (pkg_name, rel_dir) in &crate_graph.crate_rel_dir {
        let expected_prefix = format!("{rel_dir}/");
        let has_crate_rule = manifest.path_rules.iter().any(|r| {
            r.prefix.as_deref() == Some(expected_prefix.as_str())
                && r.crate_name.as_deref() == Some(pkg_name.as_str())
        });
        ensure!(
            has_crate_rule,
            "{CI_PATH_MAP_REL_PATH}: workspace crate `{pkg_name}` ({expected_prefix}) is missing its `crate` rule in `path_rules`"
        );
    }

    // 6. Exhaustiveness walk across the live repository layout.
    let mut unmapped = Vec::new();
    let has_exact_rule = |rel: &str| {
        manifest
            .path_rules
            .iter()
            .any(|r| r.exact.as_deref() == Some(rel))
    };
    let has_prefix_rule = |prefix: &str| {
        manifest
            .path_rules
            .iter()
            .any(|r| r.prefix.as_deref() == Some(prefix))
    };

    // 6a. Every top-level entry in programs/*, crates/*, services/*, sdk/*, examples/*.
    for dir_name in ["programs", "crates", "services", "sdk", "examples"] {
        for entry in sorted_dir_entries(&repo_root.join(dir_name))? {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || name == "node_modules" || name == "target" {
                continue;
            }
            let ft = entry.file_type()?;
            let probe = if ft.is_dir() {
                format!("{dir_name}/{name}/__probe__")
            } else if ft.is_file() {
                format!("{dir_name}/{name}")
            } else {
                continue;
            };
            if find_best_rule(&manifest.path_rules, &probe).is_none() {
                unmapped.push(format!("{dir_name}/{name}"));
            }
        }
    }

    // 6b. Every 2nd-level feature directory under sdk/client/src/* must have its own prefix rule.
    for entry in sorted_dir_entries(&repo_root.join("sdk/client/src"))? {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || name == "node_modules" {
            continue;
        }
        if entry.file_type()?.is_dir() {
            let expected_prefix = format!("sdk/client/src/{name}/");
            if !has_prefix_rule(&expected_prefix) {
                unmapped.push(expected_prefix);
            }
        }
    }

    // 6c. Every evm/* top-level entry (skipping build caches) AND every file under evm/src/** (exact).
    for entry in sorted_dir_entries(&repo_root.join("evm"))? {
        let name = entry.file_name().to_string_lossy().into_owned();
        if matches!(
            name.as_str(),
            ".DS_Store" | "out" | "cache" | "broadcast" | "src"
        ) {
            continue;
        }
        let ft = entry.file_type()?;
        let probe = if ft.is_dir() {
            format!("evm/{name}/__probe__")
        } else if ft.is_file() {
            format!("evm/{name}")
        } else {
            continue;
        };
        if find_best_rule(&manifest.path_rules, &probe).is_none() {
            unmapped.push(format!("evm/{name}"));
        }
    }
    let mut evm_src_files = Vec::new();
    walk_files_rel(repo_root, "evm/src", &[], &mut evm_src_files);
    for rel in evm_src_files {
        if !has_exact_rule(&rel) {
            unmapped.push(rel);
        }
    }

    // 6d. Every proofs/* top-level entry AND every proofs/SoftwareFV/* entry.
    for entry in sorted_dir_entries(&repo_root.join("proofs"))? {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || name == "SoftwareFV" {
            continue;
        }
        let ft = entry.file_type()?;
        let probe = if ft.is_dir() {
            format!("proofs/{name}/__probe__")
        } else if ft.is_file() {
            format!("proofs/{name}")
        } else {
            continue;
        };
        if find_best_rule(&manifest.path_rules, &probe).is_none() {
            unmapped.push(format!("proofs/{name}"));
        }
    }
    for entry in sorted_dir_entries(&repo_root.join("proofs/SoftwareFV"))? {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let ft = entry.file_type()?;
        let probe = if ft.is_dir() {
            format!("proofs/SoftwareFV/{name}/__probe__")
        } else if ft.is_file() {
            format!("proofs/SoftwareFV/{name}")
        } else {
            continue;
        };
        if find_best_rule(&manifest.path_rules, &probe).is_none() {
            unmapped.push(format!("proofs/SoftwareFV/{name}"));
        }
    }

    // 6e. Every policies/* file (exact).
    let mut policy_files = Vec::new();
    walk_files_rel(repo_root, "policies", &[], &mut policy_files);
    for rel in policy_files {
        if !has_exact_rule(&rel) {
            unmapped.push(rel);
        }
    }

    // 6f. Every scripts/* top-level file/dir and every scripts/e2e/* file (exact).
    for entry in sorted_dir_entries(&repo_root.join("scripts"))? {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || name == "e2e" || name == "node_modules" {
            continue;
        }
        let ft = entry.file_type()?;
        if ft.is_file() {
            let rel = format!("scripts/{name}");
            if !has_exact_rule(&rel) {
                unmapped.push(rel);
            }
        } else if ft.is_dir() {
            let probe = format!("scripts/{name}/__probe__");
            if find_best_rule(&manifest.path_rules, &probe).is_none() {
                unmapped.push(format!("scripts/{name}/"));
            }
        }
    }
    let mut e2e_scripts = Vec::new();
    walk_files_rel(repo_root, "scripts/e2e", &[], &mut e2e_scripts);
    for rel in e2e_scripts {
        if !has_exact_rule(&rel) {
            unmapped.push(rel);
        }
    }

    // 6g. Every tests/* top-level entry (including Wave 2 anvil-evm-e2e.ts, xchain-dual-localnet.ts,
    //     solana-finalize-season.ts), tests/fixtures/* top-level entries, and tests/helpers/* files.
    for entry in sorted_dir_entries(&repo_root.join("tests"))? {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || matches!(name.as_str(), "fixtures" | "helpers" | "node_modules")
        {
            continue;
        }
        let ft = entry.file_type()?;
        if ft.is_file() {
            let rel = format!("tests/{name}");
            if !has_exact_rule(&rel) {
                unmapped.push(rel);
            }
        } else if ft.is_dir() {
            let probe = format!("tests/{name}/__probe__");
            if find_best_rule(&manifest.path_rules, &probe).is_none() {
                unmapped.push(format!("tests/{name}/"));
            }
        }
    }
    for entry in sorted_dir_entries(&repo_root.join("tests/fixtures"))? {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let ft = entry.file_type()?;
        if ft.is_file() {
            let rel = format!("tests/fixtures/{name}");
            if !has_exact_rule(&rel) {
                unmapped.push(rel);
            }
        } else if ft.is_dir() {
            let probe = format!("tests/fixtures/{name}/__probe__");
            if find_best_rule(&manifest.path_rules, &probe).is_none() {
                unmapped.push(format!("tests/fixtures/{name}/"));
            }
        }
    }
    let mut helper_files = Vec::new();
    walk_files_rel(repo_root, "tests/helpers", &[], &mut helper_files);
    for rel in helper_files {
        if !has_exact_rule(&rel) {
            unmapped.push(rel);
        }
    }

    // 6h. Every .github/workflows/* file (exact) and other .github/* entries.
    let mut workflow_files = Vec::new();
    walk_files_rel(repo_root, ".github/workflows", &[], &mut workflow_files);
    for rel in workflow_files {
        if !has_exact_rule(&rel) {
            unmapped.push(rel);
        }
    }
    for entry in sorted_dir_entries(&repo_root.join(".github"))? {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == ".DS_Store" || name == "workflows" {
            continue;
        }
        let ft = entry.file_type()?;
        let probe = if ft.is_dir() {
            format!(".github/{name}/__probe__")
        } else if ft.is_file() {
            format!(".github/{name}")
        } else {
            continue;
        };
        if find_best_rule(&manifest.path_rules, &probe).is_none() {
            unmapped.push(format!(".github/{name}"));
        }
    }

    // 6i. Every root-level file and remaining tracked top-level directory.
    for entry in sorted_dir_entries(repo_root)? {
        let name = entry.file_name().to_string_lossy().into_owned();
        if matches!(
            name.as_str(),
            ".git"
                | ".DS_Store"
                | "target"
                | "node_modules"
                | ".anchor"
                | "test-ledger"
                | "programs"
                | "crates"
                | "services"
                | "evm"
                | "sdk"
                | "examples"
                | "proofs"
                | "policies"
                | "scripts"
                | "tests"
                | ".github"
        ) {
            continue;
        }
        let ft = entry.file_type()?;
        if ft.is_symlink() {
            continue;
        }
        if ft.is_file() {
            if !has_exact_rule(&name) {
                unmapped.push(name);
            }
        } else if ft.is_dir() {
            let probe = format!("{name}/__probe__");
            if find_best_rule(&manifest.path_rules, &probe).is_none() {
                unmapped.push(format!("{name}/"));
            }
        }
    }

    ensure!(
        unmapped.is_empty(),
        "{CI_PATH_MAP_REL_PATH} is missing mappings for {} path(s):\n  - {}",
        unmapped.len(),
        unmapped.join("\n  - ")
    );

    Ok(())
}

fn build_all_suites_result(
    manifest: &CiPathMap,
    matched_files_count: usize,
    changed_files_count: usize,
    affected_crates: &BTreeSet<String>,
    unmapped_files: &[String],
    reason: String,
) -> SelectionResult {
    let all_suites: BTreeSet<String> = manifest.suites.keys().cloned().collect();
    SelectionResult::from_inputs(SelectionInputs {
        selected: &all_suites,
        matched_files_count,
        changed_files_count,
        affected_crates,
        unmapped_files,
        reason,
    })
}

pub fn select_for_files(
    manifest: &CiPathMap,
    crate_graph: &WorkspaceCrateGraph,
    changed_files: &[String],
) -> SelectionResult {
    if changed_files.is_empty() {
        let empty = BTreeSet::new();
        return SelectionResult::from_inputs(SelectionInputs {
            selected: &empty,
            matched_files_count: 0,
            changed_files_count: 0,
            affected_crates: &empty,
            unmapped_files: &[],
            reason: "no_changed_files".to_string(),
        });
    }

    let mut selected = BTreeSet::new();
    let mut affected_crates = BTreeSet::new();
    let mut unmapped_files = Vec::new();
    let mut matched_files_count = 0usize;
    let mut fan_out_all = false;
    let mut fan_out_reason: Option<String> = None;

    for raw_path in changed_files {
        let rel = normalize_rel_path(raw_path);
        if rel.is_empty() {
            continue;
        }

        match find_best_rule(&manifest.path_rules, &rel) {
            Some(rule) if rule.ignore => {}
            Some(rule) if rule.fan_out_all => {
                matched_files_count += 1;
                fan_out_all = true;
                fan_out_reason.get_or_insert_with(|| "fan_out_all_rule".to_string());
            }
            Some(rule) => {
                if let Some(crate_name) = &rule.crate_name {
                    let reached = crate_graph.affected_crates(crate_name);
                    let mut crate_added_any = false;
                    for pkg in &reached {
                        affected_crates.insert(pkg.clone());
                        if let Some(suites) = manifest.crate_suites.get(pkg) {
                            for s in suites {
                                selected.insert(s.clone());
                                crate_added_any = true;
                            }
                        }
                    }
                    if crate_added_any {
                        matched_files_count += 1;
                    }
                } else if let Some(suites) = &rule.suites {
                    matched_files_count += 1;
                    for s in suites {
                        selected.insert(s.clone());
                    }
                }
            }
            None => {
                matched_files_count += 1;
                fan_out_all = true;
                unmapped_files.push(rel);
                fan_out_reason.get_or_insert_with(|| "unmapped_path_fail_open".to_string());
            }
        }
    }

    if fan_out_all {
        return build_all_suites_result(
            manifest,
            matched_files_count,
            changed_files.len(),
            &affected_crates,
            &unmapped_files,
            fan_out_reason.unwrap_or_else(|| "fan_out_all".to_string()),
        );
    }

    let reason = if !selected.is_empty() {
        "impact_graph_matched".to_string()
    } else {
        "no_matching_suites".to_string()
    };

    SelectionResult::from_inputs(SelectionInputs {
        selected: &selected,
        matched_files_count,
        changed_files_count: changed_files.len(),
        affected_crates: &affected_crates,
        unmapped_files: &unmapped_files,
        reason,
    })
}

fn git_changed_files(repo_root: &Path, base: &str, head: &str) -> Result<Vec<String>> {
    ensure!(
        !base.trim().is_empty() && !head.trim().is_empty(),
        "empty git ref"
    );

    let verify_base = Command::new("git")
        .arg("-C")
        .arg(repo_root)
        .args([
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{base}^{{commit}}"),
        ])
        .output()
        .context("failed to run git rev-parse base")?;
    ensure!(
        verify_base.status.success(),
        "base ref `{base}` is unreachable"
    );

    let verify_head = Command::new("git")
        .arg("-C")
        .arg(repo_root)
        .args([
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{head}^{{commit}}"),
        ])
        .output()
        .context("failed to run git rev-parse head")?;
    ensure!(
        verify_head.status.success(),
        "head ref `{head}` is unreachable"
    );

    let merge_base = Command::new("git")
        .arg("-C")
        .arg(repo_root)
        .args(["merge-base", base, head])
        .output()
        .context("failed to run git merge-base")?;
    ensure!(
        merge_base.status.success(),
        "no merge-base between `{base}` and `{head}` (shallow clone or unrelated histories)"
    );

    let diff_range = format!("{base}...{head}");
    let diff = Command::new("git")
        .arg("-C")
        .arg(repo_root)
        .args(["diff", "--name-only", &diff_range])
        .output()
        .context("failed to run git diff")?;
    ensure!(
        diff.status.success(),
        "git diff {diff_range} failed: {}",
        String::from_utf8_lossy(&diff.stderr).trim()
    );

    let files = String::from_utf8_lossy(&diff.stdout)
        .lines()
        .map(normalize_rel_path)
        .filter(|l| !l.is_empty())
        .collect();
    Ok(files)
}

pub fn execute_select_e2e(repo_root: &Path, args: &SelectE2eArgs) -> Result<SelectionResult> {
    let manifest = load_ci_path_map(repo_root)?;
    let crate_graph = load_workspace_crate_graph(repo_root)?;

    if args.all {
        return Ok(build_all_suites_result(
            &manifest,
            0,
            0,
            &BTreeSet::new(),
            &[],
            "forced_all".to_string(),
        ));
    }

    if let Some(files) = &args.files {
        return Ok(select_for_files(&manifest, &crate_graph, files));
    }

    let Some(base) = args.base.as_deref().filter(|s| !s.trim().is_empty()) else {
        return Ok(build_all_suites_result(
            &manifest,
            0,
            0,
            &BTreeSet::new(),
            &[],
            "base_unreachable_fail_open".to_string(),
        ));
    };

    match git_changed_files(repo_root, base, &args.head) {
        Ok(changed) => Ok(select_for_files(&manifest, &crate_graph, &changed)),
        Err(err) => {
            eprintln!("WARN: select-e2e failing open ({err:#})");
            Ok(build_all_suites_result(
                &manifest,
                0,
                0,
                &BTreeSet::new(),
                &[],
                "base_unreachable_fail_open".to_string(),
            ))
        }
    }
}

const SELECT_E2E_USAGE: &str = "\
Usage: cargo xtask select-e2e [options]

Options:
  --base <sha>           Git base commit/ref (fails open if unreachable)
  --head <sha>           Git head commit/ref (default: HEAD)
  --files <path>...      Explicit changed file path(s) (bypasses git diff)
  --all                  Force all canonical suites enabled
  --check                Validate policies/ci-path-map.json exhaustiveness against repo & cargo metadata
  --github-output <path> Append deterministic key=value outputs to file
  --json                 Print structured JSON selection result to stdout";

pub fn parse_args(args: &[String]) -> Result<Option<SelectE2eArgs>> {
    let mut base: Option<String> = None;
    let mut head = "HEAD".to_string();
    let mut files: Option<Vec<String>> = None;
    let mut all = false;
    let mut check = false;
    let mut github_output: Option<PathBuf> = None;
    let mut json = false;

    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        match arg {
            "-h" | "--help" | "help" => return Ok(None),
            "--base" => {
                i += 1;
                let val = args.get(i).ok_or_else(|| {
                    anyhow::anyhow!("missing value for --base\n\n{SELECT_E2E_USAGE}")
                })?;
                base = Some(val.clone());
            }
            s if s.starts_with("--base=") => {
                base = Some(s["--base=".len()..].to_string());
            }
            "--head" => {
                i += 1;
                let val = args.get(i).ok_or_else(|| {
                    anyhow::anyhow!("missing value for --head\n\n{SELECT_E2E_USAGE}")
                })?;
                head = val.clone();
            }
            s if s.starts_with("--head=") => {
                head = s["--head=".len()..].to_string();
            }
            "--files" => {
                let list = files.get_or_insert_with(Vec::new);
                let mut collected = 0usize;
                while let Some(next) = args.get(i + 1) {
                    if next.starts_with("--") {
                        break;
                    }
                    i += 1;
                    list.push(next.clone());
                    collected += 1;
                }
                ensure!(
                    collected > 0,
                    "missing path value(s) after --files\n\n{SELECT_E2E_USAGE}"
                );
            }
            s if s.starts_with("--files=") => {
                let raw = &s["--files=".len()..];
                let list = files.get_or_insert_with(Vec::new);
                for part in raw.split(',').map(str::trim).filter(|p| !p.is_empty()) {
                    list.push(part.to_string());
                }
            }
            "--all" => {
                all = true;
            }
            "--check" => {
                check = true;
            }
            "--github-output" => {
                i += 1;
                let val = args.get(i).ok_or_else(|| {
                    anyhow::anyhow!("missing value for --github-output\n\n{SELECT_E2E_USAGE}")
                })?;
                github_output = Some(PathBuf::from(val));
            }
            s if s.starts_with("--github-output=") => {
                github_output = Some(PathBuf::from(&s["--github-output=".len()..]));
            }
            "--json" => {
                json = true;
            }
            other => bail!("unknown argument `{other}`\n\n{SELECT_E2E_USAGE}"),
        }
        i += 1;
    }

    Ok(Some(SelectE2eArgs {
        base,
        head,
        files,
        all,
        check,
        github_output,
        json,
    }))
}

pub fn run_cli(repo_root: &Path, args: &[String]) -> Result<()> {
    let Some(parsed) = parse_args(args)? else {
        println!("{SELECT_E2E_USAGE}");
        return Ok(());
    };

    if parsed.check {
        let manifest = load_ci_path_map(repo_root)?;
        let crate_graph = load_workspace_crate_graph(repo_root)?;
        validate_ci_path_map(repo_root, &manifest, &crate_graph)?;
        println!(
            "OK: {} ({} suites, {} crates, {} path_rules) is valid and exhaustive.",
            CI_PATH_MAP_REL_PATH,
            manifest.suites.len(),
            manifest.crate_suites.len(),
            manifest.path_rules.len(),
        );
        return Ok(());
    }

    let result = execute_select_e2e(repo_root, &parsed)?;

    if let Some(gh_out) = &parsed.github_output {
        if let Some(parent) = gh_out.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).with_context(|| {
                    format!("failed creating parent dir for {}", gh_out.display())
                })?;
            }
        }
        let mut f = OpenOptions::new()
            .create(true)
            .append(true)
            .open(gh_out)
            .with_context(|| format!("failed opening --github-output {}", gh_out.display()))?;
        f.write_all(result.to_github_output_lines().as_bytes())
            .with_context(|| format!("failed writing --github-output {}", gh_out.display()))?;
    }

    if parsed.json {
        let out =
            serde_json::to_string_pretty(&result).context("failed serializing select-e2e JSON")?;
        println!("{out}");
    } else if parsed.github_output.is_none() {
        print!("{}", result.to_github_output_lines());
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(Path::parent)
            .expect("crates/xtask lives two levels below workspace root")
            .to_path_buf()
    }

    fn load_live() -> (PathBuf, CiPathMap, WorkspaceCrateGraph) {
        let root = repo_root();
        let manifest = load_ci_path_map(&root).expect("load policies/ci-path-map.json");
        let graph = load_workspace_crate_graph(&root).expect("load cargo metadata graph");
        (root, manifest, graph)
    }

    fn run_select(
        manifest: &CiPathMap,
        graph: &WorkspaceCrateGraph,
        files: &[&str],
    ) -> SelectionResult {
        let f: Vec<String> = files.iter().map(|s| (*s).to_string()).collect();
        select_for_files(manifest, graph, &f)
    }

    #[test]
    fn ci_path_map_is_valid_and_exhaustive() {
        let (root, manifest, graph) = load_live();
        validate_ci_path_map(&root, &manifest, &graph)
            .expect("policies/ci-path-map.json must be valid and exhaustive across the repo");

        // Confirm brand-new Wave 2 E2E suites and workflow are explicitly mapped.
        for required_exact in [
            "tests/anvil-evm-e2e.ts",
            "tests/xchain-dual-localnet.ts",
            "tests/solana-finalize-season.ts",
            ".github/workflows/xchain-localnet.yml",
        ] {
            assert!(
                manifest
                    .path_rules
                    .iter()
                    .any(|r| r.exact.as_deref() == Some(required_exact)),
                "expected explicit exact rule for {required_exact}"
            );
        }

        // Negative check 1: missing Cargo workspace member in crate_suites must fail closed.
        let mut missing_crate = manifest.clone();
        missing_crate.crate_suites.remove("xchain-core");
        let err = validate_ci_path_map(&root, &missing_crate, &graph)
            .expect_err("missing workspace crate in crate_suites must fail")
            .to_string();
        assert!(err.contains("xchain-core"), "unexpected error: {err}");

        // Negative check 2: unknown suite reference must fail closed.
        let mut bad_suite = manifest.clone();
        bad_suite
            .crate_suites
            .get_mut("xchain-core")
            .unwrap()
            .push("nonexistent_suite".to_string());
        let err = validate_ci_path_map(&root, &bad_suite, &graph)
            .expect_err("unknown suite reference must fail")
            .to_string();
        assert!(err.contains("nonexistent_suite"), "unexpected error: {err}");

        // Negative check 3: overly broad catch-all prefix must fail closed.
        let mut catchall = manifest.clone();
        catchall.path_rules.push(PathRule {
            exact: None,
            prefix: Some("evm/src/".to_string()),
            crate_name: None,
            suites: Some(vec!["evm_anvil".to_string()]),
            fan_out_all: false,
            ignore: false,
        });
        let err = validate_ci_path_map(&root, &catchall, &graph)
            .expect_err("broad evm/src/ catch-all must fail")
            .to_string();
        assert!(err.contains("catch-all"), "unexpected error: {err}");

        // Negative check 4: removing an explicit workflow mapping must fail exhaustiveness.
        let mut missing_wf = manifest.clone();
        missing_wf
            .path_rules
            .retain(|r| r.exact.as_deref() != Some(".github/workflows/xchain-localnet.yml"));
        let err = validate_ci_path_map(&root, &missing_wf, &graph)
            .expect_err("unmapped workflow must fail exhaustiveness")
            .to_string();
        assert!(
            err.contains(".github/workflows/xchain-localnet.yml"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn evm_contract_isolation_shillbot_escrow_vs_cross_chain_game() {
        let (_, manifest, graph) = load_live();

        // evm/src/ShillbotEscrow.sol -> evm_anvil (+ aeneas_verity), NOT xchain_dual or coordination_game
        let escrow = run_select(&manifest, &graph, &["evm/src/ShillbotEscrow.sol"]);
        assert!(escrow.run_any);
        assert!(escrow.run_evm_anvil);
        assert!(escrow.run_aeneas_verity);
        assert!(
            !escrow.run_xchain_dual,
            "ShillbotEscrow.sol must NOT select xchain_dual"
        );
        assert!(
            !escrow.run_coordination_game,
            "ShillbotEscrow.sol must NOT select coordination_game"
        );
        assert!(
            !escrow.run_shillbot_program,
            "ShillbotEscrow.sol must NOT select Solana shillbot_program"
        );
        assert_eq!(escrow.selected_suites, vec!["evm_anvil", "aeneas_verity"]);

        // evm/src/CrossChainGame.sol -> evm_anvil + xchain_dual, NOT shillbot_program
        let xchain = run_select(&manifest, &graph, &["evm/src/CrossChainGame.sol"]);
        assert!(xchain.run_any);
        assert!(xchain.run_evm_anvil);
        assert!(xchain.run_xchain_dual);
        assert!(
            !xchain.run_shillbot_program,
            "CrossChainGame.sol must NOT select shillbot_program"
        );
        assert!(!xchain.run_coordination_game);
        assert_eq!(xchain.selected_suites, vec!["evm_anvil", "xchain_dual"]);
    }

    #[test]
    fn transitive_crate_propagation_xchain_core_swarm_comms_and_chain_core() {
        let (_, manifest, graph) = load_live();

        // crates/xchain-core/src/lib.rs -> coordination_game + xchain_dual + aeneas_verity (+ mcp_server via game-chain)
        let xchain_core = run_select(&manifest, &graph, &["crates/xchain-core/src/lib.rs"]);
        assert!(xchain_core.run_any);
        assert!(
            xchain_core.run_coordination_game,
            "xchain-core must propagate to coordination_game via programs/coordination-game"
        );
        assert!(xchain_core.run_xchain_dual);
        assert!(xchain_core.run_aeneas_verity);
        assert!(!xchain_core.run_shillbot_program);
        assert!(!xchain_core.run_evm_anvil);
        assert!(!xchain_core.run_neuralese);
        assert!(
            xchain_core
                .affected_crates
                .contains(&"coordination-game".to_string()),
            "affected_crates must include coordination-game: {:?}",
            xchain_core.affected_crates
        );

        // crates/swarm-comms/src/lib.rs -> neuralese + mcp_server, NOT evm_anvil
        let swarm_comms = run_select(&manifest, &graph, &["crates/swarm-comms/src/lib.rs"]);
        assert!(swarm_comms.run_any);
        assert!(swarm_comms.run_neuralese);
        assert!(
            swarm_comms.run_mcp_server,
            "swarm-comms must propagate to mcp_server via cargo metadata"
        );
        assert!(
            !swarm_comms.run_evm_anvil,
            "swarm-comms must NOT select evm_anvil"
        );
        assert!(!swarm_comms.run_coordination_game);
        assert!(!swarm_comms.run_shillbot_program);
        assert_eq!(swarm_comms.selected_suites, vec!["mcp_server", "neuralese"]);

        // crates/chain-core/src/lib.rs -> fans out to transitive dependents
        // (coordination_game, xchain_dual, mcp_server, evm_anvil, aeneas_verity)
        let chain_core = run_select(&manifest, &graph, &["crates/chain-core/src/lib.rs"]);
        assert!(chain_core.run_any);
        assert!(chain_core.run_coordination_game);
        assert!(chain_core.run_xchain_dual);
        assert!(chain_core.run_mcp_server);
        assert!(chain_core.run_evm_anvil);
        assert!(chain_core.run_aeneas_verity);
        assert!(!chain_core.run_neuralese);
        assert!(!chain_core.run_vow_verifier_py);
        for expected_dep in [
            "chain-core",
            "chain-registry",
            "coordination-game",
            "evm-chain",
            "game-chain",
            "mcp-server",
            "reputation-indexer",
        ] {
            assert!(
                chain_core
                    .affected_crates
                    .contains(&expected_dep.to_string()),
                "chain-core affected_crates missing {expected_dep}: {:?}",
                chain_core.affected_crates
            );
        }
    }

    #[test]
    fn scripts_wave2_tests_and_docs_scoping() {
        let (_, manifest, graph) = load_live();

        // scripts/finalize-season.ts -> sdk_client + evm_anvil + coordination_game
        let finalize = run_select(&manifest, &graph, &["scripts/finalize-season.ts"]);
        assert!(finalize.run_any);
        assert!(finalize.run_sdk_client);
        assert!(finalize.run_evm_anvil);
        assert!(finalize.run_coordination_game);
        assert!(!finalize.run_shillbot_program);
        assert!(!finalize.run_xchain_dual);
        assert!(!finalize.run_mcp_server);
        assert_eq!(
            finalize.selected_suites,
            vec!["coordination_game", "evm_anvil", "sdk_client"]
        );

        // Wave 2 E2E test files map tightly to their respective suites.
        let anvil = run_select(&manifest, &graph, &["tests/anvil-evm-e2e.ts"]);
        assert_eq!(anvil.selected_suites, vec!["evm_anvil"]);

        let dual = run_select(&manifest, &graph, &["tests/xchain-dual-localnet.ts"]);
        assert_eq!(dual.selected_suites, vec!["xchain_dual"]);

        let sol_fin = run_select(&manifest, &graph, &["tests/solana-finalize-season.ts"]);
        assert_eq!(sol_fin.selected_suites, vec!["coordination_game"]);

        // README.md / docs/foo.md -> run_any=false
        let docs = run_select(&manifest, &graph, &["README.md", "docs/foo.md"]);
        assert!(!docs.run_any);
        assert_eq!(docs.matched_files_count, 0);
        assert_eq!(docs.changed_files_count, 2);
        assert!(docs.selected_suites.is_empty());
        assert_eq!(docs.reason, "no_matching_suites");

        // Exact docs override: shillbot-transaction-intent-v1.schema.json still triggers mcp_server + sdk_client
        let schema_doc = run_select(
            &manifest,
            &graph,
            &["docs/specs/shillbot-transaction-intent-v1.schema.json"],
        );
        assert_eq!(schema_doc.selected_suites, vec!["mcp_server", "sdk_client"]);
    }

    #[test]
    fn fail_open_on_unreachable_base_and_unmapped_paths() {
        let (root, manifest, graph) = load_live();

        // Unreachable --base fails open to all canonical suites.
        let unreachable_args = SelectE2eArgs {
            base: Some("deadbeefdeadbeefdeadbeefdeadbeefdeadbeef".to_string()),
            head: "HEAD".to_string(),
            files: None,
            all: false,
            check: false,
            github_output: None,
            json: false,
        };
        let fail_open = execute_select_e2e(&root, &unreachable_args).expect("fail-open succeeds");
        assert!(fail_open.run_any);
        assert_eq!(fail_open.reason, "base_unreachable_fail_open");
        assert_eq!(fail_open.selected_suites.len(), CANONICAL_SUITES.len());

        // --all forces all canonical suites on.
        let all_args = SelectE2eArgs {
            base: None,
            head: "HEAD".to_string(),
            files: None,
            all: true,
            check: false,
            github_output: None,
            json: false,
        };
        let forced = execute_select_e2e(&root, &all_args).expect("--all succeeds");
        assert!(forced.run_any);
        assert_eq!(forced.reason, "forced_all");
        assert_eq!(forced.selected_suites.len(), CANONICAL_SUITES.len());

        // Unmapped file fails open to all canonical suites and reports unmapped_files.
        let unmapped = run_select(&manifest, &graph, &["brand-new-vertical/src/lib.rs"]);
        assert!(unmapped.run_any);
        assert_eq!(unmapped.reason, "unmapped_path_fail_open");
        assert_eq!(
            unmapped.unmapped_files,
            vec!["brand-new-vertical/src/lib.rs"]
        );
        assert_eq!(unmapped.selected_suites.len(), CANONICAL_SUITES.len());
    }

    #[test]
    fn cli_parsing_and_github_output_serialization_are_deterministic() {
        let tmp_dir =
            std::env::temp_dir().join(format!("xtask-select-e2e-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&tmp_dir).expect("create tmp dir");
        let gh_out = tmp_dir.join("github_output.txt");

        let root = repo_root();
        run_cli(
            &root,
            &[
                "--files".to_string(),
                "scripts/finalize-season.ts".to_string(),
                "--github-output".to_string(),
                gh_out.display().to_string(),
            ],
        )
        .expect("run_cli with --github-output");

        let written = fs::read_to_string(&gh_out).expect("read github_output.txt");
        let _ = fs::remove_dir_all(&tmp_dir);

        let keys: Vec<&str> = written
            .lines()
            .map(|l| l.split('=').next().unwrap())
            .collect();
        assert_eq!(
            keys,
            vec![
                "run_any",
                "run_shillbot_program",
                "run_coordination_game",
                "run_evm_anvil",
                "run_xchain_dual",
                "run_extension_programs",
                "run_mcp_server",
                "run_sdk_client",
                "run_neuralese",
                "run_lean_catalog",
                "run_aeneas_verity",
                "run_vow_verifier_py",
                "run_onboarding_devnet",
                "matched_files_count",
                "reason",
            ]
        );
        assert!(written.contains("run_any=true\n"));
        assert!(written.contains("run_coordination_game=true\n"));
        assert!(written.contains("run_evm_anvil=true\n"));
        assert!(written.contains("run_sdk_client=true\n"));
        assert!(written.contains("run_shillbot_program=false\n"));
    }
}
