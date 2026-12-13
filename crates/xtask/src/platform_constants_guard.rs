//! Unified platform-constants drift checks (`check-constants`) and atomic
//! `@swarm-tips/client` version bumper/checker (`bump-client`).

use anyhow::{bail, ensure, Context, Result};
use chain_registry::platform_constants as pc;
use serde_json::Value;
use std::fs;
use std::path::Path;

const FORBIDDEN_STALE_GROK_MODELS: &[&str] = &["\"grok-4.5\"", "\"grok-3-mini\"", "\"grok-3\""];

/// Verify single-source parity across `policies/platform-constants.json`,
/// `chain-registry`, `@swarm-tips/client`, `skill/client-manifest.json`, and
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

    // Scan non-test production source files in `services/mcp-server/src` and `crates/xtask/src`
    // to forbid stale Grok model strings and unauthorized hardcoded treasury/support wallets.
    let mut violations: Vec<String> = Vec::new();
    let treasury_lit = format!("\"{}\"", pc::TREASURY_WALLET_SOL);
    let support_lit = format!("\"{}\"", pc::SUPPORT_MAILBOX_SOL);
    for dir_rel in ["services/mcp-server/src", "crates/xtask/src"] {
        scan_rust_prod_dir(
            root,
            &root.join(dir_rel),
            &treasury_lit,
            &support_lit,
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

fn scan_rust_prod_dir(
    root: &Path,
    dir: &Path,
    treasury_lit: &str,
    support_lit: &str,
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
            scan_rust_prod_dir(root, &path, treasury_lit, support_lit, violations)?;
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
            for stale in FORBIDDEN_STALE_GROK_MODELS {
                if code_part.contains(stale) {
                    violations.push(format!(
                        "{rel}:{}: stale Grok model literal {stale}",
                        idx + 1
                    ));
                }
            }
            if code_part.contains(treasury_lit) {
                violations.push(format!(
                    "{rel}:{}: hardcoded TREASURY_WALLET_SOL literal",
                    idx + 1
                ));
            }
            if code_part.contains(support_lit) {
                violations.push(format!(
                    "{rel}:{}: hardcoded SUPPORT_MAILBOX_SOL literal",
                    idx + 1
                ));
            }
        }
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
/// `openapi.merged.json`, `client-manifest.json`, and both `SKILL.md` mirrors.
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
        "Bumped @swarm-tips/client {old_ver} -> {new_ver} across package.json, server.json, openapi.merged.json, client-manifest.json, and both SKILL.md mirrors."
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
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(Path::parent)
            .expect("xtask crate must live at <repo>/crates/xtask")
            .to_path_buf()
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
}
