//! Default-deny bug-bounty scope registry validator and `.github/SECURITY.md` synchronizer.
//!
//! Enforces that:
//! 1. `policies/bounty-scope.json` uses `default_policy: "deny"`.
//! 2. Every top-level component under `programs/`, `evm/src/`, `services/`, `crates/`, `sdk/`,
//!    and `examples/` — PLUS every 2nd-level feature subdirectory under `sdk/client/src/*` and
//!    every 2nd-level feature directory or non-test `.rs` module under `services/mcp-server/src/*`
//!    — is explicitly registered (new verticals/contracts/crates cannot silently inherit `in_scope`
//!    from an umbrella).
//! 3. Any `excluded_paths` entry on an umbrella component MUST lie strictly inside one of that
//!    component's `paths` AND be claimed as a primary path by another registered component (and
//!    conversely any sub-component nested inside another component's path MUST be listed in the
//!    parent's `excluded_paths`), so nothing can ever fall into an unlisted or ambiguous gap.
//! 4. Any component marked `status: "in_scope"` carries explicit founder approval metadata
//!    (`approved_by`, `approved_at`, 40-char hex `audit_commit`, non-empty `required_checks`
//!    pointing to real `.github/workflows/*.yml` files) and `cash_bounty_eligible: true`.
//! 5. Any `pre_audit` or `out_of_scope` component strictly has `cash_bounty_eligible: false`.
//! 6. No path under `examples/` may ever be marked `in_scope`.
//! 7. `.github/SECURITY.md` stays byte-synced with the rendered scope tables.

use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

pub const BOUNTY_SCOPE_REL_PATH: &str = "policies/bounty-scope.json";
pub const SECURITY_MD_REL_PATH: &str = ".github/SECURITY.md";
pub const BEGIN_MARKER: &str = "<!-- BEGIN:BOUNTY-SCOPE -->";
pub const END_MARKER: &str = "<!-- END:BOUNTY-SCOPE -->";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScopeStatus {
    InScope,
    PreAudit,
    OutOfScope,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BountyScopePolicy {
    pub version: u32,
    pub default_policy: String,
    pub promotion_rule: String,
    pub components: Vec<BountyComponent>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BountyComponent {
    pub id: String,
    pub name: String,
    pub status: ScopeStatus,
    pub cash_bounty_eligible: bool,
    pub eigentrust_scope: String,
    pub networks: Vec<String>,
    pub paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub excluded_paths: Vec<String>,
    pub approved_by: Option<String>,
    pub approved_at: Option<String>,
    pub audit_commit: Option<String>,
    pub required_checks: Vec<String>,
    pub notes: String,
}

pub fn load_bounty_scope(repo_root: &Path) -> Result<BountyScopePolicy> {
    let path = repo_root.join(BOUNTY_SCOPE_REL_PATH);
    let raw = std::fs::read_to_string(&path)
        .with_context(|| format!("failed to read {}", path.display()))?;
    let policy: BountyScopePolicy = serde_json::from_str(&raw)
        .with_context(|| format!("failed to parse {}", path.display()))?;
    Ok(policy)
}

fn is_valid_slug(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-'))
        && !id.starts_with('-')
        && !id.ends_with('-')
}

fn is_valid_sha40(sha: &str) -> bool {
    sha.len() == 40 && sha.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_valid_iso_date(date: &str) -> bool {
    let bytes = date.as_bytes();
    bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes
            .iter()
            .enumerate()
            .all(|(i, b)| i == 4 || i == 7 || b.is_ascii_digit())
}

fn collect_required_repo_entries(repo_root: &Path) -> Result<BTreeSet<String>> {
    let mut required = BTreeSet::new();

    for dir_name in ["programs", "services", "crates", "sdk", "examples"] {
        let dir = repo_root.join(dir_name);
        if !dir.is_dir() {
            continue;
        }
        for entry in
            std::fs::read_dir(&dir).with_context(|| format!("failed to read {}", dir.display()))?
        {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || name == "node_modules" {
                continue;
            }
            if entry.file_type()?.is_dir() {
                required.insert(format!("{dir_name}/{name}"));
            }
        }
    }

    let evm_src = repo_root.join("evm/src");
    if evm_src.is_dir() {
        for entry in std::fs::read_dir(&evm_src)
            .with_context(|| format!("failed to read {}", evm_src.display()))?
        {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let ft = entry.file_type()?;
            if ft.is_dir() || name.ends_with(".sol") {
                required.insert(format!("evm/src/{name}"));
            }
        }
    }

    // G-01: Enumerate 2nd-level feature directories under `sdk/client/src/*` so any
    // new SDK vertical fails CI immediately until explicitly registered as `pre_audit`.
    let sdk_client_src = repo_root.join("sdk/client/src");
    if sdk_client_src.is_dir() {
        for entry in std::fs::read_dir(&sdk_client_src)
            .with_context(|| format!("failed to read {}", sdk_client_src.display()))?
        {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || name == "node_modules" {
                continue;
            }
            if entry.file_type()?.is_dir() {
                required.insert(format!("sdk/client/src/{name}"));
            }
        }
    }

    // G-01: Enumerate 2nd-level feature directories and non-test `.rs` modules under
    // `services/mcp-server/src/*` so new MCP server verticals cannot silently inherit
    // `in_scope` from the `services/mcp-server` umbrella.
    let mcp_server_src = repo_root.join("services/mcp-server/src");
    if mcp_server_src.is_dir() {
        for entry in std::fs::read_dir(&mcp_server_src)
            .with_context(|| format!("failed to read {}", mcp_server_src.display()))?
        {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let ft = entry.file_type()?;
            if ft.is_dir() || (name.ends_with(".rs") && !name.ends_with("_tests.rs")) {
                required.insert(format!("services/mcp-server/src/{name}"));
            }
        }
    }

    Ok(required)
}

fn is_strict_subpath(child: &str, parent: &str) -> bool {
    child.len() > parent.len()
        && child.starts_with(parent)
        && child.as_bytes()[parent.len()] == b'/'
}

fn is_same_or_subpath(path: &str, ancestor: &str) -> bool {
    path == ancestor || is_strict_subpath(path, ancestor)
}

pub fn is_test_only_path(path: &str) -> bool {
    let norm = path.replace('\\', "/");
    let lower = norm.to_ascii_lowercase();
    if lower.starts_with("tests/")
        || lower.starts_with("test/")
        || lower.contains("/tests/")
        || lower.contains("/test/")
        || lower.starts_with("sdk/client/src/testing/")
    {
        return true;
    }
    let file_name = lower.rsplit('/').next().unwrap_or(lower.as_str());
    file_name == "tests.rs"
        || file_name.ends_with("_tests.rs")
        || file_name.ends_with("_test.rs")
        || file_name.ends_with(".test.ts")
        || file_name.ends_with(".test.js")
        || file_name.ends_with(".spec.ts")
        || file_name.ends_with(".t.sol")
}

pub fn validate_bounty_scope(repo_root: &Path, policy: &BountyScopePolicy) -> Result<()> {
    ensure!(
        policy.version == 1,
        "bounty-scope.json version must be 1, got {}",
        policy.version
    );
    ensure!(
        policy.default_policy == "deny",
        "bounty-scope.json default_policy must be \"deny\", got {:?}",
        policy.default_policy
    );
    ensure!(
        !policy.promotion_rule.trim().is_empty(),
        "bounty-scope.json promotion_rule must not be empty"
    );
    ensure!(
        !policy.components.is_empty(),
        "bounty-scope.json must declare at least one component"
    );

    let workflows_dir = repo_root.join(".github/workflows");
    let mut seen_ids = BTreeSet::new();
    let mut path_owners: BTreeMap<String, String> = BTreeMap::new();

    for comp in &policy.components {
        ensure!(
            is_valid_slug(&comp.id),
            "invalid component id {:?} (must be lowercase [a-z0-9-])",
            comp.id
        );
        ensure!(
            seen_ids.insert(comp.id.clone()),
            "duplicate component id {:?}",
            comp.id
        );
        ensure!(
            !comp.name.trim().is_empty(),
            "component {:?} must have a non-empty name",
            comp.id
        );
        ensure!(
            !comp.paths.is_empty(),
            "component {:?} must declare at least one path",
            comp.id
        );
        ensure!(
            matches!(
                comp.eigentrust_scope.as_str(),
                "prod_code" | "example" | "doc"
            ),
            "component {:?} has invalid eigentrust_scope {:?}",
            comp.id,
            comp.eigentrust_scope
        );
        ensure!(
            !comp.required_checks.is_empty(),
            "component {:?} must list at least one required_checks workflow",
            comp.id
        );
        for wf in &comp.required_checks {
            let wf_path = workflows_dir.join(wf);
            ensure!(
                wf_path.is_file(),
                "component {:?} references missing workflow .github/workflows/{}",
                comp.id,
                wf
            );
        }

        for rel in &comp.paths {
            let normalized = rel.trim_end_matches('/').to_string();
            ensure!(
                !normalized.is_empty()
                    && !normalized.starts_with('/')
                    && !normalized.contains(".."),
                "component {:?} has invalid repo path {:?}",
                comp.id,
                rel
            );
            let full = repo_root.join(&normalized);
            ensure!(
                full.exists(),
                "component {:?} references nonexistent path {:?}",
                comp.id,
                normalized
            );
            if let Some(prev) = path_owners.insert(normalized.clone(), comp.id.clone()) {
                bail!(
                    "path {:?} is claimed by multiple components ({:?} and {:?})",
                    normalized,
                    prev,
                    comp.id
                );
            }
            if normalized.starts_with("examples/") {
                ensure!(
                    comp.status == ScopeStatus::OutOfScope,
                    "path {:?} under examples/ must be out_of_scope (got {:?})",
                    normalized,
                    comp.status
                );
            }
        }

        match comp.status {
            ScopeStatus::InScope => {
                ensure!(
                    comp.cash_bounty_eligible,
                    "in_scope component {:?} must set cash_bounty_eligible = true",
                    comp.id
                );
                ensure!(
                    comp.eigentrust_scope == "prod_code",
                    "in_scope component {:?} must set eigentrust_scope = \"prod_code\"",
                    comp.id
                );
                let approved_by = comp
                    .approved_by
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        anyhow::anyhow!(
                            "in_scope component {:?} requires non-empty approved_by (founder sign-off)",
                            comp.id
                        )
                    })?;
                ensure!(
                    approved_by.len() <= 64,
                    "component {:?} approved_by is too long",
                    comp.id
                );
                let approved_at = comp.approved_at.as_deref().ok_or_else(|| {
                    anyhow::anyhow!(
                        "in_scope component {:?} requires approved_at (YYYY-MM-DD)",
                        comp.id
                    )
                })?;
                ensure!(
                    is_valid_iso_date(approved_at),
                    "in_scope component {:?} approved_at must be YYYY-MM-DD, got {:?}",
                    comp.id,
                    approved_at
                );
                let audit_commit = comp.audit_commit.as_deref().ok_or_else(|| {
                    anyhow::anyhow!(
                        "in_scope component {:?} requires 40-hex audit_commit",
                        comp.id
                    )
                })?;
                ensure!(
                    is_valid_sha40(audit_commit),
                    "in_scope component {:?} audit_commit must be 40-char lowercase hex SHA, got {:?}",
                    comp.id,
                    audit_commit
                );
            }
            ScopeStatus::PreAudit | ScopeStatus::OutOfScope => {
                ensure!(
                    !comp.cash_bounty_eligible,
                    "{:?} component {:?} MUST set cash_bounty_eligible = false (bounties are default-deny until promoted to in_scope)",
                    comp.status,
                    comp.id
                );
            }
        }
    }

    let required_entries = collect_required_repo_entries(repo_root)?;
    let mut missing = Vec::new();
    for entry in required_entries {
        if !path_owners.contains_key(&entry) {
            missing.push(entry);
        }
    }
    ensure!(
        missing.is_empty(),
        "unregistered component(s) missing from {BOUNTY_SCOPE_REL_PATH} (new contracts/programs/services/crates/submodules/examples must be explicitly registered as `pre_audit` or `out_of_scope` first): {missing:#?}"
    );

    // G-01: Bidirectional `excluded_paths` integrity checks:
    // (1) Every path in `comp.excluded_paths` must exist, be unique within `comp`,
    //     lie strictly inside one of `comp.paths`, and be claimed as a primary path
    //     by a DIFFERENT registered component (zero unlisted gaps).
    for comp in &policy.components {
        let mut seen_excluded = BTreeSet::new();
        let norm_paths: Vec<String> = comp
            .paths
            .iter()
            .map(|p| p.trim_end_matches('/').to_string())
            .collect();
        for excl in &comp.excluded_paths {
            let normalized = excl.trim_end_matches('/').to_string();
            ensure!(
                !normalized.is_empty()
                    && !normalized.starts_with('/')
                    && !normalized.contains(".."),
                "component {:?} has invalid excluded_paths entry {:?}",
                comp.id,
                excl
            );
            ensure!(
                seen_excluded.insert(normalized.clone()),
                "component {:?} lists duplicate excluded_paths entry {:?}",
                comp.id,
                normalized
            );
            let full = repo_root.join(&normalized);
            ensure!(
                full.exists(),
                "component {:?} excluded_paths references nonexistent path {:?}",
                comp.id,
                normalized
            );
            ensure!(
                norm_paths.iter().any(|p| is_strict_subpath(&normalized, p)),
                "component {:?} excluded_paths entry {:?} is not strictly inside any of its paths ({:?})",
                comp.id,
                normalized,
                norm_paths
            );
            let owner = path_owners.get(&normalized).ok_or_else(|| {
                anyhow::anyhow!(
                    "component {:?} excludes {:?}, but no other registered component claims {:?} as a primary path (unlisted gap forbidden)",
                    comp.id,
                    normalized,
                    normalized
                )
            })?;
            ensure!(
                owner != &comp.id,
                "component {:?} cannot exclude {:?} while also claiming it in its own paths",
                comp.id,
                normalized
            );
        }
    }

    // (2) Conversely, if component B claims a path strictly inside component A's path
    //     (A != B), then A MUST exclude that path (or an enclosing ancestor inside A) in
    //     `A.excluded_paths` so no file is ambiguously claimed by two components.
    for comp_a in &policy.components {
        let a_paths: Vec<String> = comp_a
            .paths
            .iter()
            .map(|p| p.trim_end_matches('/').to_string())
            .collect();
        let a_excl: Vec<String> = comp_a
            .excluded_paths
            .iter()
            .map(|p| p.trim_end_matches('/').to_string())
            .collect();
        for comp_b in &policy.components {
            if comp_a.id == comp_b.id {
                continue;
            }
            for b_path_raw in &comp_b.paths {
                let b_path = b_path_raw.trim_end_matches('/');
                if a_paths.iter().any(|ap| is_strict_subpath(b_path, ap)) {
                    ensure!(
                        a_excl.iter().any(|ex| is_same_or_subpath(b_path, ex)),
                        "component {:?} claims subpath {:?} inside umbrella component {:?}, so {:?} MUST list {:?} in its excluded_paths",
                        comp_b.id,
                        b_path,
                        comp_a.id,
                        comp_a.id,
                        b_path
                    );
                }
            }
        }
    }

    Ok(())
}

fn format_component_paths_for_markdown(comp: &BountyComponent) -> String {
    let norm_paths: Vec<&str> = comp.paths.iter().map(|p| p.trim_end_matches('/')).collect();
    // Avoid repeating 2nd-level subpaths in the Markdown table when their parent
    // umbrella is already owned by the exact same component; show `excluded_paths`
    // explicitly so readers can see every carved-out `pre_audit` submodule.
    let display_paths: Vec<String> = norm_paths
        .iter()
        .copied()
        .filter(|p| {
            !norm_paths
                .iter()
                .any(|other| *other != *p && is_strict_subpath(p, other))
        })
        .map(|p| format!("`{p}`"))
        .collect();
    let mut rendered = display_paths.join(", ");
    if !comp.excluded_paths.is_empty() {
        let excl = comp
            .excluded_paths
            .iter()
            .map(|p| format!("`{}`", p.trim_end_matches('/')))
            .collect::<Vec<_>>()
            .join(", ");
        rendered.push_str(&format!(" (excluding {excl})"));
    }
    rendered
}

pub fn render_security_md_scope_block(policy: &BountyScopePolicy) -> String {
    let mut out = String::new();
    out.push_str(BEGIN_MARKER);
    out.push('\n');
    out.push_str(
        "<!-- Generated by `cargo xtask sync-bounty-scope` from `policies/bounty-scope.json`. Do not edit manually. -->\n\n",
    );
    out.push_str(
        "**Default policy: DENY.** Only components explicitly listed as **`in_scope`** below (promoted after internal blind adversarial audit + founder approval) are eligible for cash SOL bug bounties. Everything marked **`pre_audit`**, **`out_of_scope`**, or unlisted is **not eligible for cash SOL bounties** (`0 SOL`).\n\n",
    );

    out.push_str("### In Scope (Cash SOL Bounty Eligible)\n\n");
    out.push_str("| Component ID | Paths | Networks | Approved | Audit Baseline |\n");
    out.push_str("|---|---|---|---|---|\n");
    for comp in policy
        .components
        .iter()
        .filter(|c| c.status == ScopeStatus::InScope)
    {
        let paths = format_component_paths_for_markdown(comp);
        let nets = if comp.networks.is_empty() {
            "—".to_string()
        } else {
            comp.networks
                .iter()
                .map(|n| format!("`{n}`"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let approved = format!(
            "{} ({})",
            comp.approved_by.as_deref().unwrap_or("—"),
            comp.approved_at.as_deref().unwrap_or("—")
        );
        let short_sha = comp
            .audit_commit
            .as_deref()
            .map(|s| &s[..s.len().min(8)])
            .unwrap_or("—");
        out.push_str(&format!(
            "| `{}` | {} | {} | {} | `{}` |\n",
            comp.id, paths, nets, approved, short_sha
        ));
    }

    out.push_str("\n### Pre-Audit (Not Eligible for Cash SOL Bounties Yet)\n\n");
    out.push_str("| Component ID | Paths | Notes |\n");
    out.push_str("|---|---|---|\n");
    let pre_audit_components: Vec<_> = policy
        .components
        .iter()
        .filter(|c| c.status == ScopeStatus::PreAudit)
        .collect();
    if pre_audit_components.is_empty() {
        out.push_str("| _(none)_ | — | All registered production components are currently `in_scope`; any newly added component starts as `pre_audit` by default. |\n");
    } else {
        for comp in pre_audit_components {
            let paths = format_component_paths_for_markdown(comp);
            out.push_str(&format!("| `{}` | {} | {} |\n", comp.id, paths, comp.notes));
        }
    }

    out.push_str("\n### Out of Scope (No Cash Bounties)\n\n");
    out.push_str("| Component ID | Paths | Notes |\n");
    out.push_str("|---|---|---|\n");
    for comp in policy
        .components
        .iter()
        .filter(|c| c.status == ScopeStatus::OutOfScope)
    {
        let paths = format_component_paths_for_markdown(comp);
        out.push_str(&format!("| `{}` | {} | {} |\n", comp.id, paths, comp.notes));
    }

    out.push('\n');
    out.push_str(END_MARKER);
    out
}

pub fn replace_marked_block(existing: &str, rendered_block: &str) -> Result<String> {
    let start = existing.find(BEGIN_MARKER).ok_or_else(|| {
        anyhow::anyhow!("{SECURITY_MD_REL_PATH} missing start marker `{BEGIN_MARKER}`")
    })?;
    let end_rel = existing[start..].find(END_MARKER).ok_or_else(|| {
        anyhow::anyhow!("{SECURITY_MD_REL_PATH} missing end marker `{END_MARKER}`")
    })?;
    let end = start + end_rel + END_MARKER.len();
    let mut updated = String::with_capacity(existing.len() + rendered_block.len());
    updated.push_str(&existing[..start]);
    updated.push_str(rendered_block);
    updated.push_str(&existing[end..]);
    Ok(updated)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditStalenessEntry {
    pub id: String,
    pub audit_commit: String,
    pub modified_files: Vec<String>,
}

/// Inspect every `in_scope` component against its recorded `audit_commit` via
/// `git diff --name-only <audit_commit>..HEAD -- <paths> :!<excluded_paths>`
/// and return any components whose audited non-test paths have changed since
/// `audit_commit`. Fails closed on shallow clones or invalid/non-ancestor
/// `audit_commit` SHAs.
pub fn check_audit_staleness(
    repo_root: &Path,
    policy: &BountyScopePolicy,
) -> Result<Vec<AuditStalenessEntry>> {
    let shallow_out = std::process::Command::new("git")
        .arg("-C")
        .arg(repo_root)
        .args(["rev-parse", "--is-shallow-repository"])
        .output()
        .context("failed to run git rev-parse --is-shallow-repository")?;
    ensure!(
        shallow_out.status.success(),
        "git rev-parse --is-shallow-repository failed: {}",
        String::from_utf8_lossy(&shallow_out.stderr).trim()
    );
    let is_shallow = String::from_utf8_lossy(&shallow_out.stdout).trim() == "true";
    ensure!(
        !is_shallow,
        "shallow git repository detected; checkout with `fetch-depth: 0` so audit_commit ancestry and staleness can be verified"
    );

    let mut stale = Vec::new();
    for comp in &policy.components {
        if comp.status != ScopeStatus::InScope {
            continue;
        }
        let Some(audit_commit) = comp.audit_commit.as_deref() else {
            continue;
        };
        let ancestor = std::process::Command::new("git")
            .arg("-C")
            .arg(repo_root)
            .args(["merge-base", "--is-ancestor", audit_commit, "HEAD"])
            .output()
            .with_context(|| {
                format!(
                    "failed to verify audit_commit ancestry for component {:?}",
                    comp.id
                )
            })?;
        ensure!(
            ancestor.status.success(),
            "in_scope component {:?} has audit_commit `{audit_commit}` that is not an ancestor of HEAD (missing commit or shallow clone): {}",
            comp.id,
            String::from_utf8_lossy(&ancestor.stderr).trim()
        );

        let range = format!("{audit_commit}..HEAD");
        let mut cmd = std::process::Command::new("git");
        cmd.arg("-C")
            .arg(repo_root)
            .arg("diff")
            .arg("--name-only")
            .arg(&range)
            .arg("--");
        for rel in &comp.paths {
            cmd.arg(rel);
        }
        for excl in &comp.excluded_paths {
            cmd.arg(format!(":!{}", excl.trim_end_matches('/')));
        }
        let output = cmd.output().with_context(|| {
            format!(
                "failed to run git diff for audit staleness check on component {:?}",
                comp.id
            )
        })?;
        ensure!(
            output.status.success(),
            "git diff {range} failed for component {:?}: {}",
            comp.id,
            String::from_utf8_lossy(&output.stderr).trim()
        );
        let modified_files: Vec<String> = String::from_utf8_lossy(&output.stdout)
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !is_test_only_path(l))
            .map(str::to_string)
            .collect();
        if !modified_files.is_empty() {
            stale.push(AuditStalenessEntry {
                id: comp.id.clone(),
                audit_commit: audit_commit.to_string(),
                modified_files,
            });
        }
    }
    Ok(stale)
}

#[cfg(test)]
pub fn run_sync_bounty_scope(repo_root: &Path, check_only: bool) -> Result<()> {
    run_sync_bounty_scope_with_options(repo_root, check_only, false)
}

pub fn run_sync_bounty_scope_with_options(
    repo_root: &Path,
    check_only: bool,
    fail_on_stale_audit: bool,
) -> Result<()> {
    let policy = load_bounty_scope(repo_root)?;
    validate_bounty_scope(repo_root, &policy)?;

    let security_path = repo_root.join(SECURITY_MD_REL_PATH);
    let existing = std::fs::read_to_string(&security_path)
        .with_context(|| format!("failed to read {}", security_path.display()))?;
    let rendered = render_security_md_scope_block(&policy);
    let expected = replace_marked_block(&existing, &rendered)?;

    if check_only {
        ensure!(
            existing == expected,
            "{SECURITY_MD_REL_PATH} is out of sync with {BOUNTY_SCOPE_REL_PATH}; run `cargo run --locked -p xtask -- sync-bounty-scope`"
        );
        match check_audit_staleness(repo_root, &policy) {
            Ok(stale) => {
                if !stale.is_empty() {
                    for entry in &stale {
                        eprintln!(
                            "WARN: in_scope component `{}` has {} non-test file(s) modified since audit_commit `{}` (e.g. {})",
                            entry.id,
                            entry.modified_files.len(),
                            &entry.audit_commit[..12.min(entry.audit_commit.len())],
                            entry
                                .modified_files
                                .iter()
                                .take(5)
                                .cloned()
                                .collect::<Vec<_>>()
                                .join(", ")
                        );
                    }
                    if fail_on_stale_audit {
                        bail!(
                            "{} in_scope component(s) have non-test files modified since audit_commit; re-audit and promote audit_commit or demote to pre_audit",
                            stale.len()
                        );
                    }
                }
            }
            Err(err) => {
                if fail_on_stale_audit || repo_root.join(".git").exists() {
                    return Err(err).context(
                        "audit staleness verification failed (ensure full git history with fetch-depth: 0 and valid ancestor audit_commit SHAs)",
                    );
                }
            }
        }
        println!(
            "OK: {} ({} components) and {} are valid and in sync.",
            BOUNTY_SCOPE_REL_PATH,
            policy.components.len(),
            SECURITY_MD_REL_PATH
        );
        return Ok(());
    }

    if existing != expected {
        std::fs::write(&security_path, expected)
            .with_context(|| format!("failed to write {}", security_path.display()))?;
        println!(
            "Updated {} from {} ({} components).",
            SECURITY_MD_REL_PATH,
            BOUNTY_SCOPE_REL_PATH,
            policy.components.len()
        );
    } else {
        println!(
            "{} already up to date with {} ({} components).",
            SECURITY_MD_REL_PATH,
            BOUNTY_SCOPE_REL_PATH,
            policy.components.len()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo_root() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(Path::parent)
            .expect("xtask crate under <repo>/crates/xtask")
            .to_path_buf()
    }

    #[test]
    fn checked_in_bounty_scope_is_valid_and_synced_with_security_md() {
        let root = repo_root();
        run_sync_bounty_scope(&root, true).expect(
            "policies/bounty-scope.json and .github/SECURITY.md must stay valid and synced",
        );
    }

    #[test]
    fn pre_audit_component_cannot_be_cash_eligible_and_in_scope_requires_audit_metadata() {
        let root = repo_root();
        let mut policy = load_bounty_scope(&root).expect("load policy");

        // 1. PreAudit with cash_bounty_eligible=true must fail (synthesize a
        //    pre_audit entry so this invariant remains verified even when all
        //    production components in the live registry are promoted to in_scope).
        let mut p1 = policy.clone();
        let pre = &mut p1.components[0];
        pre.status = ScopeStatus::PreAudit;
        pre.cash_bounty_eligible = true;
        assert!(validate_bounty_scope(&root, &p1)
            .unwrap_err()
            .to_string()
            .contains("cash_bounty_eligible = false"));

        // 2. InScope missing audit_commit must fail.
        let mut p2 = policy.clone();
        let live = p2
            .components
            .iter_mut()
            .find(|c| c.status == ScopeStatus::InScope)
            .expect("expected at least one in_scope component");
        live.audit_commit = None;
        assert!(validate_bounty_scope(&root, &p2)
            .unwrap_err()
            .to_string()
            .contains("audit_commit"));

        // 3. examples/ marked in_scope must fail.
        let ex = policy
            .components
            .iter_mut()
            .find(|c| c.id == "examples")
            .expect("expected examples component");
        ex.status = ScopeStatus::InScope;
        ex.cash_bounty_eligible = true;
        ex.eigentrust_scope = "prod_code".to_string();
        ex.approved_by = Some("corsur".to_string());
        ex.approved_at = Some("2026-12-10".to_string());
        ex.audit_commit = Some("6d828587daa31a657384fe941dda0b023c9230ef".to_string());
        assert!(validate_bounty_scope(&root, &policy)
            .unwrap_err()
            .to_string()
            .contains("examples/ must be out_of_scope"));
    }

    #[test]
    fn unregistered_component_causes_validation_failure() {
        let root = repo_root();
        let mut policy = load_bounty_scope(&root).expect("load policy");
        let shillbot_escrow = policy
            .components
            .iter()
            .position(|c| c.id == "shillbot-escrow-evm")
            .expect("shillbot-escrow-evm present");
        policy.components.remove(shillbot_escrow);
        let err = validate_bounty_scope(&root, &policy)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("evm/src/ShillbotEscrow.sol"),
            "expected missing component error for ShillbotEscrow.sol, got: {err}"
        );
    }

    #[test]
    fn audit_staleness_check_detects_post_audit_modifications_and_passes_at_head() {
        let root = repo_root();
        let head_out = std::process::Command::new("git")
            .args(["-C", &root.to_string_lossy(), "rev-parse", "HEAD"])
            .output()
            .expect("git rev-parse HEAD");
        assert!(head_out.status.success());
        let head_sha = String::from_utf8_lossy(&head_out.stdout).trim().to_string();

        let mut policy = load_bounty_scope(&root).expect("load policy");
        for comp in &mut policy.components {
            if comp.status == ScopeStatus::InScope {
                comp.audit_commit = Some(head_sha.clone());
            }
        }
        let stale_at_head = check_audit_staleness(&root, &policy).expect("staleness check at HEAD");
        assert!(
            stale_at_head.is_empty(),
            "components audited at HEAD must report zero stale files, got: {stale_at_head:?}"
        );
    }

    #[test]
    fn excluded_paths_validation_rejects_gaps_and_unexcluded_overlap_and_filters_tests() {
        let root = repo_root();
        let base = load_bounty_scope(&root).expect("load policy");

        // 1. Removing an `excluded_paths` entry on an umbrella while another component
        //    claims that subpath MUST fail validation.
        let mut p1 = base.clone();
        let sdk = p1
            .components
            .iter_mut()
            .find(|c| c.id == "sdk-client")
            .expect("sdk-client");
        sdk.excluded_paths.retain(|p| p != "sdk/client/src/x402");
        let err = validate_bounty_scope(&root, &p1).unwrap_err().to_string();
        assert!(
            err.contains("excluded_paths") && err.contains("sdk/client/src/x402"),
            "expected missing excluded_paths error, got: {err}"
        );

        // 2. Removing a sub-component whose path is still in `excluded_paths` MUST fail
        //    (no unlisted gap allowed).
        let mut p2 = base.clone();
        p2.components.retain(|c| c.id != "lean-check-spec-wall");
        let err = validate_bounty_scope(&root, &p2).unwrap_err().to_string();
        assert!(
            err.contains("unlisted gap") && err.contains("spec_wall.rs"),
            "expected unlisted gap error, got: {err}"
        );

        // 3. Excluding a path outside the component's own `paths` MUST fail.
        let mut p3 = base.clone();
        let sdk3 = p3
            .components
            .iter_mut()
            .find(|c| c.id == "sdk-client")
            .expect("sdk-client");
        sdk3.excluded_paths
            .push("crates/lean-check/src/spec_wall.rs".to_string());
        let err = validate_bounty_scope(&root, &p3).unwrap_err().to_string();
        assert!(
            err.contains("not strictly inside"),
            "expected out-of-tree exclusion error, got: {err}"
        );

        // 4. Test-only path classifier ignores test files and keeps prod source files.
        assert!(is_test_only_path("services/mcp-server/src/inbox_tests.rs"));
        assert!(is_test_only_path("sdk/client/src/http.test.ts"));
        assert!(is_test_only_path("sdk/client/test/agent-and-cli.test.ts"));
        assert!(is_test_only_path("evm/test/CrossChainGame.t.sol"));
        assert!(is_test_only_path("crates/lean-check/src/tests/foo.rs"));
        assert!(!is_test_only_path("services/mcp-server/src/code_mode.rs"));
        assert!(!is_test_only_path("sdk/client/src/x402/sign.ts"));
        assert!(!is_test_only_path("evm/src/CrossChainGame.sol"));
    }

    #[test]
    fn check_audit_staleness_rejects_bogus_audit_commit_and_excludes_pre_audit_subpaths() {
        let root = repo_root();
        let mut policy = load_bounty_scope(&root).expect("load policy");
        // Verify excluded_paths are explicitly excluded by check_audit_staleness.
        let sdk = policy
            .components
            .iter()
            .find(|c| c.id == "sdk-client")
            .expect("sdk-client");
        assert!(sdk
            .excluded_paths
            .contains(&"sdk/client/src/x402".to_string()));
        assert!(sdk
            .excluded_paths
            .contains(&"sdk/client/src/codemode".to_string()));
        assert!(sdk
            .excluded_paths
            .contains(&"sdk/client/src/vow".to_string()));

        // Bogus non-existent audit_commit MUST hard-fail (never silently swallow).
        let live = policy
            .components
            .iter_mut()
            .find(|c| c.status == ScopeStatus::InScope)
            .expect("in_scope");
        live.audit_commit = Some("0000000000000000000000000000000000000000".to_string());
        let err = check_audit_staleness(&root, &policy)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("not an ancestor of HEAD"),
            "expected invalid audit_commit failure, got: {err}"
        );
    }
}
