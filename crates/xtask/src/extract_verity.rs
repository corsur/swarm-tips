//! Deterministic Verity Solidity -> Lean 4 extractor (`cargo xtask extract-verity`).
//!
//! Translates pinned Solidity verification targets (`evm/src/ShillbotEscrow.sol`)
//! through Verity's `Compiler.SolidityImport.Import` (`solc 0.8.30+commit.73712a01`)
//! into pure, zero-IO, zero-`solc`, zero-`solidity_import` Lean 4 `CompilationModel`
//! modules under `proofs/SoftwareFV/Verity/*.lean`, enforcing:
//! - exact pinned upstream Verity revision (`7265baa246a33adfb69164ed9c57c5ada9b369e2`)
//!   and SHA-256-verified `solc-0.8.30`,
//! - zero unsupported constructs, `modelImportCovered = true`, and zero opaque members,
//! - machine-independent path normalization for bit-for-bit macOS <-> Linux CI parity,
//! - a hard zero-trust-bypass security gate rejecting any `axiom`, `sorry`,
//!   `solidity_import`, `unsafe`, `opaque`, `@[extern`, `native_decide`, leaked host
//!   path, or Policy v8 `lean_check::check_statement_source` violation.

use anyhow::{anyhow, bail, ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const VERITY_REV: &str = "7265baa246a33adfb69164ed9c57c5ada9b369e2";
pub const VERITY_LEAN_TOOLCHAIN: &str = "leanprover/lean4:v4.31.0";
pub const SOLC_VERSION: &str = "0.8.30";
pub const SOLC_LONG_VERSION: &str = "0.8.30+commit.73712a01";

const SOLC_BINARY_NAME: &str = "solc-0.8.30";
const SOLC_LINUX_AMD64_URL: &str =
    "https://binaries.soliditylang.org/linux-amd64/solc-linux-amd64-v0.8.30+commit.73712a01";
const SOLC_LINUX_AMD64_SHA256: &str =
    "f3e987dc6ecebd4bd350c48edcbc320b46cf9e3109bd3fc3d88f1acaf4c428f7";
const SOLC_MACOS_AMD64_URL: &str =
    "https://binaries.soliditylang.org/macosx-amd64/solc-macosx-amd64-v0.8.30+commit.73712a01";
const SOLC_MACOS_AMD64_SHA256: &str =
    "738dcdc6afddeb505ee4e4ef24f1c1fdba2b8c924e614cbbf5801a5b062dd683";

const DUMPER_SCRIPT_REL: &str = "proofs/SoftwareFV/Verity/dump_solidity_model.lean";

const MACHINE_PATH_PREFIXES: &[&str] = &[
    "/Users/",
    "/home/",
    "/workspace/",
    "/__w/",
    "/private/var/",
    "/var/folders/",
    "/tmp/",
    "/root/",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExtractVerityTarget {
    pub contract_name: &'static str,
    pub evm_root_rel: &'static str,
    pub entry_rel: &'static str,
    pub def_prefix: &'static str,
    pub solidity_source_rel: &'static str,
    pub output_lean_rel: &'static str,
}

pub const EXTRACT_VERITY_TARGETS: &[ExtractVerityTarget] = &[
    ExtractVerityTarget {
        contract_name: "ShillbotEscrow",
        evm_root_rel: "evm",
        entry_rel: "src/ShillbotEscrow.sol",
        def_prefix: "shillbotEscrow",
        solidity_source_rel: "evm/src/ShillbotEscrow.sol",
        output_lean_rel: "proofs/SoftwareFV/Verity/ShillbotEscrow.lean",
    },
    ExtractVerityTarget {
        contract_name: "SeasonPot",
        evm_root_rel: "evm",
        entry_rel: "src/SeasonPot.sol",
        def_prefix: "seasonPot",
        solidity_source_rel: "evm/src/SeasonPot.sol",
        output_lean_rel: "proofs/SoftwareFV/Verity/SeasonPot.lean",
    },
];

#[derive(Debug, Clone)]
pub struct ExtractVerityArgs {
    pub contract_filter: Option<String>,
    pub check_only: bool,
}

struct ScopedTempDir {
    path: PathBuf,
}

impl ScopedTempDir {
    fn create(prefix: &str) -> Result<Self> {
        let path = std::env::temp_dir().join(format!("{prefix}-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&path)
            .with_context(|| format!("failed creating temp directory {}", path.display()))?;
        Ok(Self { path })
    }
}

impl Drop for ScopedTempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn sha256_hex_bytes(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn sha256_hex_file(path: &Path) -> Result<String> {
    let file = File::open(path)
        .with_context(|| format!("failed opening {} for SHA-256", path.display()))?;
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = reader
            .read(&mut buf)
            .with_context(|| format!("failed reading {} for SHA-256", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    Ok(out)
}

fn solc_download_spec(os: &str, arch: &str) -> Result<(&'static str, &'static str)> {
    match (os, arch) {
        ("macos", "aarch64") | ("macos", "x86_64") => {
            Ok((SOLC_MACOS_AMD64_URL, SOLC_MACOS_AMD64_SHA256))
        }
        ("linux", "x86_64") => Ok((SOLC_LINUX_AMD64_URL, SOLC_LINUX_AMD64_SHA256)),
        _ => bail!(
            "unsupported host platform ({os}/{arch}) for pinned solc-{SOLC_VERSION}; expected macOS or Linux x86_64"
        ),
    }
}

fn ensure_pinned_solc(verity_dir: &Path) -> Result<PathBuf> {
    let (url, expected_sha256) = solc_download_spec(std::env::consts::OS, std::env::consts::ARCH)?;
    let solc_dir = verity_dir.join(".lake").join("solidity-import");
    let solc_path = solc_dir.join(SOLC_BINARY_NAME);

    if solc_path.is_file() {
        let actual = sha256_hex_file(&solc_path)?;
        ensure!(
            actual == expected_sha256,
            "pinned solc checksum mismatch at {}: expected {expected_sha256}, got {actual}",
            solc_path.display()
        );
        return Ok(solc_path);
    }

    fs::create_dir_all(&solc_dir)
        .with_context(|| format!("failed creating {}", solc_dir.display()))?;
    let tmp_path = solc_dir.join(format!(".{SOLC_BINARY_NAME}.{}.part", uuid::Uuid::new_v4()));

    eprintln!("Downloading pinned {SOLC_BINARY_NAME} ({SOLC_LONG_VERSION})...");
    let curl_out = Command::new("curl")
        .args(["-fsSL", "--retry", "3", "--max-time", "180", "-o"])
        .arg(&tmp_path)
        .arg("--")
        .arg(url)
        .stdin(Stdio::null())
        .output()
        .context("failed invoking `curl` to download pinned solc")?;
    if !curl_out.status.success() {
        let _ = fs::remove_file(&tmp_path);
        bail!(
            "failed downloading {url} (exit {}): {}",
            curl_out.status,
            String::from_utf8_lossy(&curl_out.stderr).trim()
        );
    }

    let actual_sha256 = sha256_hex_file(&tmp_path)?;
    if actual_sha256 != expected_sha256 {
        let _ = fs::remove_file(&tmp_path);
        bail!(
            "SHA-256 verification failed for {SOLC_BINARY_NAME}: expected {expected_sha256}, got {actual_sha256}"
        );
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&tmp_path)
            .with_context(|| format!("failed reading metadata for {}", tmp_path.display()))?
            .permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&tmp_path, perms)
            .with_context(|| format!("failed chmod 0755 {}", tmp_path.display()))?;
    }

    fs::rename(&tmp_path, &solc_path).with_context(|| {
        format!(
            "failed moving verified {SOLC_BINARY_NAME} into {}",
            solc_path.display()
        )
    })?;
    Ok(solc_path)
}

fn verify_verity_checkout(verity_dir: &Path) -> Result<()> {
    ensure!(
        verity_dir.is_dir(),
        "Verity checkout directory does not exist: {} (set SWARM_VERITY_DIR or clone lfglabs-dev/verity@{VERITY_REV} into ~/.cache/swarm-verity/{VERITY_REV})",
        verity_dir.display()
    );
    ensure!(
        verity_dir.join("lakefile.lean").is_file()
            && verity_dir
                .join("Compiler")
                .join("SolidityImport")
                .join("Import.lean")
                .is_file(),
        "directory {} does not look like a Verity checkout (missing lakefile.lean or Compiler/SolidityImport/Import.lean)",
        verity_dir.display()
    );

    let git_out = Command::new("git")
        .arg("-C")
        .arg(verity_dir)
        .args(["rev-parse", "HEAD"])
        .stdin(Stdio::null())
        .output()
        .with_context(|| {
            format!(
                "failed running `git rev-parse HEAD` in {}",
                verity_dir.display()
            )
        })?;
    ensure!(
        git_out.status.success(),
        "`git -C {} rev-parse HEAD` exited {}: {}",
        verity_dir.display(),
        git_out.status,
        String::from_utf8_lossy(&git_out.stderr).trim()
    );
    let head = String::from_utf8_lossy(&git_out.stdout).trim().to_string();
    ensure!(
        head == VERITY_REV,
        "Verity checkout revision mismatch at {}: expected `{VERITY_REV}`, got `{head}`",
        verity_dir.display()
    );

    let tc_path = verity_dir.join("lean-toolchain");
    let tc = fs::read_to_string(&tc_path)
        .with_context(|| format!("failed reading {}", tc_path.display()))?;
    ensure!(
        tc.trim() == VERITY_LEAN_TOOLCHAIN,
        "Verity lean-toolchain mismatch at {}: expected `{VERITY_LEAN_TOOLCHAIN}`, got `{}`",
        tc_path.display(),
        tc.trim()
    );

    let _ = ensure_pinned_solc(verity_dir)?;
    Ok(())
}

fn resolve_verity_dir() -> Result<PathBuf> {
    if let Some(env_dir) = std::env::var_os("SWARM_VERITY_DIR") {
        if !env_dir.is_empty() {
            let dir = PathBuf::from(env_dir);
            verify_verity_checkout(&dir)?;
            return Ok(dir);
        }
    }

    let home = std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .ok_or_else(|| anyhow!("HOME is not set and SWARM_VERITY_DIR was not provided"))?;
    let cache_dir = PathBuf::from(home)
        .join(".cache")
        .join("swarm-verity")
        .join(VERITY_REV);
    verify_verity_checkout(&cache_dir)?;
    Ok(cache_dir)
}

pub fn select_targets(contract_filter: Option<&str>) -> Result<Vec<&'static ExtractVerityTarget>> {
    match contract_filter {
        None => Ok(EXTRACT_VERITY_TARGETS.iter().collect()),
        Some(name) => {
            let matched: Vec<&'static ExtractVerityTarget> = EXTRACT_VERITY_TARGETS
                .iter()
                .filter(|t| t.contract_name == name)
                .collect();
            if matched.is_empty() {
                let valid: Vec<&str> = EXTRACT_VERITY_TARGETS
                    .iter()
                    .map(|t| t.contract_name)
                    .collect();
                bail!(
                    "unknown Verity extraction contract `{name}`; supported contracts: {}",
                    valid.join(", ")
                );
            }
            Ok(matched)
        }
    }
}

pub fn format_verity_header(
    target: &ExtractVerityTarget,
    solidity_source_sha256: &str,
    verity_source_digest: &str,
) -> String {
    format!(
        "-- @verity-contract: {}\n\
         -- @verity-rev: {VERITY_REV}\n\
         -- @solc-version: {SOLC_LONG_VERSION}\n\
         -- @solidity-source: {}\n\
         -- @solidity-source-sha256: {solidity_source_sha256}\n\
         -- @verity-source-digest: {verity_source_digest}\n\
         -- DO NOT EDIT BY HAND. Generated deterministically by `cargo xtask extract-verity`.\n\n",
        target.contract_name, target.solidity_source_rel,
    )
}

fn push_dir_prefixes(prefixes: &mut Vec<String>, dir: &Path) {
    let raw = dir.to_string_lossy().replace('\\', "/");
    let raw_prefix = if raw.ends_with('/') {
        raw
    } else {
        format!("{raw}/")
    };
    if !prefixes.contains(&raw_prefix) {
        prefixes.push(raw_prefix);
    }
    if let Ok(canon) = fs::canonicalize(dir) {
        let canon_str = canon.to_string_lossy().replace('\\', "/");
        let canon_prefix = if canon_str.ends_with('/') {
            canon_str
        } else {
            format!("{canon_str}/")
        };
        if !prefixes.contains(&canon_prefix) {
            prefixes.push(canon_prefix);
        }
    }
}

/// Normalizes line endings and strips any accidental host-local prefixes for
/// bit-for-bit macOS <-> Linux CI parity.
pub fn normalize_verity_output(raw: &str, repo_root: &Path, verity_dir: &Path) -> String {
    let mut text = raw.replace("\r\n", "\n");
    let mut prefixes = Vec::new();
    push_dir_prefixes(&mut prefixes, repo_root);
    push_dir_prefixes(&mut prefixes, verity_dir);
    for prefix in &prefixes {
        text = text.replace(prefix, "");
    }
    if !text.ends_with('\n') {
        text.push('\n');
    }
    text
}

fn contains_identifier_token(haystack: &str, token: &str) -> bool {
    let bytes = haystack.as_bytes();
    let tok_len = token.len();
    let mut offset = 0usize;
    while let Some(pos) = haystack[offset..].find(token) {
        let start = offset + pos;
        let end = start + tok_len;
        let prev_is_ident =
            start > 0 && (bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'_');
        let next_is_ident =
            end < bytes.len() && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_');
        if !prev_is_ident && !next_is_ident {
            return true;
        }
        offset = start + 1;
    }
    false
}

/// Hard zero-trust-bypass security gate for Verity-extracted Lean models.
///
/// Rejects:
/// - ANY `axiom`, `sorry`, `sorryAx`, `admit`, `solidity_import`, `unsafe`,
///   `opaque`, `native_decide`, or `@[extern` anywhere in the file (even in comments),
/// - ANY leaked machine-local absolute path (`/Users/`, `/home/`, `/workspace/`, etc.),
/// - ANY Policy v8 `lean_check::check_statement_source` violation when paired with
///   `def statementProp : Prop := True` (covering every `STATEMENT_FORBIDDEN` token,
///   Policy v8 `import_allowlist`, delimiter balance, and reserved namespaces).
pub fn enforce_verity_security_gate(lean_source: &str, label: &str) -> Result<()> {
    const FORBIDDEN_KEYWORDS: &[&str] = &[
        "axiom",
        "sorry",
        "sorryAx",
        "admit",
        "solidity_import",
        "unsafe",
        "opaque",
        "native_decide",
    ];

    for (idx, line) in lean_source.lines().enumerate() {
        let line_no = idx + 1;
        for kw in FORBIDDEN_KEYWORDS {
            if contains_identifier_token(line, kw) {
                bail!(
                    "security gate failed for {label}: forbidden token `{kw}` at line {line_no}: {}",
                    line.trim()
                );
            }
        }
        if line.contains("@[extern")
            || (line.contains("@[") && contains_identifier_token(line, "extern"))
        {
            bail!(
                "security gate failed for {label}: forbidden `@[extern` attribute at line {line_no}: {}",
                line.trim()
            );
        }
        for prefix in MACHINE_PATH_PREFIXES {
            if line.contains(prefix) {
                bail!(
                    "security gate failed for {label}: unstripped machine-local path `{prefix}` at line {line_no}: {}",
                    line.trim()
                );
            }
        }
    }

    let statement_probe = format!("{lean_source}\ndef statementProp : Prop := True\n");
    lean_check::check_statement_source(&statement_probe, 8)
        .map_err(|detail| anyhow!("Policy v8 lean-check precheck failed for {label}: {detail}"))?;

    Ok(())
}

fn parse_dumper_metadata(stdout: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for line in stdout.lines() {
        if let Some(rest) = line.strip_prefix("verity.") {
            if let Some((k, v)) = rest.split_once('=') {
                map.insert(k.trim().to_string(), v.trim().to_string());
            }
        }
    }
    map
}

fn is_64_lower_hex(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn extract_target_to_string(
    repo_root: &Path,
    verity_dir: &Path,
    target: &ExtractVerityTarget,
) -> Result<(String, String, usize)> {
    let solidity_source_path = repo_root.join(target.solidity_source_rel);
    let solidity_source_bytes = fs::read(&solidity_source_path).with_context(|| {
        format!(
            "failed reading Solidity source {}",
            solidity_source_path.display()
        )
    })?;
    let solidity_source_sha256 = sha256_hex_bytes(&solidity_source_bytes);

    let dumper_script = repo_root.join(DUMPER_SCRIPT_REL);
    ensure!(
        dumper_script.is_file(),
        "missing Verity dumper script {}",
        dumper_script.display()
    );
    let evm_root = repo_root.join(target.evm_root_rel);
    ensure!(
        evm_root.is_dir(),
        "missing EVM project directory {}",
        evm_root.display()
    );

    let temp_dir = ScopedTempDir::create(&format!("xtask-verity-{}", target.contract_name))?;
    let raw_out_path = temp_dir.path.join(format!("{}.lean", target.contract_name));

    let lean_out = Command::new("lake")
        .current_dir(verity_dir)
        .args(["env", "lean", "--run"])
        .arg(&dumper_script)
        .arg("--verity-root")
        .arg(verity_dir)
        .arg("--evm-root")
        .arg(&evm_root)
        .args([
            "--entry",
            target.entry_rel,
            "--contract",
            target.contract_name,
            "--def-prefix",
            target.def_prefix,
            "--solc",
            SOLC_LONG_VERSION,
        ])
        .arg("--out")
        .arg(&raw_out_path)
        .stdin(Stdio::null())
        .output()
        .with_context(|| {
            format!(
                "failed invoking `lake env lean --run {}` in {} for contract `{}`",
                dumper_script.display(),
                verity_dir.display(),
                target.contract_name
            )
        })?;

    let stdout = String::from_utf8_lossy(&lean_out.stdout);
    let stderr = String::from_utf8_lossy(&lean_out.stderr);
    ensure!(
        lean_out.status.success(),
        "Verity extraction failed for `{}` (exit {}):\nstdout:\n{stdout}\nstderr:\n{stderr}",
        target.contract_name,
        lean_out.status
    );

    let meta = parse_dumper_metadata(&stdout);
    ensure!(
        meta.get("hasUnsupported").map(String::as_str) == Some("false"),
        "Verity extraction reported unsupported constructs for `{}` (stdout:\n{stdout})",
        target.contract_name
    );
    ensure!(
        meta.get("modelImportCovered").map(String::as_str) == Some("true"),
        "Verity extraction reported modelImportCovered != true for `{}` (stdout:\n{stdout})",
        target.contract_name
    );
    ensure!(
        meta.get("opaqueMembers").map(String::as_str) == Some("0"),
        "Verity extraction reported non-zero opaqueMembers for `{}` (stdout:\n{stdout})",
        target.contract_name
    );
    ensure!(
        meta.get("solcLongVersion").map(String::as_str) == Some(SOLC_LONG_VERSION),
        "Verity extraction solc version mismatch for `{}`: expected `{SOLC_LONG_VERSION}`, got {:?}",
        target.contract_name,
        meta.get("solcLongVersion")
    );
    let verity_source_digest = meta
        .get("sourceDigest")
        .cloned()
        .ok_or_else(|| anyhow!("missing `verity.sourceDigest` in dumper output"))?;
    ensure!(
        is_64_lower_hex(&verity_source_digest),
        "invalid `verity.sourceDigest` `{verity_source_digest}` (expected 64 lowercase hex chars)"
    );
    let fn_count: usize = meta
        .get("functions")
        .and_then(|s| s.parse::<usize>().ok())
        .ok_or_else(|| anyhow!("missing or invalid `verity.functions` in dumper output"))?;
    ensure!(
        fn_count > 0,
        "Verity extraction emitted 0 functions for `{}`",
        target.contract_name
    );

    let raw_lean = fs::read_to_string(&raw_out_path).with_context(|| {
        format!(
            "Verity dumper did not emit expected Lean file {}",
            raw_out_path.display()
        )
    })?;

    let normalized_body = normalize_verity_output(&raw_lean, repo_root, verity_dir);
    let header = format_verity_header(target, &solidity_source_sha256, &verity_source_digest);
    let final_lean = format!("{header}{normalized_body}");

    enforce_verity_security_gate(&final_lean, target.output_lean_rel)?;
    Ok((final_lean, verity_source_digest, fn_count))
}

fn first_diff_summary(expected: &str, actual: &str) -> String {
    let exp_lines: Vec<&str> = expected.lines().collect();
    let act_lines: Vec<&str> = actual.lines().collect();
    let max_len = exp_lines.len().max(act_lines.len());
    for i in 0..max_len {
        let e = exp_lines.get(i).copied();
        let a = act_lines.get(i).copied();
        if e != a {
            return format!(
                "first diff at line {}: expected {:?}, on-disk {:?}",
                i + 1,
                e,
                a
            );
        }
    }
    format!(
        "byte-length mismatch: expected {} bytes, on-disk {} bytes",
        expected.len(),
        actual.len()
    )
}

pub fn run_extract_verity(repo_root: &Path, args: &ExtractVerityArgs) -> Result<()> {
    let targets = select_targets(args.contract_filter.as_deref())?;
    let verity_dir = resolve_verity_dir()?;

    for target in targets {
        let (generated, verity_digest, fn_count) =
            extract_target_to_string(repo_root, &verity_dir, target)?;
        let gen_sha = sha256_hex_bytes(generated.as_bytes());
        let out_path = repo_root.join(target.output_lean_rel);

        if args.check_only {
            let on_disk = fs::read_to_string(&out_path).with_context(|| {
                format!(
                    "missing checked-in Verity file {} (run `cargo run --locked -p xtask -- extract-verity`)",
                    out_path.display()
                )
            })?;
            if on_disk != generated {
                let disk_sha = sha256_hex_bytes(on_disk.as_bytes());
                let diff = first_diff_summary(&generated, &on_disk);
                bail!(
                    "checked-in Verity module {} drifted from {} (expected sha256:{gen_sha}, on-disk sha256:{disk_sha}; {diff}); re-run `cargo run --locked -p xtask -- extract-verity`",
                    target.output_lean_rel,
                    target.solidity_source_rel
                );
            }
            println!(
                "OK: {} matches Verity extraction of {} byte-for-byte ({} bytes, {} functions, verity-digest:{verity_digest}, sha256:{gen_sha}, Policy v8 zero-axiom gate verified)",
                target.output_lean_rel,
                target.solidity_source_rel,
                generated.len(),
                fn_count
            );
        } else {
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent)
                    .with_context(|| format!("failed creating {}", parent.display()))?;
            }
            fs::write(&out_path, &generated)
                .with_context(|| format!("failed writing {}", out_path.display()))?;
            println!(
                "Extracted {} -> {} ({} bytes, {} functions, verity-digest:{verity_digest}, sha256:{gen_sha}; Policy v8 zero-axiom gate verified)",
                target.solidity_source_rel,
                target.output_lean_rel,
                generated.len(),
                fn_count
            );
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(Path::parent)
            .unwrap()
            .to_path_buf()
    }

    #[test]
    fn normalize_verity_output_strips_host_paths_and_is_idempotent() {
        let fake_repo = Path::new("/Users/alice/swarm/swarm-tips-repo");
        let fake_verity = Path::new("/Users/alice/.cache/swarm-verity/7265baa");
        let raw = "\
import Compiler.CompilationModel\r\n\
-- from /Users/alice/swarm/swarm-tips-repo/evm/src/ShillbotEscrow.sol\r\n\
-- via /Users/alice/.cache/swarm-verity/7265baa/Compiler/CompilationModel.lean\r\n\
def shillbotEscrowModel : Nat := 0\r\n";

        let normalized = normalize_verity_output(raw, fake_repo, fake_verity);
        assert!(!normalized.contains('\r'));
        assert!(normalized.contains("-- from evm/src/ShillbotEscrow.sol"));
        assert!(normalized.contains("-- via Compiler/CompilationModel.lean"));
        assert!(!normalized.contains("/Users/"));
        enforce_verity_security_gate(&normalized, "normalized-test").unwrap();
        assert_eq!(
            normalize_verity_output(&normalized, fake_repo, fake_verity),
            normalized
        );
    }

    #[test]
    fn security_gate_rejects_axioms_sorry_solidity_import_unsafe_opaque_extern_native_decide_and_abs_paths(
    ) {
        let clean = "\
-- @verity-contract: ShillbotEscrow
import Compiler.CompilationModel
import Compiler.SolidityImport.EntryPointInvariants

def shillbotEscrowSourceDigest : String :=
  \"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\"
";
        enforce_verity_security_gate(clean, "clean").unwrap();

        let bad_cases = [
            (
                "inline axiom",
                "import Compiler.CompilationModel\naxiom foo : False\n",
            ),
            (
                "sorry",
                "import Compiler.CompilationModel\ntheorem bad : False := by sorry\n",
            ),
            (
                "solidity_import macro",
                "import Compiler.CompilationModel\n-- solidity_import\n",
            ),
            (
                "Import module",
                "import Compiler.SolidityImport.Import\ndef x : Nat := 0\n",
            ),
            (
                "SolidityImport umbrella",
                "import Compiler.SolidityImport\ndef x : Nat := 0\n",
            ),
            ("IO.Process import", "import IO.Process\ndef x : Nat := 0\n"),
            (
                "Aeneas import under v8",
                "import Aeneas\ndef x : Nat := 0\n",
            ),
            (
                "unsafe",
                "import Compiler.CompilationModel\nunsafe def bad : Nat := 0\n",
            ),
            (
                "opaque",
                "import Compiler.CompilationModel\nopaque hidden : Nat\n",
            ),
            (
                "extern attr",
                "import Compiler.CompilationModel\n@[extern \"c_bad\"] def f : Nat := 0\n",
            ),
            (
                "compound extern attr",
                "import Compiler.CompilationModel\n@[inline, extern \"c_bad\"] def f : Nat := 0\n",
            ),
            (
                "native_decide",
                "import Compiler.CompilationModel\ntheorem t : 1 = 1 := by native_decide\n",
            ),
            (
                "macro command",
                "import Compiler.CompilationModel\nmacro \"evil\" : term => `(0)\n",
            ),
            (
                "macos host path",
                "import Compiler.CompilationModel\n-- /Users/dev/secret/Escrow.sol\n",
            ),
            (
                "linux host path",
                "import Compiler.CompilationModel\n-- /home/runner/work/Escrow.sol\n",
            ),
        ];

        for (name, snippet) in bad_cases {
            assert!(
                enforce_verity_security_gate(snippet, name).is_err(),
                "security gate MUST reject `{name}`"
            );
        }
    }

    #[test]
    fn deterministic_header_contains_pinned_metadata_and_passes_security_gate() {
        let target = &EXTRACT_VERITY_TARGETS[0];
        let sol_sha = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let verity_digest = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";
        let h1 = format_verity_header(target, sol_sha, verity_digest);
        let h2 = format_verity_header(target, sol_sha, verity_digest);
        assert_eq!(h1, h2);
        assert!(h1.contains("-- @verity-contract: ShillbotEscrow\n"));
        assert!(h1.contains(&format!("-- @verity-rev: {VERITY_REV}\n")));
        assert!(h1.contains(&format!("-- @solc-version: {SOLC_LONG_VERSION}\n")));
        assert!(h1.contains("-- @solidity-source: evm/src/ShillbotEscrow.sol\n"));
        assert!(h1.contains(&format!("-- @solidity-source-sha256: {sol_sha}\n")));
        assert!(h1.contains(&format!("-- @verity-source-digest: {verity_digest}\n")));
        enforce_verity_security_gate(&h1, "header").unwrap();
    }

    #[test]
    fn select_targets_filters_by_contract_and_rejects_unknown() {
        let all = select_targets(None).unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].contract_name, "ShillbotEscrow");
        assert_eq!(all[1].contract_name, "SeasonPot");

        let escrow = select_targets(Some("ShillbotEscrow")).unwrap();
        assert_eq!(escrow.len(), 1);
        assert_eq!(
            escrow[0].output_lean_rel,
            "proofs/SoftwareFV/Verity/ShillbotEscrow.lean"
        );

        let pot = select_targets(Some("SeasonPot")).unwrap();
        assert_eq!(pot.len(), 1);
        assert_eq!(
            pot[0].output_lean_rel,
            "proofs/SoftwareFV/Verity/SeasonPot.lean"
        );

        assert!(select_targets(Some("NonexistentContract")).is_err());
    }

    #[test]
    fn checked_in_verity_outputs_pass_security_gate_and_match_source_hashes() {
        let root = workspace_root();
        for target in EXTRACT_VERITY_TARGETS {
            let lean_path = root.join(target.output_lean_rel);
            let lean_src = fs::read_to_string(&lean_path).unwrap_or_else(|e| {
                panic!(
                    "missing checked-in Verity file {}: {e}",
                    lean_path.display()
                )
            });
            enforce_verity_security_gate(&lean_src, target.output_lean_rel).unwrap();

            let sol_bytes = fs::read(root.join(target.solidity_source_rel)).unwrap();
            let sol_sha = sha256_hex_bytes(&sol_bytes);
            let digest_line = lean_src
                .lines()
                .find_map(|l| l.strip_prefix("-- @verity-source-digest: "))
                .expect("missing `-- @verity-source-digest:` header line");
            assert!(
                is_64_lower_hex(digest_line),
                "invalid verity-source-digest header `{digest_line}`"
            );
            let expected_header = format_verity_header(target, &sol_sha, digest_line);
            assert!(
                lean_src.starts_with(&expected_header),
                "{} header drifted from current {} (sha256:{sol_sha}); re-run `cargo run --locked -p xtask -- extract-verity`",
                target.output_lean_rel,
                target.solidity_source_rel
            );
            assert!(
                lean_src.contains(&format!(
                    "def {}SourceDigest : String :=\n  \"{digest_line}\"",
                    target.def_prefix
                )),
                "{} SourceDigest definition does not match header digest {digest_line}",
                target.output_lean_rel
            );
            assert!(
                lean_src.contains(&format!(
                    "def {}Model : Compiler.CompilationModel.CompilationModel :=",
                    target.def_prefix
                )),
                "{} missing {}Model definition",
                target.output_lean_rel,
                target.def_prefix
            );
        }
    }
}
