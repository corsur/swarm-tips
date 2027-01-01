//! Single-source E2E & test inventory guard (`policies/e2e-inventory.json`).
//!
//! Enforces four fail-closed invariants across the repository:
//! 1. **Zero silent orphan test files:** Every `.ts`, `.mts`, `.js`, `.mjs`, `.sh`
//!    file directly inside `tests/`, `tests/unit/`, `tests/live/`, and
//!    `scripts/e2e/` MUST appear in either `entries` or `helpers` (never both,
//!    and no duplicates).
//! 2. **Zero phantom entries:** Every path listed in `entries` or `helpers` MUST
//!    exist as a regular file on disk.
//! 3. **Script parity:** Every `tier == "unit"` file MUST be covered by
//!    `package.json`'s `scripts["test:unit"]`, and every `tier == "localnet_matrix"`
//!    file MUST be listed in `package.json`'s `scripts["test:matrix"]`.
//! 4. **Mainnet safety invariant:** Every `tests/live/*mainnet*.ts` file MUST have
//!    `tier == "manual_mainnet_spotcheck"` and `network_policy == "mainnet-spotcheck"`,
//!    and MUST NEVER be referenced as a `run:` command in any non-manual CI
//!    workflow (excluding `mainnet-smoke.yml` read-only checks).

use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

pub const E2E_INVENTORY_REL_PATH: &str = "policies/e2e-inventory.json";

/// Directories scanned directly (non-recursively) for zero-orphan coverage.
pub const SCANNED_TEST_DIRS: &[&str] = &["tests", "tests/unit", "tests/live", "scripts/e2e"];

/// File extensions tracked by the zero-orphan guard.
const TRACKED_EXTENSIONS: &[&str] = &["ts", "mts", "js", "mjs", "sh"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TestTier {
    Unit,
    LocalnetMatrix,
    LocalnetStandalone,
    DevnetLive,
    MainnetReadonly,
    ManualMainnetSpotcheck,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NetworkPolicy {
    Offline,
    LocalnetOnly,
    PublicTestnet,
    MainnetReadonly,
    MainnetSpotcheck,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HelperEntry {
    pub path: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InventoryEntry {
    pub path: String,
    pub tier: TestTier,
    pub network_policy: NetworkPolicy,
    pub command: String,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct E2eInventory {
    pub version: u32,
    pub repo: String,
    pub helpers: Vec<HelperEntry>,
    pub entries: Vec<InventoryEntry>,
}

pub fn load_e2e_inventory(repo_root: &Path) -> Result<E2eInventory> {
    let path = repo_root.join(E2E_INVENTORY_REL_PATH);
    let raw =
        fs::read_to_string(&path).with_context(|| format!("failed to read {}", path.display()))?;
    serde_json::from_str(&raw).with_context(|| format!("failed to parse {}", path.display()))
}

pub fn run_check_e2e_inventory(repo_root: &Path) -> Result<()> {
    let manifest = load_e2e_inventory(repo_root)?;
    validate_e2e_inventory(repo_root, &manifest)
}

fn validate_rel_path(path: &str, context_label: &str) -> Result<()> {
    ensure!(
        !path.is_empty()
            && !path.starts_with('/')
            && !path.ends_with('/')
            && !path.contains("..")
            && !path.contains('\\'),
        "{E2E_INVENTORY_REL_PATH}: invalid repo-relative path `{path}` in {context_label}"
    );
    Ok(())
}

fn is_live_mainnet_file(rel_path: &str) -> bool {
    let Some(file_name) = rel_path.strip_prefix("tests/live/") else {
        return false;
    };
    !file_name.contains('/') && file_name.ends_with(".ts") && file_name.contains("mainnet")
}

fn tier_allows_network_policy(tier: TestTier, policy: NetworkPolicy) -> bool {
    match tier {
        TestTier::Unit => policy == NetworkPolicy::Offline,
        TestTier::LocalnetMatrix => policy == NetworkPolicy::LocalnetOnly,
        TestTier::LocalnetStandalone => {
            matches!(policy, NetworkPolicy::Offline | NetworkPolicy::LocalnetOnly)
        }
        TestTier::DevnetLive => policy == NetworkPolicy::PublicTestnet,
        TestTier::MainnetReadonly => policy == NetworkPolicy::MainnetReadonly,
        TestTier::ManualMainnetSpotcheck => policy == NetworkPolicy::MainnetSpotcheck,
    }
}

fn scan_tracked_test_files(repo_root: &Path) -> Result<BTreeSet<String>> {
    let mut found = BTreeSet::new();
    for &rel_dir in SCANNED_TEST_DIRS {
        let dir = repo_root.join(rel_dir);
        ensure!(
            dir.is_dir(),
            "expected scanned test directory `{rel_dir}` to exist at {}",
            dir.display()
        );
        let mut entries: Vec<_> = fs::read_dir(&dir)
            .with_context(|| format!("failed to read directory {}", dir.display()))?
            .collect::<std::io::Result<Vec<_>>>()
            .with_context(|| format!("failed iterating directory {}", dir.display()))?;
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let ft = entry
                .file_type()
                .with_context(|| format!("failed stat {}", entry.path().display()))?;
            if !ft.is_file() || ft.is_symlink() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let ext = Path::new(&name).extension().and_then(|s| s.to_str());
            if ext.is_some_and(|e| TRACKED_EXTENSIONS.contains(&e)) {
                found.insert(format!("{rel_dir}/{name}"));
            }
        }
    }
    Ok(found)
}

/// Match a simple path glob (`*` matches non-`/` chars, `**` matches any chars, `?` matches one non-`/` char).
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
            let next_pi = if pi + 2 < pat.len() && pat[pi + 2] == '/' {
                pi + 3
            } else {
                pi + 2
            };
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

fn parse_vitest_script_targets(script_cmd: &str) -> Vec<String> {
    let mut targets = Vec::new();
    let mut saw_runner = false;
    for raw in script_cmd.split_whitespace() {
        let tok = raw.trim_matches(|c| matches!(c, '"' | '\''));
        if tok.is_empty() {
            continue;
        }
        if !saw_runner && matches!(tok, "vitest" | "pnpm" | "npx" | "exec") {
            if tok == "vitest" {
                saw_runner = true;
            }
            continue;
        }
        if tok == "run" && targets.is_empty() {
            continue;
        }
        if tok.starts_with('-') {
            continue;
        }
        let normalized = tok.strip_prefix("./").unwrap_or(tok).replace('\\', "/");
        targets.push(normalized);
    }
    targets
}

fn is_manual_only_trigger(name: &str) -> bool {
    matches!(name, "workflow_dispatch" | "workflow_call")
}

/// Returns `true` when the workflow has any automatic/non-manual trigger
/// (`push`, `pull_request`, `schedule`, etc.) or cannot be confirmed manual-only.
fn is_non_manual_workflow(yaml: &str) -> bool {
    let mut triggers: BTreeSet<String> = BTreeSet::new();
    let mut in_on = false;
    let mut on_indent = 0usize;
    let mut child_indent: Option<usize> = None;

    for raw_line in yaml.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let indent = raw_line.len() - raw_line.trim_start_matches(' ').len();

        if indent == 0 {
            if let Some(after_on) = trimmed.strip_prefix("on:") {
                let rest = after_on.split('#').next().unwrap_or("").trim();
                if rest.is_empty() {
                    in_on = true;
                    on_indent = 0;
                    child_indent = None;
                } else if rest.starts_with('[') && rest.ends_with(']') {
                    for part in rest[1..rest.len() - 1].split(',') {
                        let name = part.trim().trim_matches(|c| matches!(c, '"' | '\''));
                        if !name.is_empty() {
                            triggers.insert(name.to_string());
                        }
                    }
                    in_on = false;
                } else {
                    let name = rest.trim_matches(|c| matches!(c, '"' | '\''));
                    if !name.is_empty() {
                        triggers.insert(name.to_string());
                    }
                    in_on = false;
                }
            } else {
                in_on = false;
            }
            continue;
        }

        if !in_on {
            continue;
        }
        if indent <= on_indent {
            in_on = false;
            continue;
        }

        let level = *child_indent.get_or_insert(indent);
        if indent == level {
            let key = trimmed
                .strip_prefix("- ")
                .unwrap_or(trimmed)
                .split(':')
                .next()
                .unwrap_or("")
                .split('#')
                .next()
                .unwrap_or("")
                .trim()
                .trim_matches(|c| matches!(c, '"' | '\''));
            if !key.is_empty() {
                triggers.insert(key.to_string());
            }
        }
    }

    if triggers.is_empty() {
        // Fail closed when triggers cannot be parsed.
        return true;
    }
    triggers.iter().any(|t| !is_manual_only_trigger(t))
}

/// Extract non-comment shell lines from all single-line and block-scalar `run:`
/// steps in a GitHub Actions workflow YAML.
fn extract_workflow_run_commands(yaml: &str) -> Vec<(usize, String)> {
    let mut commands = Vec::new();
    let mut in_run_block = false;
    let mut run_key_indent = 0usize;

    for (idx, raw_line) in yaml.lines().enumerate() {
        let line_no = idx + 1;
        let trimmed = raw_line.trim();
        let indent = raw_line.len() - raw_line.trim_start_matches(' ').len();

        if in_run_block {
            if trimmed.is_empty() {
                continue;
            }
            if indent > run_key_indent {
                if !trimmed.starts_with('#') {
                    commands.push((line_no, trimmed.to_string()));
                }
                continue;
            }
            in_run_block = false;
        }

        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }

        let after_run = if let Some(rest) = trimmed.strip_prefix("run:") {
            Some(rest)
        } else {
            trimmed.strip_prefix("- run:")
        };

        if let Some(rest) = after_run {
            let value = rest.trim();
            let scalar_head = value.split('#').next().unwrap_or("").trim();
            if matches!(scalar_head, "|" | "|-" | "|+" | ">" | ">-" | ">+") {
                in_run_block = true;
                run_key_indent = indent;
            } else if !value.is_empty() && !value.starts_with('#') {
                commands.push((line_no, value.to_string()));
            }
        }
    }

    commands
}

fn check_mainnet_workflow_safety(
    repo_root: &Path,
    forbidden_spotcheck_paths: &BTreeSet<String>,
) -> Result<()> {
    let wf_dir = repo_root.join(".github/workflows");
    if !wf_dir.is_dir() {
        return Ok(());
    }

    let mut wf_files: Vec<_> = fs::read_dir(&wf_dir)
        .with_context(|| format!("failed reading {}", wf_dir.display()))?
        .collect::<std::io::Result<Vec<_>>>()
        .with_context(|| format!("failed iterating {}", wf_dir.display()))?
        .into_iter()
        .map(|e| e.path())
        .filter(|p| matches!(p.extension().and_then(|s| s.to_str()), Some("yml" | "yaml")))
        .collect();
    wf_files.sort();

    let forbidden_basenames: Vec<(&str, &str)> = forbidden_spotcheck_paths
        .iter()
        .filter_map(|p| {
            Path::new(p)
                .file_name()
                .and_then(|n| n.to_str())
                .map(|b| (p.as_str(), b))
        })
        .collect();

    let mut violations = Vec::new();
    for wf_path in wf_files {
        let wf_name = wf_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let yaml = fs::read_to_string(&wf_path)
            .with_context(|| format!("failed reading {}", wf_path.display()))?;
        if !is_non_manual_workflow(&yaml) {
            continue;
        }

        for (line_no, cmd_line) in extract_workflow_run_commands(&yaml) {
            for (full_path, basename) in &forbidden_basenames {
                if cmd_line.contains(full_path) || cmd_line.contains(basename) {
                    violations.push(format!(
                        ".github/workflows/{wf_name}:{line_no}: non-manual CI workflow `run:` references manual Mainnet spotcheck `{full_path}` (`{cmd_line}`)"
                    ));
                }
            }
            if cmd_line.contains("tests/live/") && cmd_line.to_ascii_lowercase().contains("mainnet")
            {
                violations.push(format!(
                    ".github/workflows/{wf_name}:{line_no}: non-manual CI workflow `run:` references tests/live/*mainnet* target (`{cmd_line}`)"
                ));
            }
            if cmd_line.contains("mainnet-smoke.ts") && cmd_line.contains("--execute") {
                violations.push(format!(
                    ".github/workflows/{wf_name}:{line_no}: non-manual CI workflow must never invoke mainnet-smoke.ts with --execute (`{cmd_line}`)"
                ));
            }
        }
    }

    ensure!(
        violations.is_empty(),
        "Mainnet safety invariant violated in CI workflows:\n  - {}",
        violations.join("\n  - ")
    );
    Ok(())
}

pub fn validate_e2e_inventory(repo_root: &Path, manifest: &E2eInventory) -> Result<()> {
    ensure!(
        manifest.version == 1,
        "{E2E_INVENTORY_REL_PATH}: version must be 1, got {}",
        manifest.version
    );
    ensure!(
        manifest.repo == "swarm-tips",
        "{E2E_INVENTORY_REL_PATH}: repo must be \"swarm-tips\", got {:?}",
        manifest.repo
    );
    ensure!(
        !manifest.entries.is_empty(),
        "{E2E_INVENTORY_REL_PATH}: `entries` must not be empty"
    );

    // 1. Validate unique paths, non-empty metadata, tier/policy coherence, and zero phantom paths.
    let mut helper_paths: BTreeSet<String> = BTreeSet::new();
    let mut entry_map: BTreeMap<String, &InventoryEntry> = BTreeMap::new();
    let mut phantoms: Vec<String> = Vec::new();
    let mut mainnet_violations: Vec<String> = Vec::new();

    for helper in &manifest.helpers {
        validate_rel_path(&helper.path, "helpers")?;
        ensure!(
            !helper.reason.trim().is_empty(),
            "{E2E_INVENTORY_REL_PATH}: helper `{}` must have a non-empty `reason`",
            helper.path
        );
        ensure!(
            helper_paths.insert(helper.path.clone()),
            "{E2E_INVENTORY_REL_PATH}: duplicate helper path `{}`",
            helper.path
        );
        if is_live_mainnet_file(&helper.path) {
            mainnet_violations.push(format!(
                "`{}` is a tests/live/*mainnet*.ts file and must be in `entries` with tier=manual_mainnet_spotcheck, not `helpers`",
                helper.path
            ));
        }
        if !repo_root.join(&helper.path).is_file() {
            phantoms.push(format!("helper `{}`", helper.path));
        }
    }

    for entry in &manifest.entries {
        validate_rel_path(&entry.path, "entries")?;
        ensure!(
            !entry.command.trim().is_empty(),
            "{E2E_INVENTORY_REL_PATH}: entry `{}` must have a non-empty `command`",
            entry.path
        );
        ensure!(
            !entry.description.trim().is_empty(),
            "{E2E_INVENTORY_REL_PATH}: entry `{}` must have a non-empty `description`",
            entry.path
        );
        ensure!(
            !helper_paths.contains(&entry.path),
            "{E2E_INVENTORY_REL_PATH}: path `{}` appears in both `entries` and `helpers`",
            entry.path
        );
        ensure!(
            entry_map.insert(entry.path.clone(), entry).is_none(),
            "{E2E_INVENTORY_REL_PATH}: duplicate entry path `{}`",
            entry.path
        );
        ensure!(
            tier_allows_network_policy(entry.tier, entry.network_policy),
            "{E2E_INVENTORY_REL_PATH}: entry `{}` has incompatible tier {:?} with network_policy {:?}",
            entry.path,
            entry.tier,
            entry.network_policy
        );
        if is_live_mainnet_file(&entry.path)
            && (entry.tier != TestTier::ManualMainnetSpotcheck
                || entry.network_policy != NetworkPolicy::MainnetSpotcheck)
        {
            mainnet_violations.push(format!(
                "`{}` must have tier `manual_mainnet_spotcheck` and network_policy `mainnet-spotcheck` (got {:?} / {:?})",
                entry.path, entry.tier, entry.network_policy
            ));
        }
        if !repo_root.join(&entry.path).is_file() {
            phantoms.push(format!("entry `{}`", entry.path));
        }
    }

    ensure!(
        phantoms.is_empty(),
        "{E2E_INVENTORY_REL_PATH}: phantom path(s) missing on disk:\n  - {}",
        phantoms.join("\n  - ")
    );

    // 2. Zero silent orphan test files across SCANNED_TEST_DIRS.
    let disk_files = scan_tracked_test_files(repo_root)?;
    let mut orphans = Vec::new();
    for rel in &disk_files {
        let in_entries = entry_map.contains_key(rel);
        let in_helpers = helper_paths.contains(rel);
        if !in_entries && !in_helpers {
            orphans.push(rel.clone());
        }
    }
    ensure!(
        orphans.is_empty(),
        "{E2E_INVENTORY_REL_PATH}: silent orphan test/E2E file(s) not registered in `entries` or `helpers`:\n  - {}",
        orphans.join("\n  - ")
    );

    // 3. Script parity against root package.json `scripts["test:unit"]` and `scripts["test:matrix"]`.
    let pkg_path = repo_root.join("package.json");
    let pkg_raw = fs::read_to_string(&pkg_path)
        .with_context(|| format!("failed reading {}", pkg_path.display()))?;
    let pkg: Value = serde_json::from_str(&pkg_raw)
        .with_context(|| format!("invalid JSON in {}", pkg_path.display()))?;

    let test_unit_cmd = pkg["scripts"]["test:unit"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("package.json missing string scripts[\"test:unit\"]"))?;
    let test_matrix_cmd = pkg["scripts"]["test:matrix"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("package.json missing string scripts[\"test:matrix\"]"))?;

    let unit_targets = parse_vitest_script_targets(test_unit_cmd);
    let matrix_targets = parse_vitest_script_targets(test_matrix_cmd);
    ensure!(
        !unit_targets.is_empty(),
        "package.json scripts[\"test:unit\"] has no test targets"
    );
    ensure!(
        !matrix_targets.is_empty(),
        "package.json scripts[\"test:matrix\"] has no test targets"
    );

    let mut script_parity_errors = Vec::new();
    for entry in &manifest.entries {
        match entry.tier {
            TestTier::Unit => {
                if !unit_targets
                    .iter()
                    .any(|pat| glob_matches(pat, &entry.path))
                {
                    script_parity_errors.push(format!(
                        "tier=unit entry `{}` is not covered by package.json scripts[\"test:unit\"] (`{test_unit_cmd}`)",
                        entry.path
                    ));
                }
            }
            TestTier::LocalnetMatrix => {
                if !matrix_targets.iter().any(|pat| pat == &entry.path) {
                    script_parity_errors.push(format!(
                        "tier=localnet_matrix entry `{}` is not listed in package.json scripts[\"test:matrix\"] (`{test_matrix_cmd}`)",
                        entry.path
                    ));
                }
            }
            _ => {}
        }
    }
    for target in &matrix_targets {
        if !target.contains('*') && !target.contains('?') {
            match entry_map.get(target) {
                Some(entry) if entry.tier == TestTier::LocalnetMatrix => {}
                Some(entry) => script_parity_errors.push(format!(
                    "package.json scripts[\"test:matrix\"] lists `{target}`, but {E2E_INVENTORY_REL_PATH} classifies it as {:?} instead of localnet_matrix",
                    entry.tier
                )),
                None => script_parity_errors.push(format!(
                    "package.json scripts[\"test:matrix\"] lists `{target}`, which is missing from {E2E_INVENTORY_REL_PATH} `entries`"
                )),
            }
        }
    }
    for target in &unit_targets {
        if !target.contains('*') && !target.contains('?') {
            match entry_map.get(target) {
                Some(entry) if entry.tier == TestTier::Unit => {}
                Some(entry) => script_parity_errors.push(format!(
                    "package.json scripts[\"test:unit\"] lists `{target}`, but {E2E_INVENTORY_REL_PATH} classifies it as {:?} instead of unit",
                    entry.tier
                )),
                None => script_parity_errors.push(format!(
                    "package.json scripts[\"test:unit\"] lists `{target}`, which is missing from {E2E_INVENTORY_REL_PATH} `entries`"
                )),
            }
        }
    }

    if !script_parity_errors.is_empty() {
        bail!(
            "package.json script parity drift with {E2E_INVENTORY_REL_PATH}:\n  - {}",
            script_parity_errors.join("\n  - ")
        );
    }

    // 4. Mainnet safety invariant: manifest classifications + non-manual CI workflows.
    ensure!(
        mainnet_violations.is_empty(),
        "Mainnet safety invariant violated in {E2E_INVENTORY_REL_PATH}:\n  - {}",
        mainnet_violations.join("\n  - ")
    );

    let mut forbidden_spotcheck_paths: BTreeSet<String> = disk_files
        .iter()
        .filter(|p| is_live_mainnet_file(p))
        .cloned()
        .collect();
    for entry in &manifest.entries {
        if entry.tier == TestTier::ManualMainnetSpotcheck {
            forbidden_spotcheck_paths.insert(entry.path.clone());
        }
    }
    check_mainnet_workflow_safety(repo_root, &forbidden_spotcheck_paths)?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct ScopedTempDir(PathBuf);

    impl ScopedTempDir {
        fn new(prefix: &str) -> Self {
            let path = std::env::temp_dir().join(format!("{prefix}-{}", uuid::Uuid::new_v4()));
            fs::create_dir_all(&path).expect("create temp dir");
            Self(path)
        }
    }

    impl Drop for ScopedTempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn repo_root() -> PathBuf {
        crate::workspace_root::resolve_workspace_root()
    }

    fn write_file(root: &Path, rel: &str, content: &str) {
        let p = root.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).expect("create parent dirs");
        }
        fs::write(&p, content).expect("write fixture file");
    }

    fn build_synthetic_repo(prefix: &str) -> (ScopedTempDir, E2eInventory) {
        let tmp = ScopedTempDir::new(prefix);
        let root = &tmp.0;

        write_file(root, "tests/vitest.setup.ts", "// setup\n");
        write_file(root, "tests/rpc-endpoints.test.ts", "// unit\n");
        write_file(root, "tests/game-matrix.ts", "// matrix\n");
        write_file(root, "tests/xchain-dual-localnet.ts", "// standalone\n");
        write_file(root, "tests/unit/sample.unit.test.ts", "// unit\n");
        write_file(root, "tests/live/rpc-endpoints.ts", "// helper\n");
        write_file(
            root,
            "tests/live/sample-mainnet.ts",
            "// mainnet spotcheck\n",
        );
        write_file(root, "tests/live/sample-testnet.ts", "// devnet live\n");
        write_file(root, "scripts/e2e/_guard.ts", "// guard\n");
        write_file(root, "scripts/e2e/sample-devnet.ts", "// devnet\n");
        write_file(root, "scripts/ops/mainnet-smoke.ts", "// readonly smoke\n");

        write_file(
            root,
            "package.json",
            r#"{
  "scripts": {
    "test:unit": "vitest run tests/rpc-endpoints.test.ts tests/unit/*.unit.test.ts",
    "test:matrix": "vitest run tests/game-matrix.ts"
  }
}
"#,
        );

        write_file(
            root,
            ".github/workflows/mainnet-smoke.yml",
            r#"name: Mainnet Smoke
on:
  schedule:
    - cron: '17 8 * * *'
  workflow_dispatch:
jobs:
  preflight:
    runs-on: ubuntu-latest
    steps:
      - name: Read-only preflight
        run: pnpm exec tsx scripts/ops/mainnet-smoke.ts
"#,
        );

        let manifest = E2eInventory {
            version: 1,
            repo: "swarm-tips".to_string(),
            helpers: vec![
                HelperEntry {
                    path: "scripts/e2e/_guard.ts".to_string(),
                    reason: "Shared E2E guard".to_string(),
                },
                HelperEntry {
                    path: "tests/live/rpc-endpoints.ts".to_string(),
                    reason: "RPC endpoint helper".to_string(),
                },
                HelperEntry {
                    path: "tests/vitest.setup.ts".to_string(),
                    reason: "Vitest setup".to_string(),
                },
            ],
            entries: vec![
                InventoryEntry {
                    path: "scripts/e2e/sample-devnet.ts".to_string(),
                    tier: TestTier::DevnetLive,
                    network_policy: NetworkPolicy::PublicTestnet,
                    command: "npx tsx scripts/e2e/sample-devnet.ts".to_string(),
                    description: "Devnet sample".to_string(),
                },
                InventoryEntry {
                    path: "scripts/ops/mainnet-smoke.ts".to_string(),
                    tier: TestTier::MainnetReadonly,
                    network_policy: NetworkPolicy::MainnetReadonly,
                    command: "pnpm exec tsx scripts/ops/mainnet-smoke.ts".to_string(),
                    description: "Mainnet readonly preflight".to_string(),
                },
                InventoryEntry {
                    path: "tests/game-matrix.ts".to_string(),
                    tier: TestTier::LocalnetMatrix,
                    network_policy: NetworkPolicy::LocalnetOnly,
                    command: "pnpm run test:matrix".to_string(),
                    description: "Game matrix".to_string(),
                },
                InventoryEntry {
                    path: "tests/live/sample-mainnet.ts".to_string(),
                    tier: TestTier::ManualMainnetSpotcheck,
                    network_policy: NetworkPolicy::MainnetSpotcheck,
                    command: "npx tsx tests/live/sample-mainnet.ts".to_string(),
                    description: "Manual mainnet spotcheck".to_string(),
                },
                InventoryEntry {
                    path: "tests/live/sample-testnet.ts".to_string(),
                    tier: TestTier::DevnetLive,
                    network_policy: NetworkPolicy::PublicTestnet,
                    command: "npx tsx tests/live/sample-testnet.ts".to_string(),
                    description: "Testnet sample".to_string(),
                },
                InventoryEntry {
                    path: "tests/rpc-endpoints.test.ts".to_string(),
                    tier: TestTier::Unit,
                    network_policy: NetworkPolicy::Offline,
                    command: "pnpm run test:unit".to_string(),
                    description: "RPC endpoints unit test".to_string(),
                },
                InventoryEntry {
                    path: "tests/unit/sample.unit.test.ts".to_string(),
                    tier: TestTier::Unit,
                    network_policy: NetworkPolicy::Offline,
                    command: "pnpm run test:unit".to_string(),
                    description: "Sample unit test".to_string(),
                },
                InventoryEntry {
                    path: "tests/xchain-dual-localnet.ts".to_string(),
                    tier: TestTier::LocalnetStandalone,
                    network_policy: NetworkPolicy::LocalnetOnly,
                    command: "pnpm vitest run tests/xchain-dual-localnet.ts".to_string(),
                    description: "Dual localnet".to_string(),
                },
            ],
        };

        write_file(
            root,
            E2E_INVENTORY_REL_PATH,
            &serde_json::to_string_pretty(&manifest).expect("serialize synthetic manifest"),
        );

        (tmp, manifest)
    }

    #[test]
    fn checked_in_e2e_inventory_is_valid_and_complete() {
        let root = repo_root();
        let manifest = load_e2e_inventory(&root).expect("load policies/e2e-inventory.json");
        validate_e2e_inventory(&root, &manifest)
            .expect("policies/e2e-inventory.json must satisfy all zero-orphan, parity, and mainnet-safety invariants");

        // Verify all checked-in tests/live/*mainnet*.ts files are manual_mainnet_spotcheck.
        let mainnet_entries: Vec<&str> = manifest
            .entries
            .iter()
            .filter(|e| e.tier == TestTier::ManualMainnetSpotcheck)
            .map(|e| e.path.as_str())
            .collect();
        assert_eq!(
            mainnet_entries,
            vec![
                "tests/live/evmgame-grok-mainnet.ts",
                "tests/live/shillbot-mcp-lean-mainnet.ts",
                "tests/live/solanagame-grok-mainnet.ts",
            ]
        );
    }

    #[test]
    fn synthetic_valid_manifest_passes_and_rejects_orphans() {
        let (tmp, manifest) = build_synthetic_repo("xtask-e2e-inv-orphan");
        validate_e2e_inventory(&tmp.0, &manifest).expect("baseline synthetic manifest must pass");

        // Dropping a silent orphan test file in tests/unit/ or scripts/e2e/ must fail closed.
        write_file(&tmp.0, "tests/unit/orphan.unit.test.ts", "// orphan\n");
        let err = validate_e2e_inventory(&tmp.0, &manifest)
            .expect_err("orphan in tests/unit/ must fail")
            .to_string();
        assert!(
            err.contains("tests/unit/orphan.unit.test.ts"),
            "unexpected error: {err}"
        );

        fs::remove_file(tmp.0.join("tests/unit/orphan.unit.test.ts")).unwrap();
        write_file(&tmp.0, "scripts/e2e/orphan.sh", "#!/usr/bin/env bash\n");
        let err = validate_e2e_inventory(&tmp.0, &manifest)
            .expect_err("orphan .sh in scripts/e2e/ must fail")
            .to_string();
        assert!(
            err.contains("scripts/e2e/orphan.sh"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn rejects_phantom_entries_phantom_helpers_and_duplicates() {
        let (tmp, manifest) = build_synthetic_repo("xtask-e2e-inv-phantom");

        // Phantom entry.
        let mut bad_entry = manifest.clone();
        bad_entry.entries.push(InventoryEntry {
            path: "tests/does-not-exist.ts".to_string(),
            tier: TestTier::LocalnetStandalone,
            network_policy: NetworkPolicy::LocalnetOnly,
            command: "pnpm vitest run tests/does-not-exist.ts".to_string(),
            description: "Ghost suite".to_string(),
        });
        let err = validate_e2e_inventory(&tmp.0, &bad_entry)
            .expect_err("phantom entry must fail")
            .to_string();
        assert!(
            err.contains("tests/does-not-exist.ts"),
            "unexpected error: {err}"
        );

        // Phantom helper.
        let mut bad_helper = manifest.clone();
        bad_helper.helpers.push(HelperEntry {
            path: "scripts/e2e/missing-helper.ts".to_string(),
            reason: "Ghost helper".to_string(),
        });
        let err = validate_e2e_inventory(&tmp.0, &bad_helper)
            .expect_err("phantom helper must fail")
            .to_string();
        assert!(
            err.contains("scripts/e2e/missing-helper.ts"),
            "unexpected error: {err}"
        );

        // Overlap between entries and helpers.
        let mut overlap = manifest.clone();
        overlap.helpers.push(HelperEntry {
            path: "tests/game-matrix.ts".to_string(),
            reason: "Duplicate".to_string(),
        });
        let err = validate_e2e_inventory(&tmp.0, &overlap)
            .expect_err("entry/helper overlap must fail")
            .to_string();
        assert!(err.contains("both `entries` and `helpers`"), "err: {err}");
    }

    #[test]
    fn rejects_package_json_script_parity_drift() {
        let (tmp, manifest) = build_synthetic_repo("xtask-e2e-inv-parity");

        // Tier=unit file not covered by scripts["test:unit"].
        write_file(&tmp.0, "tests/uncovered.test.ts", "// unit\n");
        let mut bad_unit = manifest.clone();
        bad_unit.entries.push(InventoryEntry {
            path: "tests/uncovered.test.ts".to_string(),
            tier: TestTier::Unit,
            network_policy: NetworkPolicy::Offline,
            command: "pnpm run test:unit".to_string(),
            description: "Uncovered unit test".to_string(),
        });
        let err = validate_e2e_inventory(&tmp.0, &bad_unit)
            .expect_err("uncovered unit entry must fail parity")
            .to_string();
        assert!(
            err.contains("tests/uncovered.test.ts") && err.contains("test:unit"),
            "unexpected error: {err}"
        );
        fs::remove_file(tmp.0.join("tests/uncovered.test.ts")).unwrap();

        // Tier=localnet_matrix file not listed in scripts["test:matrix"].
        write_file(&tmp.0, "tests/unlisted-matrix.ts", "// matrix\n");
        let mut bad_matrix = manifest;
        bad_matrix.entries.push(InventoryEntry {
            path: "tests/unlisted-matrix.ts".to_string(),
            tier: TestTier::LocalnetMatrix,
            network_policy: NetworkPolicy::LocalnetOnly,
            command: "pnpm run test:matrix".to_string(),
            description: "Unlisted matrix test".to_string(),
        });
        let err = validate_e2e_inventory(&tmp.0, &bad_matrix)
            .expect_err("unlisted matrix entry must fail parity")
            .to_string();
        assert!(
            err.contains("tests/unlisted-matrix.ts") && err.contains("test:matrix"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn rejects_mainnet_safety_violations_in_manifest_and_non_manual_workflows() {
        let (tmp, manifest) = build_synthetic_repo("xtask-e2e-inv-mainnet");

        // 1. Misclassifying tests/live/*mainnet*.ts as devnet_live must fail closed.
        let mut misclassified = manifest.clone();
        for e in &mut misclassified.entries {
            if e.path == "tests/live/sample-mainnet.ts" {
                e.tier = TestTier::DevnetLive;
                e.network_policy = NetworkPolicy::PublicTestnet;
            }
        }
        let err = validate_e2e_inventory(&tmp.0, &misclassified)
            .expect_err("misclassified tests/live/*mainnet*.ts must fail")
            .to_string();
        assert!(
            err.contains("tests/live/sample-mainnet.ts")
                && err.contains("manual_mainnet_spotcheck"),
            "unexpected error: {err}"
        );

        // 2. Manual workflow_dispatch-only workflow referencing a spotcheck is allowed,
        //    and comments inside non-manual workflows do not trigger false positives.
        write_file(
            &tmp.0,
            ".github/workflows/manual-spotcheck.yml",
            r#"name: Manual Spotcheck
on:
  workflow_dispatch:
jobs:
  run:
    runs-on: ubuntu-latest
    steps:
      - run: npx tsx tests/live/sample-mainnet.ts
"#,
        );
        write_file(
            &tmp.0,
            ".github/workflows/ci-comments-only.yml",
            r#"name: Comments Only
on:
  push:
    branches: [main]
jobs:
  check:
    runs-on: ubuntu-latest
    steps:
      - run: |
          # Never run tests/live/sample-mainnet.ts in CI
          echo ok
"#,
        );
        validate_e2e_inventory(&tmp.0, &manifest)
            .expect("manual workflow_dispatch and commented lines must not fail");

        // 3. Non-manual workflow invoking tests/live/*mainnet*.ts in `run:` must fail closed.
        write_file(
            &tmp.0,
            ".github/workflows/bad-ci.yml",
            r#"name: Bad CI
on:
  push:
    branches: [main]
jobs:
  boom:
    runs-on: ubuntu-latest
    steps:
      - name: Accidentally run mainnet spotcheck
        run: |
          set -euo pipefail
          npx tsx tests/live/sample-mainnet.ts
"#,
        );
        let err = validate_e2e_inventory(&tmp.0, &manifest)
            .expect_err("non-manual CI workflow running tests/live/*mainnet*.ts must fail")
            .to_string();
        assert!(
            err.contains("bad-ci.yml") && err.contains("tests/live/sample-mainnet.ts"),
            "unexpected error: {err}"
        );

        // 4. Even mainnet-smoke.yml must fail closed if someone adds a tests/live/*mainnet*.ts run step.
        fs::remove_file(tmp.0.join(".github/workflows/bad-ci.yml")).unwrap();
        write_file(
            &tmp.0,
            ".github/workflows/mainnet-smoke.yml",
            r#"name: Mainnet Smoke
on:
  schedule:
    - cron: '17 8 * * *'
jobs:
  preflight:
    runs-on: ubuntu-latest
    steps:
      - run: npx tsx tests/live/sample-mainnet.ts
"#,
        );
        let err = validate_e2e_inventory(&tmp.0, &manifest)
            .expect_err("mainnet-smoke.yml running manual spotcheck must fail")
            .to_string();
        assert!(
            err.contains("mainnet-smoke.yml") && err.contains("tests/live/sample-mainnet.ts"),
            "unexpected error: {err}"
        );
    }
}
