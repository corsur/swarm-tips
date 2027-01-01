#![forbid(unsafe_code)]
#![deny(warnings)]
#![deny(clippy::all)]
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

mod bounty_scope;
mod e2e_inventory;
mod extract_aeneas;
mod extract_protocol_math;
mod extract_verity;
mod fetch_promotion_candidates;
mod http;
mod inbox_eval;
mod mirror_proof_registry;
mod platform_constants_guard;
mod promote_pipeline;
mod proof_audit;
#[cfg(test)]
mod python_guardrail_tests;
#[cfg(test)]
mod sdk_boundary_tests;
mod select_e2e;
#[cfg(test)]
mod workflow_parity_tests;
mod workspace_root;

use anyhow::{bail, ensure, Result};
use fetch_promotion_candidates::FetchCandidatesArgs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const USAGE: &str = "\
usage: cargo xtask <subcommand> [args...]

Subcommands:
  sync-bounty-scope [--check]
  check-constants
  check-e2e-inventory
  bump-client <semver> | --check
  extract-aeneas [--crate <name>] [--check]
  check-core-wiring
  extract-verity [--contract <name>] [--check]
  extract-protocol-math-lean [--check]
  check-protocol-math-wiring
  prepare-proof-promotion-audit [--package <dir>]
  check-proof-sources [--package <dir>]
  check-frozen-defs-append-only [--base-registry <path>] [--package <dir>]
  export-proof-declarations <package-root> <exporter-bin> <module> <inventory.json> <export.txt>
  check-proof-export-coverage <inventory.json> <export.txt> <coverage.json>
  check-statement-expr-stability <package-root> <lean4export-bin> <module-name> <standalone-statement-file> <generated-namespace>
  check-promoted-statements-expr-stability <package-root> <lean4export-bin> <candidates-dir>
  write-proof-verification-receipt <report-root> <lean4export-rev> <nanoda-rev>
  check-proof-axiom-audit <audit-output.txt> [registry.json]
  fetch-promotion-candidates --out-dir <dir> [--api <url>] [--network <net>] [--bucket <gcs-bucket>] [--project <gcp-project>] [--registry <path>] [--catalog-dir <dir>] [--allowed-poster <wallet>] [--tasks-file <json>] [--rejected-file <json>] [--dry-run-registry <tmp-dir>] [--task-id <id>]
  audit-staged-candidates --staged-dir <dir> --verdicts-out <json> [--package <dir>] [--network <net>] [--skip-nanoda]
  apply-verified-promotions --staged-dir <dir> --verdicts <json> [--registry <path>] [--package <dir>] [--rejected-file <json>] [--public-base-url <url>]
  promote-pipeline --network <net> --dry-run-registry <tmp-dir> [--api <url>] [--bucket <gcs-bucket>] [--project <gcp-project>] [--catalog-dir <dir>] [--allowed-poster <wallet>] [--tasks-file <json>] [--task-id <id>] [--skip-nanoda]
  mirror-proof-registry --project <gcp-project> --package <package-root>
  inbox-eval <state-dir> <snapshot.json> <case> <request-json>
  select-e2e [--base <sha>] [--head <sha>] [--files <path>...] [--all] [--check] [--github-output <path>] [--json]";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match dispatch(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err:#}");
            ExitCode::FAILURE
        }
    }
}

fn workspace_root() -> Result<PathBuf> {
    let root = workspace_root::resolve_workspace_root();
    ensure!(
        root.is_dir(),
        "workspace root does not exist: {}",
        root.display()
    );
    Ok(root)
}

fn dispatch(args: &[String]) -> Result<()> {
    let Some(cmd) = args.first().map(String::as_str) else {
        bail!("{USAGE}");
    };
    let rest = &args[1..];
    match cmd {
        "--help" | "-h" | "help" => {
            println!("{USAGE}");
            Ok(())
        }
        "sync-bounty-scope" => {
            let root = workspace_root()?;
            let (check_only, fail_on_stale) = match rest {
                [] => (false, false),
                [flag] if flag == "--check" => (true, false),
                [a, b]
                    if (a == "--check" && b == "--fail-on-stale")
                        || (a == "--fail-on-stale" && b == "--check") =>
                {
                    (true, true)
                }
                _ => bail!("{USAGE}"),
            };
            bounty_scope::run_sync_bounty_scope_with_options(&root, check_only, fail_on_stale)
        }
        "check-constants" => {
            ensure!(rest.is_empty(), "{USAGE}");
            let root = workspace_root()?;
            platform_constants_guard::run_check_constants(&root)
        }
        "check-e2e-inventory" => {
            ensure!(rest.is_empty(), "{USAGE}");
            let root = workspace_root()?;
            e2e_inventory::run_check_e2e_inventory(&root)?;
            println!(
                "OK: {} is valid and complete.",
                e2e_inventory::E2E_INVENTORY_REL_PATH
            );
            Ok(())
        }
        "bump-client" => {
            let root = workspace_root()?;
            platform_constants_guard::dispatch_bump_client(&root, rest)
        }
        "extract-aeneas" => {
            let root = workspace_root()?;
            let aeneas_args = parse_extract_aeneas_args(rest)?;
            extract_aeneas::run_extract_aeneas(&root, &aeneas_args)
        }
        "check-core-wiring" => {
            ensure!(rest.is_empty(), "{USAGE}");
            let root = workspace_root()?;
            extract_aeneas::run_check_core_wiring(&root)
        }
        "extract-verity" => {
            let root = workspace_root()?;
            let verity_args = parse_extract_verity_args(rest)?;
            extract_verity::run_extract_verity(&root, &verity_args)
        }
        "extract-protocol-math-lean" => {
            let root = workspace_root()?;
            let check_only = match rest {
                [] => false,
                [flag] if flag == "--check" => true,
                _ => bail!("{USAGE}"),
            };
            extract_protocol_math::run_extract_protocol_math_lean(&root, check_only)
        }
        "check-protocol-math-wiring" => {
            ensure!(rest.is_empty(), "{USAGE}");
            let root = workspace_root()?;
            extract_protocol_math::run_check_protocol_math_wiring(&root)
        }
        "prepare-proof-promotion-audit" => {
            let pkg = parse_optional_package(rest)?;
            proof_audit::prepare_proof_promotion_audit(&pkg)
        }
        "check-proof-sources" => {
            let root = workspace_root()?;
            let pkg = parse_optional_package(rest)?;
            proof_audit::check_proof_sources(&root, &pkg)
        }
        "check-frozen-defs-append-only" => {
            let root = workspace_root()?;
            let (pkg, base_reg) = parse_frozen_defs_append_only_args(rest)?;
            proof_audit::check_frozen_defs_append_only(&root, &pkg, base_reg.as_deref())
        }
        "export-proof-declarations" => {
            ensure!(rest.len() == 5, "{USAGE}");
            proof_audit::export_proof_declarations(
                Path::new(&rest[0]),
                Path::new(&rest[1]),
                &rest[2],
                Path::new(&rest[3]),
                Path::new(&rest[4]),
            )
        }
        "check-proof-export-coverage" => {
            ensure!(rest.len() == 3, "{USAGE}");
            proof_audit::check_proof_export_coverage_files(
                Path::new(&rest[0]),
                Path::new(&rest[1]),
                Path::new(&rest[2]),
            )
        }
        "check-statement-expr-stability" => {
            ensure!(rest.len() == 5, "{USAGE}");
            proof_audit::check_statement_expr_stability(
                Path::new(&rest[0]),
                Path::new(&rest[1]),
                &rest[2],
                Path::new(&rest[3]),
                &rest[4],
            )
        }
        "check-promoted-statements-expr-stability" => {
            ensure!(rest.len() == 3, "{USAGE}");
            proof_audit::check_promoted_statements_expr_stability(
                Path::new(&rest[0]),
                Path::new(&rest[1]),
                Path::new(&rest[2]),
            )
        }
        "write-proof-verification-receipt" => {
            ensure!(rest.len() == 3, "{USAGE}");
            proof_audit::write_proof_verification_receipt(Path::new(&rest[0]), &rest[1], &rest[2])
        }
        "check-proof-axiom-audit" => {
            ensure!((1..=2).contains(&rest.len()), "{USAGE}");
            let reg = rest.get(1).map(Path::new);
            proof_audit::check_proof_axiom_audit(Path::new(&rest[0]), reg).map(|_| ())
        }
        "fetch-promotion-candidates" => {
            let fetch_args = parse_fetch_candidates_args(rest, true)?;
            fetch_promotion_candidates::run_fetch_promotion_candidates(&fetch_args)
        }
        "audit-staged-candidates" => {
            let root = workspace_root()?;
            let audit_args = parse_audit_staged_args(rest)?;
            promote_pipeline::run_audit_staged_candidates(&root, &audit_args)
        }
        "apply-verified-promotions" => {
            let apply_args = parse_apply_verified_args(rest)?;
            let count = promote_pipeline::apply_verified_promotions(&apply_args)?;
            println!("reconstructed and promoted {count} verified candidate(s)");
            Ok(())
        }
        "promote-pipeline" => {
            let root = workspace_root()?;
            let pipe_args = parse_promote_pipeline_args(rest)?;
            promote_pipeline::run_promote_pipeline(&root, &pipe_args)
        }
        "mirror-proof-registry" => {
            let (project, package) = parse_mirror_args(rest)?;
            mirror_proof_registry::mirror_proof_registry(&project, &package)
        }
        "inbox-eval" => {
            ensure!(rest.len() == 4, "{USAGE}");
            let out = inbox_eval::run_inbox_eval(
                Path::new(&rest[0]),
                Path::new(&rest[1]),
                &rest[2],
                &rest[3],
            )?;
            println!("{out}");
            Ok(())
        }
        "select-e2e" => {
            let root = workspace_root()?;
            select_e2e::run_cli(&root, rest)
        }
        other => bail!("unknown xtask subcommand `{other}`\n\n{USAGE}"),
    }
}

fn parse_optional_package(args: &[String]) -> Result<PathBuf> {
    match args {
        [] => Ok(workspace_root()?.join("proofs").join("SwarmProofs")),
        [single] if !single.starts_with('-') => Ok(PathBuf::from(single)),
        [flag, path] if flag == "--package" => Ok(PathBuf::from(path)),
        [combined] if combined.starts_with("--package=") => {
            let p = combined.trim_start_matches("--package=");
            ensure!(!p.is_empty(), "--package requires a path");
            Ok(PathBuf::from(p))
        }
        _ => bail!("{USAGE}"),
    }
}

fn parse_mirror_args(args: &[String]) -> Result<(String, PathBuf)> {
    let mut project: Option<String> = None;
    let mut package: Option<PathBuf> = None;
    let mut i = 0usize;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg == "--project" {
            let val = args
                .get(i + 1)
                .ok_or_else(|| anyhow::anyhow!("missing value for --project"))?;
            project = Some(val.clone());
            i += 2;
        } else if let Some(val) = arg.strip_prefix("--project=") {
            project = Some(val.to_string());
            i += 1;
        } else if arg == "--package" {
            let val = args
                .get(i + 1)
                .ok_or_else(|| anyhow::anyhow!("missing value for --package"))?;
            package = Some(PathBuf::from(val));
            i += 2;
        } else if let Some(val) = arg.strip_prefix("--package=") {
            package = Some(PathBuf::from(val));
            i += 1;
        } else {
            bail!("unexpected argument `{arg}`\n\n{USAGE}");
        }
    }
    let proj = project.ok_or_else(|| anyhow::anyhow!("--project is required\n\n{USAGE}"))?;
    let pkg = package.ok_or_else(|| anyhow::anyhow!("--package is required\n\n{USAGE}"))?;
    Ok((proj, pkg))
}

fn parse_fetch_candidates_args(
    args: &[String],
    require_out_dir: bool,
) -> Result<FetchCandidatesArgs> {
    let root = workspace_root()?;
    let mut api_base = String::from(fetch_promotion_candidates::DEFAULT_SHILLBOT_API);
    let mut network = String::from(fetch_promotion_candidates::DEFAULT_NETWORK);
    let mut bucket = String::from(fetch_promotion_candidates::DEFAULT_ARTIFACT_BUCKET);
    let mut project = String::from(fetch_promotion_candidates::DEFAULT_GCP_PROJECT);
    let mut registry_path = root
        .join("proofs")
        .join("SwarmProofs")
        .join("registry.json");
    let default_rejected = root
        .join("proofs")
        .join("SwarmProofs")
        .join("rejected-candidates.json");
    let mut rejected_file: Option<PathBuf> = if default_rejected.is_file() {
        Some(default_rejected)
    } else {
        None
    };
    let mut catalog_dir = root
        .join("tests")
        .join("fixtures")
        .join("lean")
        .join("catalog");
    let mut custom_posters: Vec<String> = Vec::new();
    let mut out_dir: Option<PathBuf> = None;
    let mut tasks_file: Option<PathBuf> = None;
    let mut dry_run_registry: Option<PathBuf> = None;
    let mut only_task_id: Option<String> = None;
    let mut firestore_fallback = true;

    let mut i = 0usize;
    while i < args.len() {
        let arg = args[i].as_str();
        let take_val = |flag: &str, idx: &mut usize| -> Result<String> {
            if let Some(eq_val) = arg.strip_prefix(&format!("{flag}=")) {
                ensure!(!eq_val.is_empty(), "{flag} requires a non-empty value");
                *idx += 1;
                return Ok(eq_val.to_string());
            }
            let val = args
                .get(*idx + 1)
                .ok_or_else(|| anyhow::anyhow!("missing value for {flag}"))?;
            ensure!(!val.is_empty(), "{flag} requires a non-empty value");
            *idx += 2;
            Ok(val.clone())
        };

        if arg == "--api" || arg.starts_with("--api=") {
            api_base = take_val("--api", &mut i)?;
        } else if arg == "--network" || arg.starts_with("--network=") {
            network = take_val("--network", &mut i)?;
        } else if arg == "--bucket" || arg.starts_with("--bucket=") {
            bucket = take_val("--bucket", &mut i)?;
        } else if arg == "--project" || arg.starts_with("--project=") {
            project = take_val("--project", &mut i)?;
        } else if arg == "--registry" || arg.starts_with("--registry=") {
            registry_path = PathBuf::from(take_val("--registry", &mut i)?);
        } else if arg == "--catalog-dir" || arg.starts_with("--catalog-dir=") {
            catalog_dir = PathBuf::from(take_val("--catalog-dir", &mut i)?);
        } else if arg == "--allowed-poster" || arg.starts_with("--allowed-poster=") {
            custom_posters.push(take_val("--allowed-poster", &mut i)?);
        } else if arg == "--out-dir" || arg.starts_with("--out-dir=") {
            out_dir = Some(PathBuf::from(take_val("--out-dir", &mut i)?));
        } else if arg == "--tasks-file" || arg.starts_with("--tasks-file=") {
            tasks_file = Some(PathBuf::from(take_val("--tasks-file", &mut i)?));
        } else if arg == "--rejected-file" || arg.starts_with("--rejected-file=") {
            rejected_file = Some(PathBuf::from(take_val("--rejected-file", &mut i)?));
        } else if arg == "--dry-run-registry" || arg.starts_with("--dry-run-registry=") {
            dry_run_registry = Some(PathBuf::from(take_val("--dry-run-registry", &mut i)?));
        } else if arg == "--task-id" || arg.starts_with("--task-id=") {
            only_task_id = Some(take_val("--task-id", &mut i)?);
        } else if arg == "--no-firestore-fallback" {
            firestore_fallback = false;
            i += 1;
        } else if arg == "--firestore-fallback" {
            firestore_fallback = true;
            i += 1;
        } else {
            bail!("unexpected argument `{arg}`\n\n{USAGE}");
        }
    }

    let allowed_posters = if custom_posters.is_empty() {
        fetch_promotion_candidates::PINNED_POSTER_WALLETS
            .iter()
            .map(|w| (*w).to_string())
            .collect()
    } else {
        custom_posters
    };
    let out_dir = match out_dir {
        Some(d) => d,
        None if !require_out_dir => dry_run_registry
            .as_ref()
            .map(|d| d.join("candidates"))
            .unwrap_or_else(|| PathBuf::from(".")),
        None => bail!("--out-dir is required\n\n{USAGE}"),
    };
    Ok(FetchCandidatesArgs {
        api_base,
        network,
        bucket,
        project,
        registry_path,
        catalog_dir,
        allowed_posters,
        out_dir,
        tasks_file,
        firestore_fallback,
        rejected_file,
        dry_run_registry,
        only_task_id,
    })
}

fn parse_audit_staged_args(args: &[String]) -> Result<promote_pipeline::AuditStagedArgs> {
    let root = workspace_root()?;
    let mut staged_dir: Option<PathBuf> = None;
    let mut package_root = root.join("proofs").join("SwarmProofs");
    let mut verdicts_out: Option<PathBuf> = None;
    let mut network = String::from(fetch_promotion_candidates::DEFAULT_NETWORK);
    let mut skip_nanoda = false;

    let mut i = 0usize;
    while i < args.len() {
        let arg = args[i].as_str();
        let take_val = |flag: &str, idx: &mut usize| -> Result<String> {
            if let Some(eq_val) = arg.strip_prefix(&format!("{flag}=")) {
                ensure!(!eq_val.is_empty(), "{flag} requires a non-empty value");
                *idx += 1;
                return Ok(eq_val.to_string());
            }
            let val = args
                .get(*idx + 1)
                .ok_or_else(|| anyhow::anyhow!("missing value for {flag}"))?;
            ensure!(!val.is_empty(), "{flag} requires a non-empty value");
            *idx += 2;
            Ok(val.clone())
        };
        if arg == "--staged-dir" || arg.starts_with("--staged-dir=") {
            staged_dir = Some(PathBuf::from(take_val("--staged-dir", &mut i)?));
        } else if arg == "--package" || arg.starts_with("--package=") {
            package_root = PathBuf::from(take_val("--package", &mut i)?);
        } else if arg == "--verdicts-out" || arg.starts_with("--verdicts-out=") {
            verdicts_out = Some(PathBuf::from(take_val("--verdicts-out", &mut i)?));
        } else if arg == "--network" || arg.starts_with("--network=") {
            network = take_val("--network", &mut i)?;
        } else if arg == "--skip-nanoda" {
            skip_nanoda = true;
            i += 1;
        } else {
            bail!("unexpected argument `{arg}`\n\n{USAGE}");
        }
    }

    if network != "mainnet" {
        let canonical_swarm_proofs_root = root.join("proofs").join("SwarmProofs");
        promote_pipeline::assert_dry_run_isolation_for_network(
            &network,
            Some(&package_root),
            &package_root.join("registry.json"),
            &canonical_swarm_proofs_root,
        )?;
    }

    Ok(promote_pipeline::AuditStagedArgs {
        staged_candidates_dir: staged_dir
            .ok_or_else(|| anyhow::anyhow!("--staged-dir is required\n\n{USAGE}"))?,
        package_root,
        verdicts_out: verdicts_out
            .ok_or_else(|| anyhow::anyhow!("--verdicts-out is required\n\n{USAGE}"))?,
        network,
        skip_nanoda,
    })
}

fn parse_frozen_defs_append_only_args(args: &[String]) -> Result<(PathBuf, Option<PathBuf>)> {
    let root = workspace_root()?;
    let mut package_root = root.join("proofs").join("SwarmProofs");
    let mut base_registry: Option<PathBuf> = None;

    let mut i = 0usize;
    while i < args.len() {
        let arg = args[i].as_str();
        let take_val = |flag: &str, idx: &mut usize| -> Result<String> {
            if let Some(eq_val) = arg.strip_prefix(&format!("{flag}=")) {
                ensure!(!eq_val.is_empty(), "{flag} requires a non-empty value");
                *idx += 1;
                return Ok(eq_val.to_string());
            }
            let val = args
                .get(*idx + 1)
                .ok_or_else(|| anyhow::anyhow!("missing value for {flag}"))?;
            ensure!(!val.is_empty(), "{flag} requires a non-empty value");
            *idx += 2;
            Ok(val.clone())
        };
        if arg == "--base-registry" || arg.starts_with("--base-registry=") {
            base_registry = Some(PathBuf::from(take_val("--base-registry", &mut i)?));
        } else if arg == "--package" || arg.starts_with("--package=") {
            package_root = PathBuf::from(take_val("--package", &mut i)?);
        } else {
            bail!("unexpected argument `{arg}`\n\n{USAGE}");
        }
    }
    Ok((package_root, base_registry))
}

fn parse_apply_verified_args(args: &[String]) -> Result<promote_pipeline::ApplyVerifiedArgs> {
    let root = workspace_root()?;
    let mut staged_dir: Option<PathBuf> = None;
    let mut verdicts_path: Option<PathBuf> = None;
    let mut package_root = root.join("proofs").join("SwarmProofs");
    let mut registry_path: Option<PathBuf> = None;
    let mut rejected_file: Option<PathBuf> = None;
    let mut public_base_url =
        String::from(fetch_promotion_candidates::DEFAULT_PUBLIC_REGISTRY_BASE_URL);

    let mut i = 0usize;
    while i < args.len() {
        let arg = args[i].as_str();
        let take_val = |flag: &str, idx: &mut usize| -> Result<String> {
            if let Some(eq_val) = arg.strip_prefix(&format!("{flag}=")) {
                ensure!(!eq_val.is_empty(), "{flag} requires a non-empty value");
                *idx += 1;
                return Ok(eq_val.to_string());
            }
            let val = args
                .get(*idx + 1)
                .ok_or_else(|| anyhow::anyhow!("missing value for {flag}"))?;
            ensure!(!val.is_empty(), "{flag} requires a non-empty value");
            *idx += 2;
            Ok(val.clone())
        };
        if arg == "--staged-dir" || arg.starts_with("--staged-dir=") {
            staged_dir = Some(PathBuf::from(take_val("--staged-dir", &mut i)?));
        } else if arg == "--verdicts" || arg.starts_with("--verdicts=") {
            verdicts_path = Some(PathBuf::from(take_val("--verdicts", &mut i)?));
        } else if arg == "--package" || arg.starts_with("--package=") {
            package_root = PathBuf::from(take_val("--package", &mut i)?);
        } else if arg == "--registry" || arg.starts_with("--registry=") {
            registry_path = Some(PathBuf::from(take_val("--registry", &mut i)?));
        } else if arg == "--rejected-file" || arg.starts_with("--rejected-file=") {
            rejected_file = Some(PathBuf::from(take_val("--rejected-file", &mut i)?));
        } else if arg == "--public-base-url" || arg.starts_with("--public-base-url=") {
            public_base_url = take_val("--public-base-url", &mut i)?;
        } else {
            bail!("unexpected argument `{arg}`\n\n{USAGE}");
        }
    }

    let reg = registry_path.unwrap_or_else(|| package_root.join("registry.json"));
    let rej = rejected_file.unwrap_or_else(|| package_root.join("rejected-candidates.json"));
    Ok(promote_pipeline::ApplyVerifiedArgs {
        staged_candidates_dir: staged_dir
            .ok_or_else(|| anyhow::anyhow!("--staged-dir is required\n\n{USAGE}"))?,
        verdicts_path: verdicts_path
            .ok_or_else(|| anyhow::anyhow!("--verdicts is required\n\n{USAGE}"))?,
        registry_path: reg,
        package_root,
        rejected_file: rej,
        public_base_url,
    })
}

fn parse_promote_pipeline_args(args: &[String]) -> Result<promote_pipeline::PromotePipelineArgs> {
    let mut filtered = Vec::with_capacity(args.len());
    let mut skip_nanoda = false;
    for a in args {
        if a == "--skip-nanoda" {
            skip_nanoda = true;
        } else {
            filtered.push(a.clone());
        }
    }
    let fetch = parse_fetch_candidates_args(&filtered, false)?;
    ensure!(
        fetch.dry_run_registry.is_some(),
        "promote-pipeline requires --dry-run-registry <tmp_dir>\n\n{USAGE}"
    );
    Ok(promote_pipeline::PromotePipelineArgs { fetch, skip_nanoda })
}

fn parse_extract_aeneas_args(args: &[String]) -> Result<extract_aeneas::ExtractAeneasArgs> {
    let mut crate_filter: Option<String> = None;
    let mut check_only = false;
    let mut i = 0usize;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg == "--check" {
            check_only = true;
            i += 1;
        } else if arg == "--crate" {
            let val = args
                .get(i + 1)
                .ok_or_else(|| anyhow::anyhow!("missing value for --crate\n\n{USAGE}"))?;
            ensure!(!val.is_empty(), "--crate requires a non-empty crate name");
            ensure!(
                crate_filter.is_none(),
                "--crate may only be specified once\n\n{USAGE}"
            );
            crate_filter = Some(val.clone());
            i += 2;
        } else if let Some(val) = arg.strip_prefix("--crate=") {
            ensure!(!val.is_empty(), "--crate requires a non-empty crate name");
            ensure!(
                crate_filter.is_none(),
                "--crate may only be specified once\n\n{USAGE}"
            );
            crate_filter = Some(val.to_string());
            i += 1;
        } else {
            bail!("unexpected argument `{arg}`\n\n{USAGE}");
        }
    }
    Ok(extract_aeneas::ExtractAeneasArgs {
        crate_filter,
        check_only,
    })
}

fn parse_extract_verity_args(args: &[String]) -> Result<extract_verity::ExtractVerityArgs> {
    let mut contract_filter: Option<String> = None;
    let mut check_only = false;
    let mut i = 0usize;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg == "--check" {
            check_only = true;
            i += 1;
        } else if arg == "--contract" {
            let val = args
                .get(i + 1)
                .ok_or_else(|| anyhow::anyhow!("missing value for --contract\n\n{USAGE}"))?;
            ensure!(
                !val.is_empty(),
                "--contract requires a non-empty contract name"
            );
            ensure!(
                contract_filter.is_none(),
                "--contract may only be specified once\n\n{USAGE}"
            );
            contract_filter = Some(val.clone());
            i += 2;
        } else if let Some(val) = arg.strip_prefix("--contract=") {
            ensure!(
                !val.is_empty(),
                "--contract requires a non-empty contract name"
            );
            ensure!(
                contract_filter.is_none(),
                "--contract may only be specified once\n\n{USAGE}"
            );
            contract_filter = Some(val.to_string());
            i += 1;
        } else {
            bail!("unexpected argument `{arg}`\n\n{USAGE}");
        }
    }
    Ok(extract_verity::ExtractVerityArgs {
        contract_filter,
        check_only,
    })
}

#[cfg(test)]
mod cli_tests {
    use super::*;

    #[test]
    fn parse_extract_aeneas_args_supports_crate_and_check_flags() {
        let empty = parse_extract_aeneas_args(&[]).unwrap();
        assert!(empty.crate_filter.is_none());
        assert!(!empty.check_only);

        let args: Vec<String> = ["--crate", "protocol-math", "--check"]
            .into_iter()
            .map(String::from)
            .collect();
        let parsed = parse_extract_aeneas_args(&args).unwrap();
        assert_eq!(parsed.crate_filter.as_deref(), Some("protocol-math"));
        assert!(parsed.check_only);

        let eq_args: Vec<String> = ["--crate=chain-core"]
            .into_iter()
            .map(String::from)
            .collect();
        let eq_parsed = parse_extract_aeneas_args(&eq_args).unwrap();
        assert_eq!(eq_parsed.crate_filter.as_deref(), Some("chain-core"));
        assert!(!eq_parsed.check_only);

        let missing_val: Vec<String> = ["--crate"].into_iter().map(String::from).collect();
        assert!(parse_extract_aeneas_args(&missing_val).is_err());

        let unknown: Vec<String> = ["--bogus"].into_iter().map(String::from).collect();
        assert!(parse_extract_aeneas_args(&unknown).is_err());
    }

    #[test]
    fn parse_extract_verity_args_supports_contract_and_check_flags() {
        let empty = parse_extract_verity_args(&[]).unwrap();
        assert!(empty.contract_filter.is_none());
        assert!(!empty.check_only);

        let args: Vec<String> = ["--contract", "ShillbotEscrow", "--check"]
            .into_iter()
            .map(String::from)
            .collect();
        let parsed = parse_extract_verity_args(&args).unwrap();
        assert_eq!(parsed.contract_filter.as_deref(), Some("ShillbotEscrow"));
        assert!(parsed.check_only);

        let eq_args: Vec<String> = ["--contract=ShillbotEscrow"]
            .into_iter()
            .map(String::from)
            .collect();
        let eq_parsed = parse_extract_verity_args(&eq_args).unwrap();
        assert_eq!(eq_parsed.contract_filter.as_deref(), Some("ShillbotEscrow"));
        assert!(!eq_parsed.check_only);

        let missing_val: Vec<String> = ["--contract"].into_iter().map(String::from).collect();
        assert!(parse_extract_verity_args(&missing_val).is_err());

        let unknown: Vec<String> = ["--bogus"].into_iter().map(String::from).collect();
        assert!(parse_extract_verity_args(&unknown).is_err());
    }

    #[test]
    fn sf4_parse_audit_staged_args_rejects_devnet_against_default_or_public_package() {
        let default_pkg_args: Vec<String> = [
            "--staged-dir",
            "/tmp/sf4-cands",
            "--verdicts-out",
            "/tmp/sf4-verdicts.json",
            "--network",
            "devnet",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        let err = parse_audit_staged_args(&default_pkg_args)
            .unwrap_err()
            .to_string();
        assert!(err.contains("devnet proofs never enter the public registry"));

        let isolated_args: Vec<String> = [
            "--staged-dir",
            "/tmp/sf4-cands",
            "--verdicts-out",
            "/tmp/sf4-verdicts.json",
            "--network",
            "devnet",
            "--package",
            "/tmp/sf4-isolated-dry-run/SwarmProofs",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        let ok = parse_audit_staged_args(&isolated_args).unwrap();
        assert_eq!(ok.network, "devnet");
    }
}
