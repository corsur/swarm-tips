//! Single-source E2E & test inventory guard (`policies/e2e-inventory.json`).
//!
//! Enforces four fail-closed invariants across the repository:
//! 1. **Zero silent orphan test files:** Every `.ts`, `.mts`, `.js`, `.mjs`, `.sh`
//!    file directly inside `tests/`, recursively inside `tests/unit/`,
//!    `tests/live/`, and `scripts/e2e/`, plus `*.test.{ts,mts,js,mjs}` under
//!    `scripts/` (excluding `scripts/e2e/` and `scripts/ops/`) MUST appear in
//!    either `entries` or `helpers` (never both, no duplicates, no symlinks, and
//!    no unexpected subdirectories under `tests/`).
//! 2. **Zero phantom entries:** Every path listed in `entries` or `helpers` MUST
//!    exist as a regular non-symlink file on disk with a normalized canonical
//!    repo-relative path.
//! 3. **Script parity:** Every `tier == "unit"` file MUST be covered by
//!    `package.json`'s `scripts["test:unit"]`, every `tier == "localnet_matrix"`
//!    file MUST be listed in `package.json`'s `scripts["test:matrix"]`, and
//!    every exact or glob target in those scripts MUST match only files of the
//!    corresponding tier (never a live Mainnet file).
//! 4. **Mainnet safety invariant:** Every tracked file under `tests/live/` whose
//!    relative path (case-insensitively) contains `"mainnet"` MUST have
//!    `tier == "manual_mainnet_spotcheck"` and `network_policy == "mainnet-spotcheck"`,
//!    and MUST NEVER be referenced as a `run:` command in any non-manual CI
//!    workflow (any workflow not strictly `workflow_dispatch`-only, including
//!    `workflow_call` reusable workflows and `mainnet-smoke.yml`, while allowing
//!    `mainnet-smoke.yml` read-only checks without `--execute`).

use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

pub const E2E_INVENTORY_REL_PATH: &str = "policies/e2e-inventory.json";

/// Directories walked recursively for all tracked test/E2E file extensions.
pub const RECURSIVE_SCANNED_DIRS: &[&str] = &["tests/unit", "tests/live", "scripts/e2e"];

/// Explicitly allowlisted non-scanned support/sub-suite subdirectories under `tests/`.
/// Any subdirectory under `tests/` not in this list (and not `"unit"` or `"live"`)
/// fails closed so new test suites cannot hide in untracked subdirectories.
const ALLOWED_NON_SCANNED_TESTS_SUBDIRS: &[&str] = &[
    "coordination-game",
    "fixtures",
    "harness",
    "helpers",
    "shillbot",
];

/// File extensions tracked by the zero-orphan guard.
const TRACKED_EXTENSIONS: &[&str] = &["ts", "mts", "js", "mjs", "sh"];

/// Suffixes scanned under `scripts/` (outside `scripts/e2e/` and `scripts/ops/`).
const SCRIPTS_TEST_SUFFIXES: &[&str] = &[".test.ts", ".test.mts", ".test.js", ".test.mjs"];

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
            && !path.contains('\\')
            && !path
                .split('/')
                .any(|seg| seg.is_empty() || seg == "." || seg == ".."),
        "{E2E_INVENTORY_REL_PATH}: invalid repo-relative path `{path}` in {context_label}"
    );
    Ok(())
}

fn is_tracked_extension(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|e| TRACKED_EXTENSIONS.contains(&e))
}

fn is_scripts_test_file(name: &str) -> bool {
    SCRIPTS_TEST_SUFFIXES
        .iter()
        .any(|suffix| name.ends_with(suffix))
}

fn is_live_mainnet_file(rel_path: &str) -> bool {
    let Some(sub_path) = rel_path.strip_prefix("tests/live/") else {
        return false;
    };
    !sub_path.is_empty()
        && is_tracked_extension(rel_path)
        && sub_path.to_ascii_lowercase().contains("mainnet")
}

fn is_regular_non_symlink_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_file())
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

fn sorted_dir_entries(dir: &Path) -> Result<Vec<fs::DirEntry>> {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .with_context(|| format!("failed to read directory {}", dir.display()))?
        .collect::<std::io::Result<Vec<_>>>()
        .with_context(|| format!("failed iterating directory {}", dir.display()))?;
    entries.sort_by_key(|e| e.file_name());
    Ok(entries)
}

fn walk_recursive_tracked_files(
    repo_root: &Path,
    rel_dir: &str,
    found: &mut BTreeSet<String>,
    symlinks: &mut Vec<String>,
) -> Result<()> {
    let dir = repo_root.join(rel_dir);
    for entry in sorted_dir_entries(&dir)? {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == ".DS_Store" {
            continue;
        }
        let child_rel = format!("{rel_dir}/{name}");
        let meta = fs::symlink_metadata(entry.path())
            .with_context(|| format!("failed lstat {}", entry.path().display()))?;
        let ft = meta.file_type();
        if ft.is_symlink() {
            symlinks.push(child_rel);
            continue;
        }
        if ft.is_dir() {
            walk_recursive_tracked_files(repo_root, &child_rel, found, symlinks)?;
        } else if ft.is_file() && is_tracked_extension(&name) {
            found.insert(child_rel);
        }
    }
    Ok(())
}

fn walk_scripts_test_files(
    repo_root: &Path,
    rel_dir: &str,
    found: &mut BTreeSet<String>,
    symlinks: &mut Vec<String>,
) -> Result<()> {
    let dir = repo_root.join(rel_dir);
    for entry in sorted_dir_entries(&dir)? {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == ".DS_Store" || name == "node_modules" {
            continue;
        }
        let child_rel = format!("{rel_dir}/{name}");
        if child_rel == "scripts/e2e" || child_rel == "scripts/ops" {
            continue;
        }
        let meta = fs::symlink_metadata(entry.path())
            .with_context(|| format!("failed lstat {}", entry.path().display()))?;
        let ft = meta.file_type();
        if ft.is_symlink() {
            if is_scripts_test_file(&name) || entry.path().is_dir() {
                symlinks.push(child_rel);
            }
            continue;
        }
        if ft.is_dir() {
            walk_scripts_test_files(repo_root, &child_rel, found, symlinks)?;
        } else if ft.is_file() && is_scripts_test_file(&name) {
            found.insert(child_rel);
        }
    }
    Ok(())
}

fn scan_tracked_test_files(repo_root: &Path) -> Result<BTreeSet<String>> {
    let mut found = BTreeSet::new();
    let mut symlinks = Vec::new();
    let mut unexpected_tests_subdirs = Vec::new();

    // 1. Scan `tests/` top-level files and enforce strict subdirectory allowlist.
    let tests_dir = repo_root.join("tests");
    ensure!(
        tests_dir.is_dir(),
        "expected scanned test directory `tests` to exist at {}",
        tests_dir.display()
    );
    for entry in sorted_dir_entries(&tests_dir)? {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == ".DS_Store" {
            continue;
        }
        let child_rel = format!("tests/{name}");
        let meta = fs::symlink_metadata(entry.path())
            .with_context(|| format!("failed lstat {}", entry.path().display()))?;
        let ft = meta.file_type();
        if ft.is_symlink() {
            symlinks.push(child_rel);
            continue;
        }
        if ft.is_dir() {
            if name == "unit" || name == "live" {
                continue;
            }
            if !ALLOWED_NON_SCANNED_TESTS_SUBDIRS.contains(&name.as_str()) {
                unexpected_tests_subdirs.push(child_rel);
            }
        } else if ft.is_file() && is_tracked_extension(&name) {
            found.insert(child_rel);
        }
    }

    // 2. Recursively walk `tests/unit`, `tests/live`, and `scripts/e2e`.
    for &rel_dir in RECURSIVE_SCANNED_DIRS {
        let dir = repo_root.join(rel_dir);
        let meta = fs::symlink_metadata(&dir)
            .with_context(|| format!("expected scanned test directory `{rel_dir}` to exist"))?;
        ensure!(
            !meta.file_type().is_symlink() && meta.file_type().is_dir(),
            "scanned test directory `{rel_dir}` must be a real non-symlink directory"
        );
        walk_recursive_tracked_files(repo_root, rel_dir, &mut found, &mut symlinks)?;
    }

    // 3. Recursively scan `scripts/` (excluding `scripts/e2e` and `scripts/ops`) for `*.test.{ts,mts,js,mjs}`.
    let scripts_dir = repo_root.join("scripts");
    if scripts_dir.exists() {
        let meta = fs::symlink_metadata(&scripts_dir)
            .with_context(|| format!("failed lstat {}", scripts_dir.display()))?;
        ensure!(
            !meta.file_type().is_symlink() && meta.file_type().is_dir(),
            "`scripts` must be a real non-symlink directory"
        );
        walk_scripts_test_files(repo_root, "scripts", &mut found, &mut symlinks)?;
    }

    ensure!(
        symlinks.is_empty(),
        "{E2E_INVENTORY_REL_PATH}: symlinks are forbidden inside scanned test directories:\n  - {}",
        symlinks.join("\n  - ")
    );
    ensure!(
        unexpected_tests_subdirs.is_empty(),
        "{E2E_INVENTORY_REL_PATH}: unexpected subdirectory under `tests/` (not in ALLOWED_NON_SCANNED_TESTS_SUBDIRS or scanned subdirs):\n  - {}",
        unexpected_tests_subdirs.join("\n  - ")
    );

    Ok(found)
}

/// Match a path glob where `*` matches non-`/` chars, `?` matches one non-`/` char,
/// segment-scoped `**/` matches zero or more complete `<seg>/` directory segments,
/// and other `**` matches any sequence of chars.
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
        } else if pat[pi] == '*'
            && pi + 1 < pat.len()
            && pat[pi + 1] == '*'
            && pi + 2 < pat.len()
            && pat[pi + 2] == '/'
            && (pi == 0 || pat[pi - 1] == '/')
        {
            // `**/` matches zero segments OR consumes one full `<segment>/` and recurses.
            let mut matched = rec(pat, txt, pi + 3, ti, memo);
            if !matched {
                let mut k = ti;
                while k < txt.len() {
                    if txt[k] == '/' && rec(pat, txt, pi, k + 1, memo) {
                        matched = true;
                        break;
                    }
                    k += 1;
                }
            }
            matched
        } else if pat[pi] == '*' && pi + 1 < pat.len() && pat[pi + 1] == '*' {
            rec(pat, txt, pi + 2, ti, memo) || (ti < txt.len() && rec(pat, txt, pi, ti + 1, memo))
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

/// Only `workflow_dispatch` is strictly manual. Reusable `workflow_call` workflows
/// can be invoked by automatic `push`/`schedule` callers and are NOT exempted.
fn is_manual_only_trigger(name: &str) -> bool {
    name == "workflow_dispatch"
}

fn parse_flow_mapping_keys(inner: &str) -> Vec<String> {
    let mut keys = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    let bytes = inner.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        match b {
            b'{' | b'[' => depth += 1,
            b'}' | b']' => depth = depth.saturating_sub(1),
            b',' if depth == 0 => {
                let seg = inner[start..i].trim();
                if let Some((k, _)) = seg.split_once(':') {
                    let key = k.trim().trim_matches(|c| matches!(c, '"' | '\''));
                    if !key.is_empty() {
                        keys.push(key.to_string());
                    }
                }
                start = i + 1;
            }
            _ => {}
        }
    }
    let tail = inner[start..].trim();
    if let Some((k, _)) = tail.split_once(':') {
        let key = k.trim().trim_matches(|c| matches!(c, '"' | '\''));
        if !key.is_empty() {
            keys.push(key.to_string());
        }
    }
    keys
}

/// Returns `true` when the workflow has any automatic/reusable trigger
/// (`push`, `pull_request`, `schedule`, `workflow_call`, etc.) or cannot be
/// confirmed strictly `workflow_dispatch`-only.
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
                } else if rest.starts_with('{') && rest.ends_with('}') {
                    for key in parse_flow_mapping_keys(&rest[1..rest.len() - 1]) {
                        triggers.insert(key);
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
            let without_dash = trimmed
                .strip_prefix('-')
                .filter(|r| r.is_empty() || r.starts_with([' ', '\t']))
                .map(str::trim_start)
                .unwrap_or(trimmed);
            let key = without_dash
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BlockScalarStyle {
    Literal,
    Folded,
}

/// Parse a YAML block scalar header (`|`, `|-`, `|+`, `|2`, `|-2`, `|2-`, `>`, `>-`, `>2`, ...),
/// ignoring an optional trailing `# comment` separated by whitespace.
fn parse_block_scalar_header(raw: &str) -> Option<BlockScalarStyle> {
    let header_part = match raw.find('#') {
        Some(pos) => {
            // In YAML, a comment after a block header must be preceded by whitespace.
            if pos == 0 || !raw[..pos].ends_with([' ', '\t']) {
                return None;
            }
            raw[..pos].trim()
        }
        None => raw.trim(),
    };
    let mut chars = header_part.chars();
    let style = match chars.next()? {
        '|' => BlockScalarStyle::Literal,
        '>' => BlockScalarStyle::Folded,
        _ => return None,
    };
    let mut saw_chomp = false;
    let mut saw_indent = false;
    for ch in chars {
        match ch {
            '+' | '-' if !saw_chomp => saw_chomp = true,
            '1'..='9' if !saw_indent => saw_indent = true,
            _ => return None,
        }
    }
    Some(style)
}

/// Detect whether `raw_line` declares a `run:` mapping key (either `run:` or
/// `-   run:` with arbitrary whitespace after `-`), returning `(key_col, after_colon)`.
fn match_run_key(raw_line: &str) -> Option<(usize, &str)> {
    let indent = raw_line.len() - raw_line.trim_start_matches(' ').len();
    let rest = &raw_line[indent..];
    if let Some(after) = rest.strip_prefix("run:") {
        if after.is_empty() || after.starts_with([' ', '\t']) {
            return Some((indent, after));
        }
        return None;
    }
    if let Some(after_dash) = rest.strip_prefix('-') {
        if after_dash.starts_with([' ', '\t']) {
            let trimmed = after_dash.trim_start_matches([' ', '\t']);
            if let Some(after) = trimmed.strip_prefix("run:") {
                if after.is_empty() || after.starts_with([' ', '\t']) {
                    let key_col = indent + 1 + (after_dash.len() - trimmed.len());
                    return Some((key_col, after));
                }
            }
        }
    }
    None
}

fn strip_unquoted_yaml_comment(s: &str) -> &str {
    let bytes = s.as_bytes();
    for i in 0..bytes.len() {
        if bytes[i] == b'#' && (i == 0 || bytes[i - 1] == b' ' || bytes[i - 1] == b'\t') {
            return s[..i].trim_end();
        }
    }
    s.trim_end()
}

fn double_quoted_closes_on_line(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        if bytes[i] == b'"' {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn single_quoted_closes_on_line(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\'' {
            if i + 1 < bytes.len() && bytes[i + 1] == b'\'' {
                i += 2;
                continue;
            }
            return Some(i);
        }
        i += 1;
    }
    None
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ExtractedRunStep {
    start_line: usize,
    logical_commands: Vec<(usize, String)>,
    combined_script: String,
}

#[derive(Debug)]
struct ActiveRunStep {
    start_line: usize,
    key_indent: usize,
    mode: ActiveRunMode,
    raw_lines: Vec<(usize, String)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveRunMode {
    BlockScalar(BlockScalarStyle),
    /// `run:` with nothing on the same line; first indented line decides plain vs quoted.
    PendingMultiline,
    PlainContinuation,
    DoubleQuoted,
    SingleQuoted,
}

impl ActiveRunStep {
    fn finalize(self) -> Option<ExtractedRunStep> {
        let mut logical_commands: Vec<(usize, String)> = Vec::new();
        let mut combined_script = String::new();

        match self.mode {
            ActiveRunMode::BlockScalar(BlockScalarStyle::Literal) => {
                let mut cur_line_no: Option<usize> = None;
                let mut cur_cmd = String::new();
                for (line_no, raw) in self.raw_lines {
                    let trimmed = raw.trim();
                    if trimmed.is_empty() || trimmed.starts_with('#') {
                        continue;
                    }
                    cur_line_no.get_or_insert(line_no);
                    if let Some(without_bs) = trimmed.strip_suffix('\\') {
                        if !cur_cmd.is_empty() {
                            cur_cmd.push(' ');
                        }
                        cur_cmd.push_str(without_bs.trim_end());
                    } else {
                        if !cur_cmd.is_empty() {
                            cur_cmd.push(' ');
                        }
                        cur_cmd.push_str(trimmed);
                        let start = cur_line_no.take().unwrap_or(line_no);
                        if !combined_script.is_empty() {
                            combined_script.push('\n');
                        }
                        combined_script.push_str(&cur_cmd);
                        logical_commands.push((start, std::mem::take(&mut cur_cmd)));
                    }
                }
                if !cur_cmd.is_empty() {
                    let start = cur_line_no.unwrap_or(self.start_line);
                    if !combined_script.is_empty() {
                        combined_script.push('\n');
                    }
                    combined_script.push_str(&cur_cmd);
                    logical_commands.push((start, cur_cmd));
                }
            }
            ActiveRunMode::BlockScalar(BlockScalarStyle::Folded)
            | ActiveRunMode::PendingMultiline
            | ActiveRunMode::PlainContinuation
            | ActiveRunMode::DoubleQuoted
            | ActiveRunMode::SingleQuoted => {
                let mut folded = String::new();
                let mut first_line_no: Option<usize> = None;
                for (line_no, raw) in self.raw_lines {
                    let trimmed = raw.trim();
                    if trimmed.is_empty() || trimmed.starts_with('#') {
                        continue;
                    }
                    first_line_no.get_or_insert(line_no);
                    let piece = trimmed
                        .strip_suffix('\\')
                        .map(str::trim_end)
                        .unwrap_or(trimmed);
                    if !folded.is_empty() {
                        folded.push(' ');
                    }
                    folded.push_str(piece);
                }
                if !folded.is_empty() {
                    combined_script.push_str(&folded);
                    logical_commands.push((first_line_no.unwrap_or(self.start_line), folded));
                }
            }
        }

        if combined_script.is_empty() {
            return None;
        }
        Some(ExtractedRunStep {
            start_line: self.start_line,
            logical_commands,
            combined_script,
        })
    }
}

/// Extract all `run:` steps from a GitHub Actions workflow YAML, supporting:
/// - Literal & folded block scalars with optional chomping and indentation indicators (`|`, `|-`, `|2`, `|-2`, `>`, `>-`, `>2`, etc.)
/// - Multi-line plain and single/double-quoted scalars (both inline `run: ...` and next-line `run:\n  ...`)
/// - Arbitrary whitespace after `-` in sequence items (`-   run:`)
/// - Shell `\` line continuations and full-step command assembly.
fn extract_workflow_run_steps(yaml: &str) -> Vec<ExtractedRunStep> {
    let mut steps = Vec::new();
    let mut active: Option<ActiveRunStep> = None;

    for (idx, raw_line) in yaml.lines().enumerate() {
        let line_no = idx + 1;
        let trimmed = raw_line.trim();
        let indent = raw_line.len() - raw_line.trim_start_matches(' ').len();

        // Feed line to an active multi-line `run:` step if still inside its block.
        if let Some(mut cur) = active.take() {
            match cur.mode {
                ActiveRunMode::BlockScalar(_) => {
                    if trimmed.is_empty() {
                        active = Some(cur);
                        continue;
                    }
                    if indent > cur.key_indent {
                        cur.raw_lines.push((line_no, raw_line.to_string()));
                        active = Some(cur);
                        continue;
                    }
                    if let Some(done) = cur.finalize() {
                        steps.push(done);
                    }
                }
                ActiveRunMode::PendingMultiline => {
                    if trimmed.is_empty() || trimmed.starts_with('#') {
                        active = Some(cur);
                        continue;
                    }
                    if indent > cur.key_indent {
                        if let Some(after_dq) = trimmed.strip_prefix('"') {
                            if let Some(close) = double_quoted_closes_on_line(after_dq) {
                                cur.raw_lines.push((line_no, after_dq[..close].to_string()));
                                if let Some(done) = cur.finalize() {
                                    steps.push(done);
                                }
                            } else {
                                cur.mode = ActiveRunMode::DoubleQuoted;
                                cur.raw_lines.push((line_no, after_dq.to_string()));
                                active = Some(cur);
                            }
                        } else if let Some(after_sq) = trimmed.strip_prefix('\'') {
                            if let Some(close) = single_quoted_closes_on_line(after_sq) {
                                cur.raw_lines
                                    .push((line_no, after_sq[..close].replace("''", "'")));
                                if let Some(done) = cur.finalize() {
                                    steps.push(done);
                                }
                            } else {
                                cur.mode = ActiveRunMode::SingleQuoted;
                                cur.raw_lines.push((line_no, after_sq.replace("''", "'")));
                                active = Some(cur);
                            }
                        } else {
                            cur.mode = ActiveRunMode::PlainContinuation;
                            let cleaned = strip_unquoted_yaml_comment(trimmed);
                            cur.raw_lines.push((line_no, cleaned.to_string()));
                            active = Some(cur);
                        }
                        continue;
                    }
                    if let Some(done) = cur.finalize() {
                        steps.push(done);
                    }
                }
                ActiveRunMode::PlainContinuation => {
                    if trimmed.is_empty() {
                        active = Some(cur);
                        continue;
                    }
                    if indent > cur.key_indent {
                        if !trimmed.starts_with('#') {
                            let cleaned = strip_unquoted_yaml_comment(trimmed);
                            cur.raw_lines.push((line_no, cleaned.to_string()));
                        }
                        active = Some(cur);
                        continue;
                    }
                    if let Some(done) = cur.finalize() {
                        steps.push(done);
                    }
                }
                ActiveRunMode::DoubleQuoted => {
                    if let Some(close) = double_quoted_closes_on_line(trimmed) {
                        cur.raw_lines.push((line_no, trimmed[..close].to_string()));
                        if let Some(done) = cur.finalize() {
                            steps.push(done);
                        }
                    } else {
                        cur.raw_lines.push((line_no, trimmed.to_string()));
                        active = Some(cur);
                    }
                    continue;
                }
                ActiveRunMode::SingleQuoted => {
                    if let Some(close) = single_quoted_closes_on_line(trimmed) {
                        cur.raw_lines
                            .push((line_no, trimmed[..close].replace("''", "'")));
                        if let Some(done) = cur.finalize() {
                            steps.push(done);
                        }
                    } else {
                        cur.raw_lines.push((line_no, trimmed.replace("''", "'")));
                        active = Some(cur);
                    }
                    continue;
                }
            }
        }

        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }

        if let Some((key_indent, after_colon)) = match_run_key(raw_line) {
            let value = after_colon.trim_start();
            if value.is_empty() || value.starts_with('#') {
                active = Some(ActiveRunStep {
                    start_line: line_no,
                    key_indent,
                    mode: ActiveRunMode::PendingMultiline,
                    raw_lines: Vec::new(),
                });
            } else if let Some(style) = parse_block_scalar_header(value) {
                active = Some(ActiveRunStep {
                    start_line: line_no,
                    key_indent,
                    mode: ActiveRunMode::BlockScalar(style),
                    raw_lines: Vec::new(),
                });
            } else if let Some(after_dq) = value.strip_prefix('"') {
                let mut cur = ActiveRunStep {
                    start_line: line_no,
                    key_indent,
                    mode: ActiveRunMode::DoubleQuoted,
                    raw_lines: Vec::new(),
                };
                if let Some(close) = double_quoted_closes_on_line(after_dq) {
                    cur.raw_lines.push((line_no, after_dq[..close].to_string()));
                    if let Some(done) = cur.finalize() {
                        steps.push(done);
                    }
                } else {
                    cur.raw_lines.push((line_no, after_dq.to_string()));
                    active = Some(cur);
                }
            } else if let Some(after_sq) = value.strip_prefix('\'') {
                let mut cur = ActiveRunStep {
                    start_line: line_no,
                    key_indent,
                    mode: ActiveRunMode::SingleQuoted,
                    raw_lines: Vec::new(),
                };
                if let Some(close) = single_quoted_closes_on_line(after_sq) {
                    cur.raw_lines
                        .push((line_no, after_sq[..close].replace("''", "'")));
                    if let Some(done) = cur.finalize() {
                        steps.push(done);
                    }
                } else {
                    cur.raw_lines.push((line_no, after_sq.replace("''", "'")));
                    active = Some(cur);
                }
            } else {
                let cleaned = strip_unquoted_yaml_comment(value);
                active = Some(ActiveRunStep {
                    start_line: line_no,
                    key_indent,
                    mode: ActiveRunMode::PlainContinuation,
                    raw_lines: vec![(line_no, cleaned.to_string())],
                });
            }
        }
    }

    if let Some(cur) = active {
        if let Some(done) = cur.finalize() {
            steps.push(done);
        }
    }

    steps
}

fn check_mainnet_workflow_safety(
    repo_root: &Path,
    forbidden_spotcheck_paths: &BTreeSet<String>,
) -> Result<()> {
    let wf_dir = repo_root.join(".github/workflows");
    if !wf_dir.is_dir() {
        return Ok(());
    }

    let mut wf_files: Vec<_> = sorted_dir_entries(&wf_dir)?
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

        for step in extract_workflow_run_steps(&yaml) {
            let mut matched_full = false;
            for (line_no, cmd_line) in &step.logical_commands {
                for (full_path, basename) in &forbidden_basenames {
                    if cmd_line.contains(full_path) || cmd_line.contains(basename) {
                        matched_full = true;
                        violations.push(format!(
                            ".github/workflows/{wf_name}:{line_no}: non-manual CI workflow `run:` references manual Mainnet spotcheck `{full_path}` (`{cmd_line}`)"
                        ));
                    }
                }
                if cmd_line.contains("tests/live/")
                    && cmd_line.to_ascii_lowercase().contains("mainnet")
                {
                    matched_full = true;
                    violations.push(format!(
                        ".github/workflows/{wf_name}:{line_no}: non-manual CI workflow `run:` references tests/live/*mainnet* target (`{cmd_line}`)"
                    ));
                }
            }
            // Full-step checks catch cross-line split patterns (e.g. env vars or split args).
            if !matched_full {
                for (full_path, basename) in &forbidden_basenames {
                    if step.combined_script.contains(full_path)
                        || step.combined_script.contains(basename)
                    {
                        violations.push(format!(
                            ".github/workflows/{wf_name}:{}: non-manual CI workflow `run:` step references manual Mainnet spotcheck `{full_path}`",
                            step.start_line
                        ));
                    }
                }
            }
            if step.combined_script.contains("mainnet-smoke.ts")
                && step.combined_script.contains("--execute")
            {
                violations.push(format!(
                    ".github/workflows/{wf_name}:{}: non-manual CI workflow `run:` step must never invoke mainnet-smoke.ts with --execute",
                    step.start_line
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

    // 1. Validate unique normalized paths, non-empty metadata, tier/policy coherence, and zero phantom/symlink paths.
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
                "`{}` is a tests/live/*mainnet* file and must be in `entries` with tier=manual_mainnet_spotcheck, not `helpers`",
                helper.path
            ));
        }
        if !is_regular_non_symlink_file(&repo_root.join(&helper.path)) {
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
        if !is_regular_non_symlink_file(&repo_root.join(&entry.path)) {
            phantoms.push(format!("entry `{}`", entry.path));
        }
    }

    ensure!(
        phantoms.is_empty(),
        "{E2E_INVENTORY_REL_PATH}: phantom or symlink path(s) missing as regular files on disk:\n  - {}",
        phantoms.join("\n  - ")
    );

    // 2. Zero silent orphan test files across scanned directories.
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

    // 3. Bidirectional script parity against root package.json `scripts["test:unit"]` and `scripts["test:matrix"]`.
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

    let all_known_files: BTreeSet<&str> = disk_files
        .iter()
        .map(String::as_str)
        .chain(entry_map.keys().map(String::as_str))
        .chain(helper_paths.iter().map(String::as_str))
        .collect();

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
                if !matrix_targets
                    .iter()
                    .any(|pat| glob_matches(pat, &entry.path))
                {
                    script_parity_errors.push(format!(
                        "tier=localnet_matrix entry `{}` is not listed in package.json scripts[\"test:matrix\"] (`{test_matrix_cmd}`)",
                        entry.path
                    ));
                }
            }
            _ => {}
        }
    }

    let check_reverse_targets = |script_name: &str,
                                 targets: &[String],
                                 expected_tier: TestTier,
                                 errors: &mut Vec<String>| {
        for target in targets {
            let is_glob = target.contains('*') || target.contains('?');
            if !is_glob {
                if is_live_mainnet_file(target) {
                    errors.push(format!(
                        "package.json scripts[\"{script_name}\"] must never include live Mainnet file `{target}`"
                    ));
                    continue;
                }
                match entry_map.get(target) {
                    Some(entry) if entry.tier == expected_tier => {}
                    Some(entry) => errors.push(format!(
                        "package.json scripts[\"{script_name}\"] lists `{target}`, but {E2E_INVENTORY_REL_PATH} classifies it as {:?} instead of {:?}",
                        entry.tier, expected_tier
                    )),
                    None => errors.push(format!(
                        "package.json scripts[\"{script_name}\"] lists `{target}`, which is missing from {E2E_INVENTORY_REL_PATH} `entries`"
                    )),
                }
            } else {
                let mut matched_any = false;
                for &rel in &all_known_files {
                    if !glob_matches(target, rel) {
                        continue;
                    }
                    matched_any = true;
                    if is_live_mainnet_file(rel) {
                        errors.push(format!(
                            "package.json scripts[\"{script_name}\"] glob `{target}` matches live Mainnet file `{rel}`"
                        ));
                        continue;
                    }
                    match entry_map.get(rel) {
                        Some(entry) if entry.tier == expected_tier => {}
                        Some(entry) => errors.push(format!(
                            "package.json scripts[\"{script_name}\"] glob `{target}` matches `{rel}` whose tier is {:?} instead of {:?}",
                            entry.tier, expected_tier
                        )),
                        None => errors.push(format!(
                            "package.json scripts[\"{script_name}\"] glob `{target}` matches non-entry helper `{rel}`"
                        )),
                    }
                }
                if !matched_any {
                    errors.push(format!(
                        "package.json scripts[\"{script_name}\"] glob `{target}` matches zero tracked files"
                    ));
                }
            }
        }
    };

    check_reverse_targets(
        "test:unit",
        &unit_targets,
        TestTier::Unit,
        &mut script_parity_errors,
    );
    check_reverse_targets(
        "test:matrix",
        &matrix_targets,
        TestTier::LocalnetMatrix,
        &mut script_parity_errors,
    );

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
        write_file(root, "scripts/finalize-season.test.ts", "// scripts unit\n");
        write_file(root, "scripts/ops/mainnet-smoke.ts", "// readonly smoke\n");

        write_file(
            root,
            "package.json",
            r#"{
  "scripts": {
    "test:unit": "vitest run tests/rpc-endpoints.test.ts scripts/finalize-season.test.ts tests/unit/*.unit.test.ts",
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
                    path: "scripts/finalize-season.test.ts".to_string(),
                    tier: TestTier::Unit,
                    network_policy: NetworkPolicy::Offline,
                    command: "pnpm run test:unit".to_string(),
                    description: "Season finalizer unit test".to_string(),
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

        // M-3: xtask-guards.yml must watch both tests/** and scripts/** on push and PR.
        let wf = fs::read_to_string(root.join(".github/workflows/xtask-guards.yml"))
            .expect("read xtask-guards.yml");
        assert!(
            wf.matches("'tests/**'").count() >= 2 && wf.matches("'scripts/**'").count() >= 2,
            "xtask-guards.yml must watch tests/** and scripts/** on both pull_request and push"
        );
    }

    #[test]
    fn m1_path_normalization_rejects_dot_double_slash_and_backslashes() {
        for bad in [
            "",
            "./tests/game-matrix.ts",
            "tests/./game-matrix.ts",
            "tests//game-matrix.ts",
            "tests/../tests/game-matrix.ts",
            "/tests/game-matrix.ts",
            "tests/game-matrix.ts/",
            "tests\\game-matrix.ts",
        ] {
            assert!(
                validate_rel_path(bad, "test").is_err(),
                "expected invalid path `{bad}` to be rejected"
            );
        }
        assert!(validate_rel_path("tests/unit/sample.unit.test.ts", "test").is_ok());

        let (tmp, manifest) = build_synthetic_repo("xtask-e2e-inv-m1-alias");
        let mut aliased = manifest;
        for e in &mut aliased.entries {
            if e.path == "tests/game-matrix.ts" {
                e.path = "./tests/game-matrix.ts".to_string();
            }
        }
        let err = validate_e2e_inventory(&tmp.0, &aliased)
            .expect_err("non-canonical ./ path must fail")
            .to_string();
        assert!(
            err.contains("./tests/game-matrix.ts"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn m2_recursive_subdirs_unexpected_tests_subdir_scripts_tests_and_live_mainnet_matching() {
        let (tmp, manifest) = build_synthetic_repo("xtask-e2e-inv-m2");
        validate_e2e_inventory(&tmp.0, &manifest).expect("baseline synthetic manifest must pass");

        // 1. Nested orphan inside tests/unit/sub/, tests/live/sub/, scripts/e2e/sub/ must fail.
        for nested in [
            "tests/unit/nested/orphan.unit.test.ts",
            "tests/live/nested/orphan.mts",
            "scripts/e2e/nested/orphan.sh",
            "scripts/extra-orphan.test.mjs",
        ] {
            write_file(&tmp.0, nested, "// nested orphan\n");
            let err = validate_e2e_inventory(&tmp.0, &manifest)
                .unwrap_err()
                .to_string();
            assert!(
                err.contains(nested),
                "expected orphan `{nested}` to fail, got: {err}"
            );
            fs::remove_file(tmp.0.join(nested)).unwrap();
        }

        // Clean up empty nested dirs created above.
        let _ = fs::remove_dir(tmp.0.join("tests/unit/nested"));
        let _ = fs::remove_dir(tmp.0.join("tests/live/nested"));
        let _ = fs::remove_dir(tmp.0.join("scripts/e2e/nested"));

        // 2. Unexpected subdirectory under tests/ must fail closed.
        write_file(&tmp.0, "tests/rogue-suite/secret.ts", "// rogue\n");
        let err = validate_e2e_inventory(&tmp.0, &manifest)
            .expect_err("unexpected subdir under tests/ must fail")
            .to_string();
        assert!(err.contains("tests/rogue-suite"), "unexpected error: {err}");
        fs::remove_dir_all(tmp.0.join("tests/rogue-suite")).unwrap();

        // 3. Case-insensitive and nested/multi-extension is_live_mainnet_file checks.
        assert!(is_live_mainnet_file("tests/live/foo-MAINNET.mts"));
        assert!(is_live_mainnet_file("tests/live/sub/MainnetProbe.sh"));
        assert!(is_live_mainnet_file("tests/live/mainnet/run.mjs"));
        assert!(!is_live_mainnet_file("tests/live/mainnet-notes.md"));
        assert!(!is_live_mainnet_file("scripts/ops/mainnet-smoke.ts"));

        // Nested uppercase MAINNET .sh under tests/live/ misclassified as devnet_live must fail.
        write_file(
            &tmp.0,
            "tests/live/sub/RUN-MAINNET.sh",
            "#!/usr/bin/env bash\n",
        );
        let mut misclassified = manifest;
        misclassified.entries.push(InventoryEntry {
            path: "tests/live/sub/RUN-MAINNET.sh".to_string(),
            tier: TestTier::DevnetLive,
            network_policy: NetworkPolicy::PublicTestnet,
            command: "bash tests/live/sub/RUN-MAINNET.sh".to_string(),
            description: "Misclassified nested mainnet shell script".to_string(),
        });
        let err = validate_e2e_inventory(&tmp.0, &misclassified)
            .expect_err("nested uppercase MAINNET .sh misclassified as devnet_live must fail")
            .to_string();
        assert!(
            err.contains("tests/live/sub/RUN-MAINNET.sh")
                && err.contains("manual_mainnet_spotcheck"),
            "unexpected error: {err}"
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
        let mut overlap = manifest;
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
    fn l1_glob_boundary_and_reverse_package_json_glob_parity() {
        // L-1 glob boundary regression tests.
        assert!(!glob_matches("a/**/b", "a/xb"));
        assert!(!glob_matches("a/**/b", "a/x/yb"));
        assert!(!glob_matches("**/b", "xb"));
        assert!(glob_matches("a/**/b", "a/b"));
        assert!(glob_matches("a/**/b", "a/c/b"));
        assert!(glob_matches("a/**/b", "a/c/d/b"));
        assert!(glob_matches("**/b", "b"));
        assert!(glob_matches("**/b", "x/y/b"));
        assert!(glob_matches(
            "tests/unit/*.unit.test.ts",
            "tests/unit/a.unit.test.ts"
        ));
        assert!(!glob_matches(
            "tests/unit/*.unit.test.ts",
            "tests/unit/sub/a.unit.test.ts"
        ));

        let (tmp, manifest) = build_synthetic_repo("xtask-e2e-inv-l1-parity");

        // Forward parity: tier=unit file not covered by scripts["test:unit"].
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

        // Forward parity: tier=localnet_matrix file not listed in scripts["test:matrix"].
        write_file(&tmp.0, "tests/unlisted-matrix.ts", "// matrix\n");
        let mut bad_matrix = manifest.clone();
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
        fs::remove_file(tmp.0.join("tests/unlisted-matrix.ts")).unwrap();

        // Reverse glob parity: test:unit glob accidentally matching tests/live/*mainnet*.ts must fail.
        write_file(
            &tmp.0,
            "package.json",
            r#"{
  "scripts": {
    "test:unit": "vitest run tests/rpc-endpoints.test.ts scripts/finalize-season.test.ts tests/unit/*.unit.test.ts tests/live/*.ts",
    "test:matrix": "vitest run tests/game-matrix.ts"
  }
}
"#,
        );
        let err = validate_e2e_inventory(&tmp.0, &manifest)
            .expect_err("test:unit glob matching live Mainnet/devnet files must fail")
            .to_string();
        assert!(
            err.contains("tests/live/sample-mainnet.ts") && err.contains("test:unit"),
            "unexpected error: {err}"
        );

        // Reverse glob parity: test:matrix glob matching non-matrix standalone suite must fail.
        write_file(
            &tmp.0,
            "package.json",
            r#"{
  "scripts": {
    "test:unit": "vitest run tests/rpc-endpoints.test.ts scripts/finalize-season.test.ts tests/unit/*.unit.test.ts",
    "test:matrix": "vitest run tests/*-matrix.ts tests/xchain-*.ts"
  }
}
"#,
        );
        let err = validate_e2e_inventory(&tmp.0, &manifest)
            .expect_err("test:matrix glob matching localnet_standalone must fail")
            .to_string();
        assert!(
            err.contains("tests/xchain-dual-localnet.ts") && err.contains("test:matrix"),
            "unexpected error: {err}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn l2_rejects_symlinks_in_scanned_dirs_and_manifest_entries() {
        use std::os::unix::fs::symlink;

        let (tmp, manifest) = build_synthetic_repo("xtask-e2e-inv-l2-symlink");
        validate_e2e_inventory(&tmp.0, &manifest).expect("baseline passes");

        // 1. Untracked symlink inside tests/unit/ must fail closed.
        let target = tmp.0.join("tests/unit/sample.unit.test.ts");
        let link = tmp.0.join("tests/unit/linked.unit.test.ts");
        symlink(&target, &link).expect("create symlink");
        let err = validate_e2e_inventory(&tmp.0, &manifest)
            .expect_err("symlink inside scanned dir must fail")
            .to_string();
        assert!(
            err.contains("symlinks are forbidden")
                && err.contains("tests/unit/linked.unit.test.ts"),
            "unexpected error: {err}"
        );

        // 2. Even if registered in manifest entries, a symlink must fail phantom/regular-file check.
        let mut with_link = manifest;
        with_link.entries.push(InventoryEntry {
            path: "tests/unit/linked.unit.test.ts".to_string(),
            tier: TestTier::Unit,
            network_policy: NetworkPolicy::Offline,
            command: "pnpm run test:unit".to_string(),
            description: "Symlinked unit test".to_string(),
        });
        let err = validate_e2e_inventory(&tmp.0, &with_link)
            .expect_err("registered symlink entry must fail regular-file check")
            .to_string();
        assert!(
            err.contains("tests/unit/linked.unit.test.ts"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn m4_rejects_mainnet_safety_violations_across_workflow_call_yaml_variants_and_continuations() {
        let (tmp, manifest) = build_synthetic_repo("xtask-e2e-inv-m4-mainnet");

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

        // 2. Strictly workflow_dispatch-only workflow + comments in push workflow are allowed.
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
            .expect("workflow_dispatch-only and commented lines must not fail");

        // 3. Reusable `workflow_call` workflow MUST NOT be exempted from Mainnet safety!
        write_file(
            &tmp.0,
            ".github/workflows/_reusable-bad.yml",
            r#"name: Reusable Bad
on:
  workflow_call:
jobs:
  boom:
    runs-on: ubuntu-latest
    steps:
      -   run: |2
            npx tsx tests/live/sample-mainnet.ts
"#,
        );
        let err = validate_e2e_inventory(&tmp.0, &manifest)
            .expect_err("workflow_call reusable workflow running mainnet spotcheck must fail")
            .to_string();
        assert!(
            err.contains("_reusable-bad.yml") && err.contains("tests/live/sample-mainnet.ts"),
            "unexpected error: {err}"
        );
        fs::remove_file(tmp.0.join(".github/workflows/_reusable-bad.yml")).unwrap();

        // 4. Multi-line `run:\n  ...` plain scalar + `|-2` indentation indicator must be caught.
        write_file(
            &tmp.0,
            ".github/workflows/multiline-plain.yml",
            r#"name: Multiline Plain
on: push
jobs:
  boom:
    runs-on: ubuntu-latest
    steps:
      - name: Split plain scalar
        run:
          npx tsx
          tests/live/sample-mainnet.ts
"#,
        );
        let err = validate_e2e_inventory(&tmp.0, &manifest)
            .expect_err("multi-line plain run: scalar must be caught")
            .to_string();
        assert!(
            err.contains("multiline-plain.yml") && err.contains("tests/live/sample-mainnet.ts"),
            "unexpected error: {err}"
        );
        fs::remove_file(tmp.0.join(".github/workflows/multiline-plain.yml")).unwrap();

        // 5. Split `mainnet-smoke.ts` + `--execute` across shell `\` continuation or folded `>-` MUST fail!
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
      - name: Sneaky execute via backslash continuation
        run: |-2
            pnpm exec tsx scripts/ops/mainnet-smoke.ts \
              --execute
"#,
        );
        let err = validate_e2e_inventory(&tmp.0, &manifest)
            .expect_err("split mainnet-smoke.ts --execute must fail")
            .to_string();
        assert!(
            err.contains("mainnet-smoke.yml") && err.contains("--execute"),
            "unexpected error: {err}"
        );

        // 6. Folded `>-2` splitting `mainnet-smoke.ts` and `--execute` across lines MUST also fail!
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
      -   run: >-2
            pnpm exec tsx
            scripts/ops/mainnet-smoke.ts
            --execute
"#,
        );
        let err = validate_e2e_inventory(&tmp.0, &manifest)
            .expect_err("folded >-2 mainnet-smoke.ts --execute must fail")
            .to_string();
        assert!(
            err.contains("mainnet-smoke.yml") && err.contains("--execute"),
            "unexpected error: {err}"
        );

        // 7. Multi-line double-quoted `run:` scalar MUST also be caught!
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
      - run: "pnpm exec tsx
          scripts/ops/mainnet-smoke.ts
          --execute"
"#,
        );
        let err = validate_e2e_inventory(&tmp.0, &manifest)
            .expect_err("multi-line double-quoted mainnet-smoke.ts --execute must fail")
            .to_string();
        assert!(
            err.contains("mainnet-smoke.yml") && err.contains("--execute"),
            "unexpected error: {err}"
        );
    }
}
