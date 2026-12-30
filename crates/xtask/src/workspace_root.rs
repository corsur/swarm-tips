//! Worktree-safe repository root resolution for `xtask`.
//!
//! When concurrent git worktrees share a single `CARGO_TARGET_DIR`, the
//! compile-time `env!("CARGO_MANIFEST_DIR")` baked into a cached `xtask` binary
//! can point to a sibling or already-deleted worktree. Resolving upward from
//! `std::env::current_dir()` for `policies/bounty-scope.json` anchors runtime
//! CLI subcommands and tests to the active checkout first, falling back to
//! `CARGO_MANIFEST_DIR/../..` only when invoked outside any checkout.

use std::path::{Path, PathBuf};

const WORKSPACE_MARKER_REL: &str = "policies/bounty-scope.json";

fn find_workspace_root_from(start_dir: &Path) -> Option<PathBuf> {
    let mut cur = Some(start_dir);
    while let Some(dir) = cur {
        if dir.join(WORKSPACE_MARKER_REL).is_file() {
            return Some(std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf()));
        }
        cur = dir.parent();
    }
    None
}

fn resolve_workspace_root_with_fallback(
    cwd: Option<&Path>,
    fallback_manifest_dir: &Path,
) -> PathBuf {
    if let Some(dir) = cwd {
        if let Some(found) = find_workspace_root_from(dir) {
            return found;
        }
    }
    let fallback_root = fallback_manifest_dir.join("../..");
    if fallback_root.exists() {
        std::fs::canonicalize(&fallback_root).unwrap_or(fallback_root)
    } else {
        fallback_manifest_dir
            .parent()
            .and_then(Path::parent)
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or(fallback_root)
    }
}

/// Resolve the active `swarm-tips` repository root.
///
/// 1. Walks upward from `std::env::current_dir()` looking for `policies/bounty-scope.json`.
/// 2. Falls back to `Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")` (canonicalized if existing).
pub fn resolve_workspace_root() -> PathBuf {
    let cwd = std::env::current_dir().ok();
    resolve_workspace_root_with_fallback(cwd.as_deref(), Path::new(env!("CARGO_MANIFEST_DIR")))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct ScopedTempDir(PathBuf);

    impl ScopedTempDir {
        fn new(prefix: &str) -> Self {
            let path = std::env::temp_dir().join(format!("{prefix}-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&path).expect("create temp dir");
            Self(path)
        }
    }

    impl Drop for ScopedTempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn cwd_resolution_beats_nonexistent_and_sibling_fallback_paths() {
        let active = ScopedTempDir::new("xtask-ws-active");
        let sibling = ScopedTempDir::new("xtask-ws-sibling");

        std::fs::create_dir_all(active.0.join("policies")).unwrap();
        std::fs::write(active.0.join(WORKSPACE_MARKER_REL), "{}\n").unwrap();
        let nested_cwd = active.0.join("crates/xtask/src");
        std::fs::create_dir_all(&nested_cwd).unwrap();

        std::fs::create_dir_all(sibling.0.join("policies")).unwrap();
        std::fs::write(sibling.0.join(WORKSPACE_MARKER_REL), "{}\n").unwrap();
        let sibling_manifest = sibling.0.join("crates/xtask");
        std::fs::create_dir_all(&sibling_manifest).unwrap();

        let expected = std::fs::canonicalize(&active.0).unwrap();

        let resolved_vs_deleted = resolve_workspace_root_with_fallback(
            Some(&nested_cwd),
            Path::new("/nonexistent/deleted-worktree/crates/xtask"),
        );
        assert_eq!(resolved_vs_deleted, expected);

        let resolved_vs_sibling =
            resolve_workspace_root_with_fallback(Some(&nested_cwd), &sibling_manifest);
        assert_eq!(resolved_vs_sibling, expected);
    }

    #[test]
    fn falls_back_to_manifest_dir_when_cwd_is_outside_any_checkout() {
        let outside = ScopedTempDir::new("xtask-ws-outside");
        let fallback_repo = ScopedTempDir::new("xtask-ws-fallback");
        let fallback_manifest = fallback_repo.0.join("crates/xtask");
        std::fs::create_dir_all(&fallback_manifest).unwrap();

        let resolved = resolve_workspace_root_with_fallback(Some(&outside.0), &fallback_manifest);
        assert_eq!(resolved, std::fs::canonicalize(&fallback_repo.0).unwrap());

        let deleted_fallback = Path::new("/nonexistent/deleted-worktree/crates/xtask");
        let resolved_missing =
            resolve_workspace_root_with_fallback(Some(&outside.0), deleted_fallback);
        assert_eq!(
            resolved_missing,
            PathBuf::from("/nonexistent/deleted-worktree")
        );
    }

    #[test]
    fn live_resolve_workspace_root_finds_active_checkout() {
        let root = resolve_workspace_root();
        assert!(
            root.join(WORKSPACE_MARKER_REL).is_file(),
            "resolved root {} missing {WORKSPACE_MARKER_REL}",
            root.display()
        );
        assert!(
            root.join("Cargo.toml").is_file(),
            "resolved root {} missing Cargo.toml",
            root.display()
        );
    }
}
