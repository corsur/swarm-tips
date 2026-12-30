//! Deterministic Charon + Aeneas Rust MIR -> Lean 4 extractor (`cargo xtask extract-aeneas`).
//!
//! Translates pinned Rust verification targets (`crates/protocol-math`, `crates/chain-core`,
//! `crates/shillbot-core`, `crates/extension-credit-core`, `crates/xchain-core`)
//! through Charon (Rust MIR -> LLBC) and Aeneas (LLBC -> pure Lean 4) into checked-in
//! modules under `proofs/SoftwareFV/Aeneas/*.lean`, enforcing:
//! - exact pinned upstream Aeneas/Charon revisions and SHA-256-verified release archives,
//! - machine-independent path normalization for bit-for-bit macOS <-> Linux CI parity,
//! - a hard zero-trust-bypass security gate rejecting any `axiom`, `sorry`, `unsafe`,
//!   `opaque`, `@[extern`, `native_decide`, or leaked absolute host path,
//! - a hard core-wiring gate (`cargo xtask check-core-wiring`) verifying live Solana
//!   Anchor programs delegate directly to the extracted core crates.

use anyhow::{anyhow, bail, ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const AENEAS_RELEASE_TAG: &str = "nightly-2026.12.05-7d2dc39";
pub const AENEAS_REV: &str = "7d2dc3990a5947c7769da8ef5e16c028fc49b592";
pub const CHARON_REV: &str = "e24d723784bbaf54f33165d3b50ef1fe056de168";
pub const CHARON_RUST_TOOLCHAIN: &str = "nightly-2026-11-25";

const AENEAS_RELEASE_BASE_URL: &str =
    "https://github.com/AeneasVerif/aeneas/releases/download/nightly-2026.12.05-7d2dc39";

const AENEAS_MACOS_AARCH64_ARCHIVE: &str = "aeneas-macos-aarch64.tar.gz";
const AENEAS_MACOS_AARCH64_SHA256: &str =
    "6730c7c13647bb4dc6bf36d45a048888cd5a3913d80e70eb581d2e432c687fff";

const AENEAS_LINUX_X86_64_ARCHIVE: &str = "aeneas-linux-x86_64.tar.gz";
const AENEAS_LINUX_X86_64_SHA256: &str =
    "e63208fe535af2a568cef630b5afb1943ad2ad46660ccb256a41edffa0ac49f4";

const AENEAS_LINUX_AARCH64_ARCHIVE: &str = "aeneas-linux-aarch64.tar.gz";
const AENEAS_LINUX_AARCH64_SHA256: &str =
    "8df82990f727ed947dc28d60ed823b035e1a91e9f44e2fff98f6aa7521df1722";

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

const REPO_RELATIVE_MARKERS: &[&str] = &["crates/", "programs/", "services/", "proofs/"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExtractTarget {
    pub crate_name: &'static str,
    pub llbc_stem: &'static str,
    pub generated_lean_filename: &'static str,
    pub rust_source_rel: &'static str,
    pub output_lean_rel: &'static str,
    pub start_from: &'static [&'static str],
    pub include: &'static [&'static str],
}

// Note: `core::result::{Try, FromResidual}` are already monadic builtins in
// `Aeneas/Std/Core/Convert.lean` (`core.result.Result.Insts.CoreOpsTry.branch`
// returns `Std.Result (ControlFlow ...)`). Including their MIR bodies in Charon
// causes Aeneas's purity pass to wrap `CoreOpsTry.branch` in `lift (...)`,
// producing double-wrapped `Result (Result ...)` type errors in Lean v4.36.0.
const CORE_RESULT_OPTION_INCLUDES: &[&str] = &[
    "core::option::{core::ops::try_trait::Try<_>}::_",
    "core::option::{core::ops::try_trait::FromResidual<_, _>}::_",
    "core::option::{core::option::Option<_>}::ok_or",
];

pub const EXTRACT_TARGETS: &[ExtractTarget] = &[
    ExtractTarget {
        crate_name: "protocol-math",
        llbc_stem: "protocol_math",
        generated_lean_filename: "ProtocolMath.lean",
        rust_source_rel: "crates/protocol-math/src/lib.rs",
        output_lean_rel: "proofs/SoftwareFV/Aeneas/ProtocolMath.lean",
        start_from: &[
            "protocol_math::mul_div_u64",
            "protocol_math::compute_task_payout",
            "protocol_math::compute_task_payout_v2",
            "protocol_math::compute_route_and_recoup",
            "protocol_math::compute_mark_default",
            "protocol_math::compute_xleg_split",
            "protocol_math::compute_xleg_split_v2",
        ],
        include: &[
            "core::option::{core::ops::try_trait::Try<_>}::_",
            "core::option::{core::ops::try_trait::FromResidual<_, _>}::_",
        ],
    },
    ExtractTarget {
        crate_name: "chain-core",
        llbc_stem: "chain_core_game",
        generated_lean_filename: "ChainCoreGame.lean",
        rust_source_rel: "crates/chain-core/src/game.rs",
        output_lean_rel: "proofs/SoftwareFV/Aeneas/ChainCoreGame.lean",
        start_from: &[
            "chain_core::game::derive_kind",
            "chain_core::game::amounts_for_kind",
            "chain_core::game::assert_conservation",
            "chain_core::game::outcome_to_wins",
            "chain_core::game::compute_score",
        ],
        include: CORE_RESULT_OPTION_INCLUDES,
    },
    ExtractTarget {
        crate_name: "shillbot-core",
        llbc_stem: "shillbot_core",
        generated_lean_filename: "ShillbotCore.lean",
        rust_source_rel: "crates/shillbot-core/src/lib.rs",
        output_lean_rel: "proofs/SoftwareFV/Aeneas/ShillbotCore.lean",
        start_from: &[
            "shillbot_core::mul_div_u64",
            "shillbot_core::platform_bit_mask",
            "shillbot_core::compute_payout",
            "shillbot_core::compute_challenge_bond",
            "shillbot_core::compute_bond_slash",
            "shillbot_core::required_claim_bundle_mode",
            "shillbot_core::validate_strike_cooldown",
            "shillbot_core::validate_update_params",
            "shillbot_core::validate_platform_and_kind",
            "shillbot_core::validate_timing_overrides",
            "shillbot_core::plan_rate_limit",
            "shillbot_core::validate_create_task_inputs",
            "shillbot_core::plan_create_task",
            "shillbot_core::plan_claim",
            "shillbot_core::plan_claim_session",
            "shillbot_core::plan_set_payout_to",
            "shillbot_core::can_fallback_on_closed_payout_vault",
            "shillbot_core::plan_submit",
            "shillbot_core::validate_submit_session",
            "shillbot_core::plan_submit_session",
            "shillbot_core::plan_approve",
            "shillbot_core::should_reopen_on_zero_score",
            "shillbot_core::reopen_task_state",
            "shillbot_core::plan_verify_oracle",
            "shillbot_core::plan_verify_attested",
            "shillbot_core::plan_atomic_m2_verify",
            "shillbot_core::apply_agent_completion_stats",
            "shillbot_core::plan_finalize",
            "shillbot_core::plan_challenge",
            "shillbot_core::plan_resolve_challenge",
            "shillbot_core::plan_resolve_challenge_default",
            "shillbot_core::plan_expire",
            "shillbot_core::is_emergency_returnable_status",
            "shillbot_core::plan_emergency_return",
            "shillbot_core::plan_close_agent_state",
            "shillbot_core::plan_create_session",
        ],
        include: CORE_RESULT_OPTION_INCLUDES,
    },
    ExtractTarget {
        crate_name: "extension-credit-core",
        llbc_stem: "extension_credit_core",
        generated_lean_filename: "ExtensionCreditCore.lean",
        rust_source_rel: "crates/extension-credit-core/src/lib.rs",
        output_lean_rel: "proofs/SoftwareFV/Aeneas/ExtensionCreditCore.lean",
        start_from: &[
            "extension_credit_core::advance_state_from_live",
            "extension_credit_core::outstanding_lamports",
            "extension_credit_core::validate_backing_extension",
            "extension_credit_core::plan_open_advance_flows",
            "extension_credit_core::plan_open_advance",
            "extension_credit_core::plan_recoup",
            "extension_credit_core::plan_mark_default",
            "extension_credit_core::plan_close_advance",
            "extension_credit_core::plan_sweep_closed_advance",
            "extension_credit_core::effective_rent_floor",
            "extension_credit_core::classify_delivery",
            "extension_credit_core::can_sweep_surplus_on_close",
            "extension_credit_core::is_default_mature",
        ],
        include: CORE_RESULT_OPTION_INCLUDES,
    },
    ExtractTarget {
        crate_name: "xchain-core",
        llbc_stem: "xchain_core",
        generated_lean_filename: "XchainCore.lean",
        rust_source_rel: "crates/xchain-core/src/lib.rs",
        output_lean_rel: "proofs/SoftwareFV/Aeneas/XchainCore.lean",
        start_from: &[
            "xchain_core::pack_initial_flags",
            "xchain_core::flag_is_p1",
            "xchain_core::flag_claim_extended",
            "xchain_core::set_claim_extended_flag",
            "xchain_core::flag_is_late_mirror_claim",
            "xchain_core::set_late_mirror_claim_flag",
            "xchain_core::flag_is_mirror_lock_clamped",
            "xchain_core::set_mirror_lock_clamped_flag",
            "xchain_core::flag_is_funded_count_tracked",
            "xchain_core::set_funded_count_tracked_flag",
            "xchain_core::outcome_from_u8",
            "xchain_core::outcome_to_u8",
            "xchain_core::is_timeout_outcome",
            "xchain_core::is_xleg_win_all",
            "xchain_core::is_xleg_lose_all",
            "xchain_core::outcome_local_won",
            "xchain_core::derive_terminal_outcome",
            "xchain_core::derive_claim_outcome",
            "xchain_core::cap_late_mirror_outcome",
            "xchain_core::equivocation_outcome",
            "xchain_core::mul_div_u64",
            "xchain_core::checked_tranche_u64",
            "xchain_core::check_quote_freshness",
            "xchain_core::compute_xleg_payoff",
            "xchain_core::route_xleg_prize_for_tournament",
            "xchain_core::step_claim_deadline",
            "xchain_core::late_mirror_rebuttal_deadline",
            "xchain_core::dispute_close_deadline",
            "xchain_core::effective_dispute_close_deadline",
            "xchain_core::effective_rebuttal_close_deadline",
            "xchain_core::effective_late_mirror_open_deadline",
            "xchain_core::claim_window_end",
            "xchain_core::compute_refund_timeout_opens_at",
            "xchain_core::can_lock_xtranche",
            "xchain_core::can_settle_xmatch",
            "xchain_core::can_close_xmatch",
            "xchain_core::can_submit_counter_equivocation",
            "xchain_core::can_prove_local_equivocation",
            "xchain_core::validate_terminal_outcome",
            "xchain_core::validate_open_claim_step",
            "xchain_core::validate_open_xclaim_window",
            "xchain_core::validate_supersede_window",
            "xchain_core::validate_supersede_step",
            "xchain_core::plan_initialize_xpool",
            "xchain_core::plan_pool_deposit",
            "xchain_core::plan_pool_withdraw",
            "xchain_core::check_pool_withdraw_shortfall_clear",
            "xchain_core::available_pool_free_for_lock",
            "xchain_core::plan_accrue_pending_shortfall",
            "xchain_core::plan_clear_pending_shortfall",
            "xchain_core::plan_settle_shortfall",
            "xchain_core::plan_claim_xshortfall",
            "xchain_core::plan_create_xmatch",
            "xchain_core::plan_daily_tranche_rollover",
            "xchain_core::plan_lock_tranche",
            "xchain_core::plan_open_xclaim",
            "xchain_core::plan_supersede_xclaim",
            "xchain_core::plan_counter_equivocation",
            "xchain_core::plan_local_equivocation",
            "xchain_core::plan_downgrade_xclaim_with_cert",
            "xchain_core::plan_settle_xmatch",
            "xchain_core::plan_settle_xclaim",
            "xchain_core::plan_refund_xmatch",
        ],
        include: CORE_RESULT_OPTION_INCLUDES,
    },
    ExtractTarget {
        crate_name: "aeneas-cert",
        llbc_stem: "aeneas_cert",
        generated_lean_filename: "AeneasCert.lean",
        rust_source_rel: "crates/aeneas-cert/src/lib.rs",
        output_lean_rel: "proofs/SoftwareFV/Aeneas/AeneasCert.lean",
        start_from: &[
            "aeneas_cert::dyadic_cmp",
            "aeneas_cert::dyadic_add_lo",
            "aeneas_cert::dyadic_add_hi",
            "aeneas_cert::dyadic_sub_lo",
            "aeneas_cert::dyadic_sub_hi",
            "aeneas_cert::dyadic_neg",
            "aeneas_cert::dyadic_mul_lo",
            "aeneas_cert::dyadic_mul_hi",
            "aeneas_cert::dyadic_div_lo",
            "aeneas_cert::dyadic_div_hi",
            "aeneas_cert::iv_is_valid",
            "aeneas_cert::iv_contains",
            "aeneas_cert::iv_contains_strict",
            "aeneas_cert::iv_add",
            "aeneas_cert::iv_sub",
            "aeneas_cert::iv_neg",
            "aeneas_cert::iv_mul",
            "aeneas_cert::iv_div",
            "aeneas_cert::poly_eval_iv",
            "aeneas_cert::poly_deriv_eval_iv",
            "aeneas_cert::check_ivt_root",
            "aeneas_cert::check_krawczyk_root",
        ],
        include: CORE_RESULT_OPTION_INCLUDES,
    },
];

#[derive(Debug, Clone)]
pub struct ExtractAeneasArgs {
    pub crate_filter: Option<String>,
    pub check_only: bool,
}

#[derive(Debug, Clone)]
struct AeneasToolchain {
    charon: PathBuf,
    aeneas: PathBuf,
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

fn platform_archive_spec(os: &str, arch: &str) -> Result<(&'static str, &'static str)> {
    match (os, arch) {
        ("macos", "aarch64") => Ok((AENEAS_MACOS_AARCH64_ARCHIVE, AENEAS_MACOS_AARCH64_SHA256)),
        ("linux", "x86_64") => Ok((AENEAS_LINUX_X86_64_ARCHIVE, AENEAS_LINUX_X86_64_SHA256)),
        ("linux", "aarch64") => Ok((AENEAS_LINUX_AARCH64_ARCHIVE, AENEAS_LINUX_AARCH64_SHA256)),
        _ => bail!(
            "unsupported platform ({os}/{arch}) for Aeneas auto-download; set SWARM_AENEAS_DIR to a directory containing `charon` and `aeneas`"
        ),
    }
}

fn find_binaries_in_dir(dir: &Path) -> Option<AeneasToolchain> {
    let direct_charon = dir.join("charon");
    let direct_aeneas = dir.join("aeneas");
    if direct_charon.is_file() && direct_aeneas.is_file() {
        return Some(AeneasToolchain {
            charon: direct_charon,
            aeneas: direct_aeneas,
        });
    }
    let bin_dir = dir.join("bin");
    let bin_charon = bin_dir.join("charon");
    let bin_aeneas = bin_dir.join("aeneas");
    if bin_charon.is_file() && bin_aeneas.is_file() {
        return Some(AeneasToolchain {
            charon: bin_charon,
            aeneas: bin_aeneas,
        });
    }
    None
}

fn verify_toolchain_versions(tc: &AeneasToolchain) -> Result<()> {
    let aeneas_out = Command::new(&tc.aeneas)
        .arg("-version")
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("failed invoking `{} -version`", tc.aeneas.display()))?;
    ensure!(
        aeneas_out.status.success(),
        "`{} -version` exited {}: {}",
        tc.aeneas.display(),
        aeneas_out.status,
        String::from_utf8_lossy(&aeneas_out.stderr).trim()
    );
    let aeneas_ver = String::from_utf8_lossy(&aeneas_out.stdout);
    ensure!(
        aeneas_ver.contains(AENEAS_RELEASE_TAG),
        "aeneas version mismatch: expected `{AENEAS_RELEASE_TAG}`, got `{}`",
        aeneas_ver.trim()
    );

    let charon_out = Command::new(&tc.charon)
        .arg("version")
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("failed invoking `{} version`", tc.charon.display()))?;
    ensure!(
        charon_out.status.success(),
        "`{} version` exited {}: {}",
        tc.charon.display(),
        charon_out.status,
        String::from_utf8_lossy(&charon_out.stderr).trim()
    );
    let charon_ver = String::from_utf8_lossy(&charon_out.stdout);
    ensure!(
        charon_ver.contains(CHARON_REV),
        "charon revision mismatch: expected `{CHARON_REV}`, got `{}`",
        charon_ver.trim()
    );
    Ok(())
}

fn resolve_aeneas_toolchain() -> Result<AeneasToolchain> {
    if let Some(env_dir) = std::env::var_os("SWARM_AENEAS_DIR") {
        if !env_dir.is_empty() {
            let dir = PathBuf::from(env_dir);
            let tc = find_binaries_in_dir(&dir).ok_or_else(|| {
                anyhow!(
                    "SWARM_AENEAS_DIR={} does not contain both `charon` and `aeneas` binaries",
                    dir.display()
                )
            })?;
            verify_toolchain_versions(&tc)?;
            return Ok(tc);
        }
    }

    let home = std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .ok_or_else(|| anyhow!("HOME is not set and SWARM_AENEAS_DIR was not provided"))?;
    let cache_root = PathBuf::from(home).join(".cache").join("swarm-aeneas");
    let cache_dir = cache_root.join(AENEAS_RELEASE_TAG);

    if let Some(tc) = find_binaries_in_dir(&cache_dir) {
        verify_toolchain_versions(&tc)?;
        return Ok(tc);
    }

    let (archive_name, expected_sha256) =
        platform_archive_spec(std::env::consts::OS, std::env::consts::ARCH)?;
    let download_url = format!("{AENEAS_RELEASE_BASE_URL}/{archive_name}");

    fs::create_dir_all(&cache_root)
        .with_context(|| format!("failed creating cache directory {}", cache_root.display()))?;

    let tmp_id = uuid::Uuid::new_v4();
    let tmp_archive = cache_root.join(format!(".{archive_name}.{tmp_id}.part"));
    let staging_dir = cache_root.join(format!(".staging-{AENEAS_RELEASE_TAG}-{tmp_id}"));

    eprintln!(
        "Downloading pinned Aeneas/Charon release `{AENEAS_RELEASE_TAG}` ({archive_name})..."
    );
    let curl_out = Command::new("curl")
        .args(["-fsSL", "--retry", "3", "--max-time", "300", "-o"])
        .arg(&tmp_archive)
        .arg("--")
        .arg(&download_url)
        .stdin(Stdio::null())
        .output()
        .context("failed invoking `curl` to download Aeneas release archive")?;
    if !curl_out.status.success() {
        let _ = fs::remove_file(&tmp_archive);
        bail!(
            "failed downloading {download_url} (exit {}): {}",
            curl_out.status,
            String::from_utf8_lossy(&curl_out.stderr).trim()
        );
    }

    let actual_sha256 = sha256_hex_file(&tmp_archive)?;
    if actual_sha256 != expected_sha256 {
        let _ = fs::remove_file(&tmp_archive);
        bail!(
            "SHA-256 verification failed for {archive_name}: expected {expected_sha256}, got {actual_sha256}"
        );
    }

    fs::create_dir_all(&staging_dir)
        .with_context(|| format!("failed creating staging dir {}", staging_dir.display()))?;
    let tar_out = Command::new("tar")
        .arg("-xzf")
        .arg(&tmp_archive)
        .arg("-C")
        .arg(&staging_dir)
        .stdin(Stdio::null())
        .output()
        .context("failed invoking `tar` to unpack Aeneas release archive")?;
    let _ = fs::remove_file(&tmp_archive);
    if !tar_out.status.success() {
        let _ = fs::remove_dir_all(&staging_dir);
        bail!(
            "failed unpacking {archive_name} (exit {}): {}",
            tar_out.status,
            String::from_utf8_lossy(&tar_out.stderr).trim()
        );
    }

    if find_binaries_in_dir(&staging_dir).is_none() {
        let _ = fs::remove_dir_all(&staging_dir);
        bail!(
            "unpacked archive {archive_name} did not contain expected `charon` and `aeneas` binaries"
        );
    }

    if let Err(rename_err) = fs::rename(&staging_dir, &cache_dir) {
        let _ = fs::remove_dir_all(&staging_dir);
        if let Some(tc) = find_binaries_in_dir(&cache_dir) {
            verify_toolchain_versions(&tc)?;
            return Ok(tc);
        }
        return Err(rename_err).with_context(|| {
            format!(
                "failed moving unpacked Aeneas toolchain into {}",
                cache_dir.display()
            )
        });
    }

    let tc = find_binaries_in_dir(&cache_dir).ok_or_else(|| {
        anyhow!(
            "cached Aeneas dir {} missing `charon`/`aeneas` after extraction",
            cache_dir.display()
        )
    })?;
    verify_toolchain_versions(&tc)?;
    Ok(tc)
}

pub fn select_targets(crate_filter: Option<&str>) -> Result<Vec<&'static ExtractTarget>> {
    match crate_filter {
        None => Ok(EXTRACT_TARGETS.iter().collect()),
        Some(name) => {
            let matched: Vec<&'static ExtractTarget> = EXTRACT_TARGETS
                .iter()
                .filter(|t| t.crate_name == name)
                .collect();
            if matched.is_empty() {
                let valid: Vec<&str> = EXTRACT_TARGETS.iter().map(|t| t.crate_name).collect();
                bail!(
                    "unknown Aeneas extraction crate `{name}`; supported crates: {}",
                    valid.join(", ")
                );
            }
            Ok(matched)
        }
    }
}

pub fn format_aeneas_header(target: &ExtractTarget, rust_source_sha256: &str) -> String {
    format!(
        "-- @aeneas-crate: {}\n\
         -- @aeneas-rev: {AENEAS_REV}\n\
         -- @charon-rev: {CHARON_REV}\n\
         -- @rust-source: {}\n\
         -- @rust-source-sha256: {rust_source_sha256}\n\
         -- DO NOT EDIT BY HAND. Generated deterministically by `cargo xtask extract-aeneas`.\n\n",
        target.crate_name, target.rust_source_rel,
    )
}

fn normalize_rustc_hash_prefix(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(idx) = rest.find("/rustc/") {
        out.push_str(&rest[..idx + "/rustc/".len()]);
        let after = &rest[idx + "/rustc/".len()..];
        if let Some(slash) = after.find('/') {
            let seg = &after[..slash];
            let tail = &after[slash..];
            if (7..=64).contains(&seg.len())
                && seg.bytes().all(|b| b.is_ascii_hexdigit())
                && tail.starts_with("/library/")
            {
                rest = &tail[1..]; // skip leading '/' so "/rustc/" + "library/..."
                continue;
            }
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

fn normalize_single_quoted_paths_on_line(line: &str) -> String {
    if !line.contains('\'') {
        return line.to_owned();
    }
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(open) = rest.find('\'') {
        out.push_str(&rest[..open + 1]);
        let after_open = &rest[open + 1..];
        let Some(close) = after_open.find('\'') else {
            out.push_str(after_open);
            return out;
        };
        let quoted = &after_open[..close];
        let normalized = normalize_path_token(quoted);
        out.push_str(&normalized);
        out.push('\'');
        rest = &after_open[close + 1..];
    }
    out.push_str(rest);
    out
}

fn normalize_path_token(token: &str) -> String {
    let slash_token = token.replace('\\', "/");
    let has_machine_prefix = MACHINE_PATH_PREFIXES
        .iter()
        .any(|prefix| slash_token.starts_with(prefix));
    if !has_machine_prefix {
        return slash_token;
    }

    for marker in REPO_RELATIVE_MARKERS {
        let needle = format!("/{marker}");
        if let Some(idx) = slash_token.find(&needle) {
            return slash_token[idx + 1..].to_owned();
        }
    }

    if let Some(idx) = slash_token.find("/library/") {
        return format!("/rustc{}", &slash_token[idx..]);
    }

    if let Some(idx) = slash_token.find("/.cargo/registry/src/") {
        return format!(
            "/cargo/registry/src/{}",
            &slash_token[idx + "/.cargo/registry/src/".len()..]
        );
    }
    if let Some(idx) = slash_token.find("/cargo/registry/src/") {
        return format!(
            "/cargo/registry/src/{}",
            &slash_token[idx + "/cargo/registry/src/".len()..]
        );
    }

    slash_token
}

/// Strips machine-local absolute paths and rustc commit hashes from generated Lean
/// source-span comments so extraction is bit-for-bit identical across macOS and Linux CI.
pub fn normalize_source_paths(raw: &str, repo_root: &Path) -> String {
    let mut text = raw.replace("\r\n", "\n");

    let mut root_prefixes: Vec<String> = Vec::new();
    let raw_root = repo_root.to_string_lossy().replace('\\', "/");
    let raw_prefix = if raw_root.ends_with('/') {
        raw_root
    } else {
        format!("{raw_root}/")
    };
    root_prefixes.push(raw_prefix);

    if let Ok(canon) = fs::canonicalize(repo_root) {
        let canon_str = canon.to_string_lossy().replace('\\', "/");
        let canon_prefix = if canon_str.ends_with('/') {
            canon_str
        } else {
            format!("{canon_str}/")
        };
        if !root_prefixes.contains(&canon_prefix) {
            root_prefixes.push(canon_prefix);
        }
    }

    for prefix in &root_prefixes {
        text = text.replace(prefix, "");
    }

    text = normalize_rustc_hash_prefix(&text);

    let mut normalized_lines = Vec::new();
    for line in text.split('\n') {
        normalized_lines.push(normalize_single_quoted_paths_on_line(line));
    }
    let mut result = normalized_lines.join("\n");
    if !result.ends_with('\n') {
        result.push('\n');
    }
    result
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

/// Hard security gate: fails extraction if ANY axiom, sorry, unsafe, opaque,
/// `@[extern`, `native_decide`, or unstripped machine-local absolute path appears
/// anywhere in the generated Lean file.
pub fn enforce_aeneas_security_gate(lean_source: &str, label: &str) -> Result<()> {
    const FORBIDDEN_KEYWORDS: &[&str] = &["axiom", "sorry", "unsafe", "opaque", "native_decide"];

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
    Ok(())
}

fn extract_target_to_string(
    repo_root: &Path,
    toolchain: &AeneasToolchain,
    target: &ExtractTarget,
) -> Result<String> {
    let rust_source_path = repo_root.join(target.rust_source_rel);
    let rust_source_bytes = fs::read(&rust_source_path)
        .with_context(|| format!("failed reading Rust source {}", rust_source_path.display()))?;
    let rust_source_sha256 = sha256_hex_bytes(&rust_source_bytes);

    let temp_dir = ScopedTempDir::create(&format!("xtask-aeneas-{}", target.crate_name))?;
    let llbc_path = temp_dir.path.join(format!("{}.llbc", target.llbc_stem));
    let charon_target_dir = repo_root.join("target").join("aeneas-charon");

    let mut charon_cmd = Command::new(&toolchain.charon);
    charon_cmd
        .current_dir(repo_root)
        .env("CARGO_TARGET_DIR", &charon_target_dir)
        .arg("cargo")
        .arg("--preset=aeneas")
        .arg("--dest-file")
        .arg(&llbc_path);
    for item in target.start_from {
        charon_cmd.arg(format!("--start-from={item}"));
    }
    for pattern in target.include {
        charon_cmd.arg(format!("--include={pattern}"));
    }
    charon_cmd
        .arg("--")
        .args(["-p", target.crate_name, "--lib", "--locked"])
        .stdin(Stdio::null());

    let charon_out = charon_cmd.output().with_context(|| {
        format!(
            "failed invoking Charon ({}) for crate `{}` (ensure rustup toolchain `{CHARON_RUST_TOOLCHAIN}` with rustc-dev, llvm-tools, rust-src, miri is installed)",
            toolchain.charon.display(),
            target.crate_name
        )
    })?;
    ensure!(
        charon_out.status.success(),
        "Charon failed for crate `{}` (exit {}):\nstdout:\n{}\nstderr:\n{}",
        target.crate_name,
        charon_out.status,
        String::from_utf8_lossy(&charon_out.stdout),
        String::from_utf8_lossy(&charon_out.stderr)
    );
    ensure!(
        llbc_path.is_file(),
        "Charon did not emit expected LLBC file {}",
        llbc_path.display()
    );

    let aeneas_out = Command::new(&toolchain.aeneas)
        .current_dir(repo_root)
        .args([
            "-backend",
            "lean",
            "-use-lean-modules",
            "false",
            "-no-progress-bar",
            "-abort-on-error",
            "-dest",
        ])
        .arg(&temp_dir.path)
        .arg(&llbc_path)
        .stdin(Stdio::null())
        .output()
        .with_context(|| {
            format!(
                "failed invoking Aeneas ({}) for crate `{}`",
                toolchain.aeneas.display(),
                target.crate_name
            )
        })?;
    ensure!(
        aeneas_out.status.success(),
        "Aeneas failed for crate `{}` (exit {}):\nstdout:\n{}\nstderr:\n{}",
        target.crate_name,
        aeneas_out.status,
        String::from_utf8_lossy(&aeneas_out.stdout),
        String::from_utf8_lossy(&aeneas_out.stderr)
    );

    let generated_path = temp_dir.path.join(target.generated_lean_filename);
    let raw_lean = fs::read_to_string(&generated_path).with_context(|| {
        format!(
            "Aeneas did not emit expected Lean file {}",
            generated_path.display()
        )
    })?;

    let normalized_body = normalize_source_paths(&raw_lean, repo_root);
    let header = format_aeneas_header(target, &rust_source_sha256);
    let final_lean = format!("{header}{normalized_body}");

    enforce_aeneas_security_gate(&final_lean, target.output_lean_rel)?;
    Ok(final_lean)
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

pub fn run_extract_aeneas(repo_root: &Path, args: &ExtractAeneasArgs) -> Result<()> {
    let targets = select_targets(args.crate_filter.as_deref())?;
    let toolchain = resolve_aeneas_toolchain()?;

    for target in targets {
        let generated = extract_target_to_string(repo_root, &toolchain, target)?;
        let gen_sha = sha256_hex_bytes(generated.as_bytes());
        let out_path = repo_root.join(target.output_lean_rel);

        if args.check_only {
            let on_disk = fs::read_to_string(&out_path).with_context(|| {
                format!(
                    "missing checked-in Aeneas file {} (run `cargo run --locked -p xtask -- extract-aeneas`)",
                    out_path.display()
                )
            })?;
            if on_disk != generated {
                let disk_sha = sha256_hex_bytes(on_disk.as_bytes());
                let diff = first_diff_summary(&generated, &on_disk);
                bail!(
                    "checked-in Aeneas module {} drifted from {} (expected sha256:{gen_sha}, on-disk sha256:{disk_sha}; {diff}); re-run `cargo run --locked -p xtask -- extract-aeneas`",
                    target.output_lean_rel,
                    target.rust_source_rel
                );
            }
            println!(
                "OK: {} matches Charon+Aeneas extraction of {} byte-for-byte ({} bytes, sha256:{gen_sha}, zero-axiom gate verified)",
                target.output_lean_rel,
                target.rust_source_rel,
                generated.len()
            );
        } else {
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent)
                    .with_context(|| format!("failed creating {}", parent.display()))?;
            }
            fs::write(&out_path, &generated)
                .with_context(|| format!("failed writing {}", out_path.display()))?;
            println!(
                "Extracted {} -> {} ({} bytes, sha256:{gen_sha}; zero-axiom gate verified)",
                target.rust_source_rel,
                target.output_lean_rel,
                generated.len()
            );
        }
    }

    Ok(())
}

const REQUIRED_CORE_MANIFESTS: &[(&str, &str)] = &[
    ("programs/shillbot/Cargo.toml", "shillbot-core"),
    (
        "programs/extension-credit/Cargo.toml",
        "extension-credit-core",
    ),
    ("programs/coordination-game/Cargo.toml", "xchain-core"),
];

const REQUIRED_CORE_CALLSITES: &[(&str, &str)] = &[
    // shillbot -> shillbot-core
    (
        "programs/shillbot/src/scoring.rs",
        "shillbot_core::compute_payout(",
    ),
    (
        "programs/shillbot/src/scoring.rs",
        "shillbot_core::compute_challenge_bond(",
    ),
    (
        "programs/shillbot/src/instructions/approve_task.rs",
        "shillbot_core::plan_approve(",
    ),
    (
        "programs/shillbot/src/instructions/challenge_task.rs",
        "shillbot_core::plan_challenge(",
    ),
    (
        "programs/shillbot/src/instructions/claim_task.rs",
        "shillbot_core::plan_claim(",
    ),
    (
        "programs/shillbot/src/instructions/claim_task_session.rs",
        "shillbot_core::plan_claim_session(",
    ),
    (
        "programs/shillbot/src/instructions/close_agent_state.rs",
        "shillbot_core::plan_close_agent_state(",
    ),
    (
        "programs/shillbot/src/instructions/create_session.rs",
        "shillbot_core::plan_create_session(",
    ),
    (
        "programs/shillbot/src/instructions/create_task.rs",
        "shillbot_core::plan_create_task(",
    ),
    (
        "programs/shillbot/src/instructions/emergency_return.rs",
        "shillbot_core::plan_emergency_return(",
    ),
    (
        "programs/shillbot/src/instructions/expire_task.rs",
        "shillbot_core::plan_expire(",
    ),
    (
        "programs/shillbot/src/instructions/finalize_task.rs",
        "shillbot_core::plan_finalize(",
    ),
    (
        "programs/shillbot/src/instructions/resolve_challenge.rs",
        "shillbot_core::plan_resolve_challenge(",
    ),
    (
        "programs/shillbot/src/instructions/resolve_challenge_default.rs",
        "shillbot_core::plan_resolve_challenge_default(",
    ),
    (
        "programs/shillbot/src/instructions/set_payout_to.rs",
        "shillbot_core::plan_set_payout_to(",
    ),
    (
        "programs/shillbot/src/instructions/submit_work.rs",
        "shillbot_core::plan_submit(",
    ),
    (
        "programs/shillbot/src/instructions/submit_work_session.rs",
        "shillbot_core::plan_submit_session(",
    ),
    (
        "programs/shillbot/src/instructions/update_params.rs",
        "shillbot_core::validate_update_params(",
    ),
    (
        "programs/shillbot/src/instructions/verify_task.rs",
        "shillbot_core::plan_verify_oracle(",
    ),
    (
        "programs/shillbot/src/instructions/verify_task_attested.rs",
        "shillbot_core::plan_verify_attested(",
    ),
    // extension-credit -> extension-credit-core
    (
        "programs/extension-credit/src/instructions/open_advance.rs",
        "extension_credit_core::plan_open_advance(",
    ),
    (
        "programs/extension-credit/src/instructions/route_and_recoup.rs",
        "extension_credit_core::plan_recoup(",
    ),
    (
        "programs/extension-credit/src/instructions/mark_default.rs",
        "extension_credit_core::plan_mark_default(",
    ),
    (
        "programs/extension-credit/src/instructions/close_advance.rs",
        "extension_credit_core::plan_close_advance(",
    ),
    (
        "programs/extension-credit/src/instructions/sweep_closed_advance.rs",
        "extension_credit_core::plan_sweep_closed_advance(",
    ),
    // coordination-game -> xchain-core
    (
        "programs/coordination-game/src/instructions/xchain.rs",
        "xchain_core::plan_initialize_xpool(",
    ),
    (
        "programs/coordination-game/src/instructions/xchain.rs",
        "xchain_core::plan_pool_deposit(",
    ),
    (
        "programs/coordination-game/src/instructions/xchain.rs",
        "xchain_core::plan_pool_withdraw(",
    ),
    (
        "programs/coordination-game/src/instructions/xchain.rs",
        "xchain_core::plan_create_xmatch(",
    ),
    (
        "programs/coordination-game/src/instructions/xchain.rs",
        "xchain_core::plan_lock_tranche(",
    ),
    (
        "programs/coordination-game/src/instructions/xchain.rs",
        "xchain_core::plan_open_xclaim(",
    ),
    (
        "programs/coordination-game/src/instructions/xchain.rs",
        "xchain_core::plan_supersede_xclaim(",
    ),
    (
        "programs/coordination-game/src/instructions/xchain.rs",
        "xchain_core::plan_counter_equivocation(",
    ),
    (
        "programs/coordination-game/src/instructions/xchain.rs",
        "xchain_core::plan_local_equivocation(",
    ),
    (
        "programs/coordination-game/src/instructions/xchain.rs",
        "xchain_core::plan_downgrade_xclaim_with_cert(",
    ),
    (
        "programs/coordination-game/src/instructions/xchain.rs",
        "xchain_core::plan_settle_xmatch(",
    ),
    (
        "programs/coordination-game/src/instructions/xchain.rs",
        "xchain_core::plan_settle_xclaim(",
    ),
    (
        "programs/coordination-game/src/instructions/xchain.rs",
        "xchain_core::plan_refund_xmatch(",
    ),
    (
        "programs/coordination-game/src/cert.rs",
        "xchain_core::derive_claim_outcome(",
    ),
    (
        "programs/coordination-game/src/payoff.rs",
        "xchain_core::is_xleg_win_all(",
    ),
    (
        "programs/coordination-game/src/payoff.rs",
        "xchain_core::is_xleg_lose_all(",
    ),
];

/// Verifies that all three live Solana Anchor programs (`shillbot`,
/// `extension-credit`, `coordination-game`) depend on their Aeneas-extracted
/// pure-Rust core crates (`shillbot-core`, `extension-credit-core`, `xchain-core`)
/// and invoke them directly across their instruction handlers (zero shadow-crate drift).
pub fn run_check_core_wiring(repo_root: &Path) -> Result<()> {
    for (rel_path, needle) in REQUIRED_CORE_MANIFESTS {
        let path = repo_root.join(rel_path);
        let content = fs::read_to_string(&path)
            .with_context(|| format!("failed reading {}", path.display()))?;
        ensure!(
            content.contains(needle),
            "{rel_path} must depend on `{needle}` (no shadow-crate drift)"
        );
    }

    for (rel_path, callsite) in REQUIRED_CORE_CALLSITES {
        let path = repo_root.join(rel_path);
        let content = fs::read_to_string(&path)
            .with_context(|| format!("failed reading {}", path.display()))?;
        ensure!(
            content.contains(callsite),
            "{rel_path} must delegate directly to `{callsite}`"
        );
    }

    println!(
        "OK: shillbot (-> shillbot-core), extension-credit (-> extension-credit-core), and coordination-game (-> xchain-core) are wired cleanly across {} manifests and {} callsites",
        REQUIRED_CORE_MANIFESTS.len(),
        REQUIRED_CORE_CALLSITES.len()
    );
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
    fn normalize_source_paths_strips_repo_root_machine_paths_and_rustc_hash() {
        let fake_root = Path::new("/Users/alice/swarm/swarm-tips-repo");
        let raw = "\
/-- [protocol_math::mul_div_u64]:\r\n\
    Source: '/Users/alice/swarm/swarm-tips-repo/crates/protocol-math/src/lib.rs', lines 438:0-448:1\r\n\
    Source: '/home/runner/work/swarm-tips/swarm-tips/crates/chain-core/src/game.rs', lines 99:0-137:1\r\n\
    Source: '/workspace/crates/protocol-math/src/lib.rs', lines 1:0-10:1\r\n\
    Source: '/rustc/4a4ef493e3a1488c6e321570238084b38948f6db/library/core/src/option.rs', lines 2875:4-2875:64\r\n\
    Source: '/Users/bob/.rustup/toolchains/nightly/lib/rustlib/src/rust/library/core/src/option.rs', lines 2889:4-2889:49\r\n\
    Visibility: public -/\r\n";

        let normalized = normalize_source_paths(raw, fake_root);
        assert!(!normalized.contains('\r'));
        assert!(normalized.contains("Source: 'crates/protocol-math/src/lib.rs', lines 438:0-448:1"));
        assert!(normalized.contains("Source: 'crates/chain-core/src/game.rs', lines 99:0-137:1"));
        assert!(normalized.contains("Source: 'crates/protocol-math/src/lib.rs', lines 1:0-10:1"));
        assert!(normalized
            .contains("Source: '/rustc/library/core/src/option.rs', lines 2875:4-2875:64"));
        assert!(normalized
            .contains("Source: '/rustc/library/core/src/option.rs', lines 2889:4-2889:49"));
        enforce_aeneas_security_gate(&normalized, "normalized-test").unwrap();

        // Must be idempotent.
        assert_eq!(normalize_source_paths(&normalized, fake_root), normalized);
    }

    #[test]
    fn security_gate_rejects_axioms_sorry_unsafe_opaque_extern_native_decide_and_abs_paths() {
        let clean = "\
-- @aeneas-crate: protocol-math
import Aeneas
namespace protocol_math
def ok_fn (x : Std.U64) : Result Std.U64 := ok x
end protocol_math
";
        enforce_aeneas_security_gate(clean, "clean").unwrap();

        let bad_cases = [
            ("inline axiom", "axiom foo : False\n"),
            ("multiline axiom", "axiom\n  core.result.Result.ok : Type\n"),
            ("sorry", "theorem bad : False := by sorry\n"),
            ("unsafe", "unsafe def bad : Nat := 0\n"),
            ("opaque", "opaque hidden : Nat\n"),
            ("extern attr", "@[extern \"c_bad\"] def f : Nat := 0\n"),
            (
                "compound extern attr",
                "@[inline, extern \"c_bad\"] def f : Nat := 0\n",
            ),
            ("native_decide", "theorem t : 1 = 1 := by native_decide\n"),
            ("macos host path", "-- Source: '/Users/dev/secret/lib.rs'\n"),
            ("linux host path", "-- Source: '/home/runner/work/lib.rs'\n"),
        ];

        for (name, snippet) in bad_cases {
            assert!(
                enforce_aeneas_security_gate(snippet, name).is_err(),
                "security gate MUST reject `{name}`"
            );
        }
    }

    #[test]
    fn deterministic_header_contains_pinned_metadata_and_passes_security_gate() {
        let target = &EXTRACT_TARGETS[0];
        let sha = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let h1 = format_aeneas_header(target, sha);
        let h2 = format_aeneas_header(target, sha);
        assert_eq!(h1, h2);
        assert!(h1.contains("-- @aeneas-crate: protocol-math\n"));
        assert!(h1.contains(&format!("-- @aeneas-rev: {AENEAS_REV}\n")));
        assert!(h1.contains(&format!("-- @charon-rev: {CHARON_REV}\n")));
        assert!(h1.contains("-- @rust-source: crates/protocol-math/src/lib.rs\n"));
        assert!(h1.contains(&format!("-- @rust-source-sha256: {sha}\n")));
        enforce_aeneas_security_gate(&h1, "header").unwrap();
    }

    #[test]
    fn select_targets_filters_by_crate_and_rejects_unknown() {
        let all = select_targets(None).unwrap();
        assert_eq!(all.len(), 6);
        assert_eq!(all[0].crate_name, "protocol-math");
        assert_eq!(all[1].crate_name, "chain-core");
        assert_eq!(all[2].crate_name, "shillbot-core");
        assert_eq!(all[3].crate_name, "extension-credit-core");
        assert_eq!(all[4].crate_name, "xchain-core");
        assert_eq!(all[5].crate_name, "aeneas-cert");

        assert_eq!(all[0].start_from.len(), 7);
        assert_eq!(all[1].start_from.len(), 5);
        assert_eq!(all[2].start_from.len(), 36);
        assert_eq!(all[3].start_from.len(), 13);
        assert!(all[3]
            .start_from
            .contains(&"extension_credit_core::effective_rent_floor"));
        assert!(all[3]
            .start_from
            .contains(&"extension_credit_core::classify_delivery"));
        assert!(all[3]
            .start_from
            .contains(&"extension_credit_core::can_sweep_surplus_on_close"));
        assert!(all[3]
            .start_from
            .contains(&"extension_credit_core::is_default_mature"));
        assert_eq!(all[4].start_from.len(), 63);
        assert!(all[4]
            .start_from
            .contains(&"xchain_core::plan_downgrade_xclaim_with_cert"));
        assert_eq!(all[5].start_from.len(), 22);

        let expected = [
            (
                "protocol-math",
                "proofs/SoftwareFV/Aeneas/ProtocolMath.lean",
            ),
            ("chain-core", "proofs/SoftwareFV/Aeneas/ChainCoreGame.lean"),
            (
                "shillbot-core",
                "proofs/SoftwareFV/Aeneas/ShillbotCore.lean",
            ),
            (
                "extension-credit-core",
                "proofs/SoftwareFV/Aeneas/ExtensionCreditCore.lean",
            ),
            ("xchain-core", "proofs/SoftwareFV/Aeneas/XchainCore.lean"),
            ("aeneas-cert", "proofs/SoftwareFV/Aeneas/AeneasCert.lean"),
        ];
        for (crate_name, lean_rel) in expected {
            let selected = select_targets(Some(crate_name)).unwrap();
            assert_eq!(selected.len(), 1);
            assert_eq!(selected[0].output_lean_rel, lean_rel);
        }

        assert!(select_targets(Some("nonexistent-crate")).is_err());
    }

    #[test]
    fn check_core_wiring_passes_on_workspace_and_rejects_missing_manifest_or_callsite() {
        let root = workspace_root();
        run_check_core_wiring(&root).unwrap();

        // Build a synthetic workspace tree containing all required manifests and callsites.
        let tmp = ScopedTempDir::create("xtask-core-wiring-test").unwrap();
        for (rel_path, _) in REQUIRED_CORE_MANIFESTS
            .iter()
            .chain(REQUIRED_CORE_CALLSITES.iter())
        {
            let dst = tmp.path.join(rel_path);
            if let Some(parent) = dst.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            if !dst.exists() {
                fs::copy(root.join(rel_path), &dst).unwrap();
            }
        }
        run_check_core_wiring(&tmp.path).unwrap();

        // Dropping a core crate from a program manifest MUST fail.
        let shillbot_manifest = tmp.path.join("programs/shillbot/Cargo.toml");
        let orig_manifest = fs::read_to_string(&shillbot_manifest).unwrap();
        fs::write(
            &shillbot_manifest,
            orig_manifest.replace("shillbot-core", "shadow-core"),
        )
        .unwrap();
        let err = run_check_core_wiring(&tmp.path).unwrap_err().to_string();
        assert!(err.contains("shillbot-core"), "unexpected error: {err}");
        fs::write(&shillbot_manifest, orig_manifest).unwrap();

        // Dropping a core callsite from an instruction handler MUST fail.
        let xchain_ix = tmp
            .path
            .join("programs/coordination-game/src/instructions/xchain.rs");
        let orig_xchain = fs::read_to_string(&xchain_ix).unwrap();
        fs::write(
            &xchain_ix,
            orig_xchain.replace("xchain_core::plan_settle_xmatch(", "local_settle_xmatch("),
        )
        .unwrap();
        let err = run_check_core_wiring(&tmp.path).unwrap_err().to_string();
        assert!(
            err.contains("xchain_core::plan_settle_xmatch("),
            "unexpected error: {err}"
        );
        fs::write(&xchain_ix, orig_xchain).unwrap();

        // Dropping an extension-credit callsite MUST also fail.
        let recoup_ix = tmp
            .path
            .join("programs/extension-credit/src/instructions/route_and_recoup.rs");
        let orig_recoup = fs::read_to_string(&recoup_ix).unwrap();
        fs::write(
            &recoup_ix,
            orig_recoup.replace("extension_credit_core::plan_recoup(", "local_recoup("),
        )
        .unwrap();
        let err = run_check_core_wiring(&tmp.path).unwrap_err().to_string();
        assert!(
            err.contains("extension_credit_core::plan_recoup("),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn checked_in_aeneas_outputs_pass_security_gate_and_match_source_hashes() {
        let root = workspace_root();
        for target in EXTRACT_TARGETS {
            let lean_path = root.join(target.output_lean_rel);
            let lean_src = fs::read_to_string(&lean_path).unwrap_or_else(|e| {
                panic!(
                    "missing checked-in Aeneas file {}: {e}",
                    lean_path.display()
                )
            });
            enforce_aeneas_security_gate(&lean_src, target.output_lean_rel).unwrap();

            let rust_bytes = fs::read(root.join(target.rust_source_rel)).unwrap();
            let rust_sha = sha256_hex_bytes(&rust_bytes);
            let expected_header = format_aeneas_header(target, &rust_sha);
            assert!(
                lean_src.starts_with(&expected_header),
                "{} header drifted from current {} (sha256:{rust_sha}); re-run `cargo run --locked -p xtask -- extract-aeneas`",
                target.output_lean_rel,
                target.rust_source_rel
            );
        }
    }
}
