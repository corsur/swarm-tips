//! Standalone, zero-credential local Lean verification CLI (`lean-verify-local`).
//!
//! Runs the exact same pure static precheck, `lean4export` v3 NDJSON kernel DAG
//! inspection, canonical policy definitions, and external kernel verifier output
//! evaluation used by the Swarm Tips / Shillbot verification pipeline.

#![deny(warnings)]
#![deny(clippy::all)]

use std::fs::File;
use std::io::{BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use lean_check::{
    audit_spec_wall, canonical_policy_json, compute_proof_metrics, evaluate_con_checker_output,
    evaluate_nanoda_output, generate_spec_mutations, inspect_lean4export_reader_with_polarity,
    policy_mode_and_imports, precheck_two_stage, statement_allows_disproof,
    validate_comparator_json, validate_used_swarm_proofs, CheckMode, CheckRequest,
    ConCheckerVerdict, ExportInspection, KernelVerdictRecord, LeanRun, NanodaConfig, Severity,
    TwoStagePreCheck, GUARD_THEOREM, MAX_COMPARATOR_JSON_BYTES, MAX_SPEC_SOURCE_BYTES,
};
use serde_json::{json, Value};

const DEFAULT_POLICY_VERSION: u32 = 5;

const USAGE: &str = "\
usage: lean-verify-local <subcommand> [options]

Subcommands:
  precheck --statement <Statement.lean> --proof <Proof.lean> [--policy <1..8>]
      Run exact two-stage static precheck (policy allowlist, compression limits,
      and bidirectional polarity) and print a JSON verdict.

  inspect-export --export <export.ndjson[.zst]> [--policy <1..8>] [--disproof]
      Inspect a lean4export v3 NDJSON (or zstd-compressed .ndjson.zst) file
      (axioms, declaration safety, def.hints schema, guard theorem polarity, and
      SwarmProofs citations) and print JSON metrics.

  verify-export --export <export.ndjson[.zst]> [--policy <1..8>] [--disproof]
                --challenge <challenge.ndjson[.zst]>
                [--con-leche <path>] [--con-ron <path>] [--nanoda <path>]
                [--inspect-only] [--allow-uncompared-nanoda]
      Run lean4export inspection AND invoke independent kernel verifier binaries
      (con-leche / con-ron with --compare <challenge>, plus optional nanoda_bin).
      Fails closed (exit 1) when zero kernel verifiers are supplied (unless
      --inspect-only is set) or when target statement equality was not verified
      against --challenge (unless --allow-uncompared-nanoda is explicitly set).

  spec-wall --statement <Statement.lean> [--witness <SpecTest.lean>]
            [--comparator <comparator.json>] [--json]
      Audit Lean statement (and optional witness / comparator.json) against
      SpecGuard static invariants.

  mutate-spec --statement <Statement.lean> [--json]
      Generate bounded deterministic SpecGuard mutation tests for a statement.

  policy <1..8>
      Print the exact canonical lean-attester-policy JSON bytes for version 1..=8.

Exit codes:
  0  Check passed / command succeeded
  1  Check failed or invalid invocation";

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq)]
enum CliCommand {
    Help,
    Policy {
        version: u32,
    },
    Precheck {
        statement_path: PathBuf,
        proof_path: PathBuf,
        policy_version: u32,
    },
    InspectExport {
        export_path: PathBuf,
        policy_version: u32,
        disproof: bool,
    },
    VerifyExport {
        export_path: PathBuf,
        policy_version: u32,
        disproof: bool,
        challenge_path: Option<PathBuf>,
        nanoda_bin: Option<PathBuf>,
        con_leche_bin: Option<PathBuf>,
        con_ron_bin: Option<PathBuf>,
        inspect_only: bool,
        allow_uncompared_nanoda: bool,
    },
    SpecWall {
        statement_path: PathBuf,
        witness_path: Option<PathBuf>,
        comparator_path: Option<PathBuf>,
        json: bool,
    },
    MutateSpec {
        statement_path: PathBuf,
        json: bool,
    },
}

#[derive(Debug, Clone)]
struct PolicyFields {
    version: u32,
    mode: CheckMode,
    statement_def: String,
    entry_theorem: String,
    axiom_allowlist: Vec<String>,
    import_allowlist: Vec<String>,
    max_build_secs: u64,
    max_build_mem_mb: u64,
}

#[derive(Debug, Clone)]
struct CommandOutcome {
    passed: bool,
    stdout_bytes: Vec<u8>,
}

struct TempFileGuard {
    path: PathBuf,
}

impl TempFileGuard {
    fn write_json(prefix: &str, value: &impl serde::Serialize) -> Result<Self, String> {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let filename = format!(
            "lean-verify-local-{prefix}-{}-{seq}.json",
            std::process::id()
        );
        let path = std::env::temp_dir().join(filename);
        let payload = serde_json::to_vec_pretty(value)
            .map_err(|e| format!("failed to serialize {prefix} config: {e}"))?;
        std::fs::write(&path, payload)
            .map_err(|e| format!("failed to write temporary file {}: {e}", path.display()))?;
        Ok(Self { path })
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn load_policy_fields(version: u32) -> Result<PolicyFields, String> {
    let raw = canonical_policy_json(version)
        .ok_or_else(|| format!("unknown lean policy version `{version}` (expected 1..=8)"))?;
    let (mode, import_allowlist) = policy_mode_and_imports(version)?;
    let parsed: Value = serde_json::from_slice(raw)
        .map_err(|e| format!("invalid canonical policy v{version} JSON: {e}"))?;

    let statement_def = parsed
        .get("statement_def")
        .and_then(Value::as_str)
        .unwrap_or("statementProp")
        .to_string();
    let entry_theorem = parsed
        .get("entry_theorem")
        .and_then(Value::as_str)
        .unwrap_or("proof")
        .to_string();
    let axiom_allowlist: Vec<String> = parsed
        .get("axiom_allowlist")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect()
        })
        .unwrap_or_default();
    if axiom_allowlist.is_empty() {
        return Err(format!(
            "canonical policy v{version} has empty axiom_allowlist"
        ));
    }
    let max_build_secs = parsed
        .get("max_build_secs")
        .and_then(Value::as_u64)
        .unwrap_or(120);
    let max_build_mem_mb = parsed
        .get("max_build_mem_mb")
        .and_then(Value::as_u64)
        .unwrap_or(4096);

    Ok(PolicyFields {
        version,
        mode,
        statement_def,
        entry_theorem,
        axiom_allowlist,
        import_allowlist,
        max_build_secs,
        max_build_mem_mb,
    })
}

fn parse_policy_version(raw: &str) -> Result<u32, String> {
    let version = raw
        .parse::<u32>()
        .map_err(|_| format!("invalid policy version `{raw}` (expected integer 1..=8)"))?;
    if canonical_policy_json(version).is_none() {
        return Err(format!(
            "unsupported policy version `{version}` (expected 1..=8)"
        ));
    }
    Ok(version)
}

fn take_flag_value(args: &[String], idx: &mut usize, flag: &str) -> Result<String, String> {
    let arg = &args[*idx];
    let prefix = format!("{flag}=");
    if let Some(eq_val) = arg.strip_prefix(&prefix) {
        if eq_val.is_empty() {
            return Err(format!("{flag} requires a non-empty value"));
        }
        *idx += 1;
        return Ok(eq_val.to_string());
    }
    let val = args
        .get(*idx + 1)
        .ok_or_else(|| format!("missing value for {flag}"))?;
    if val.is_empty() {
        return Err(format!("{flag} requires a non-empty value"));
    }
    *idx += 2;
    Ok(val.clone())
}

fn parse_args(args: &[String]) -> Result<CliCommand, String> {
    let Some(cmd) = args.first().map(String::as_str) else {
        return Err(USAGE.to_string());
    };
    let rest = &args[1..];
    match cmd {
        "--help" | "-h" | "help" => Ok(CliCommand::Help),
        "policy" => {
            if rest.len() != 1 {
                return Err("usage: lean-verify-local policy <1..8>".to_string());
            }
            let version = parse_policy_version(&rest[0])?;
            Ok(CliCommand::Policy { version })
        }
        "precheck" => {
            let mut statement_path: Option<PathBuf> = None;
            let mut proof_path: Option<PathBuf> = None;
            let mut policy_version = DEFAULT_POLICY_VERSION;
            let mut i = 0usize;
            while i < rest.len() {
                let arg = rest[i].as_str();
                if arg == "--statement" || arg.starts_with("--statement=") {
                    statement_path =
                        Some(PathBuf::from(take_flag_value(rest, &mut i, "--statement")?));
                } else if arg == "--proof" || arg.starts_with("--proof=") {
                    proof_path = Some(PathBuf::from(take_flag_value(rest, &mut i, "--proof")?));
                } else if arg == "--policy" || arg.starts_with("--policy=") {
                    let raw = take_flag_value(rest, &mut i, "--policy")?;
                    policy_version = parse_policy_version(&raw)?;
                } else {
                    return Err(format!(
                        "unexpected argument `{arg}` for `precheck`\n\n{USAGE}"
                    ));
                }
            }
            let statement_path = statement_path
                .ok_or_else(|| "missing required `--statement <Statement.lean>`".to_string())?;
            let proof_path =
                proof_path.ok_or_else(|| "missing required `--proof <Proof.lean>`".to_string())?;
            Ok(CliCommand::Precheck {
                statement_path,
                proof_path,
                policy_version,
            })
        }
        "inspect-export" => {
            let mut export_path: Option<PathBuf> = None;
            let mut policy_version = DEFAULT_POLICY_VERSION;
            let mut disproof = false;
            let mut i = 0usize;
            while i < rest.len() {
                let arg = rest[i].as_str();
                if arg == "--export" || arg.starts_with("--export=") {
                    export_path = Some(PathBuf::from(take_flag_value(rest, &mut i, "--export")?));
                } else if arg == "--policy" || arg.starts_with("--policy=") {
                    let raw = take_flag_value(rest, &mut i, "--policy")?;
                    policy_version = parse_policy_version(&raw)?;
                } else if arg == "--disproof" {
                    disproof = true;
                    i += 1;
                } else {
                    return Err(format!(
                        "unexpected argument `{arg}` for `inspect-export`\n\n{USAGE}"
                    ));
                }
            }
            let export_path = export_path
                .ok_or_else(|| "missing required `--export <export.ndjson>`".to_string())?;
            Ok(CliCommand::InspectExport {
                export_path,
                policy_version,
                disproof,
            })
        }
        "verify-export" => {
            let mut export_path: Option<PathBuf> = None;
            let mut policy_version = DEFAULT_POLICY_VERSION;
            let mut disproof = false;
            let mut challenge_path: Option<PathBuf> = None;
            let mut nanoda_bin: Option<PathBuf> = None;
            let mut con_leche_bin: Option<PathBuf> = None;
            let mut con_ron_bin: Option<PathBuf> = None;
            let mut inspect_only = false;
            let mut allow_uncompared_nanoda = false;
            let mut i = 0usize;
            while i < rest.len() {
                let arg = rest[i].as_str();
                if arg == "--export" || arg.starts_with("--export=") {
                    export_path = Some(PathBuf::from(take_flag_value(rest, &mut i, "--export")?));
                } else if arg == "--policy" || arg.starts_with("--policy=") {
                    let raw = take_flag_value(rest, &mut i, "--policy")?;
                    policy_version = parse_policy_version(&raw)?;
                } else if arg == "--disproof" {
                    disproof = true;
                    i += 1;
                } else if arg == "--challenge" || arg.starts_with("--challenge=") {
                    challenge_path =
                        Some(PathBuf::from(take_flag_value(rest, &mut i, "--challenge")?));
                } else if arg == "--nanoda" || arg.starts_with("--nanoda=") {
                    nanoda_bin = Some(PathBuf::from(take_flag_value(rest, &mut i, "--nanoda")?));
                } else if arg == "--con-leche" || arg.starts_with("--con-leche=") {
                    con_leche_bin =
                        Some(PathBuf::from(take_flag_value(rest, &mut i, "--con-leche")?));
                } else if arg == "--con-ron" || arg.starts_with("--con-ron=") {
                    con_ron_bin = Some(PathBuf::from(take_flag_value(rest, &mut i, "--con-ron")?));
                } else if arg == "--inspect-only" {
                    inspect_only = true;
                    i += 1;
                } else if arg == "--allow-uncompared-nanoda" {
                    allow_uncompared_nanoda = true;
                    i += 1;
                } else {
                    return Err(format!(
                        "unexpected argument `{arg}` for `verify-export`\n\n{USAGE}"
                    ));
                }
            }
            let export_path = export_path
                .ok_or_else(|| "missing required `--export <export.ndjson>`".to_string())?;
            if inspect_only
                && (nanoda_bin.is_some() || con_leche_bin.is_some() || con_ron_bin.is_some())
            {
                return Err(
                    "`--inspect-only` cannot be combined with `--nanoda`, `--con-leche`, or `--con-ron`"
                        .to_string(),
                );
            }
            Ok(CliCommand::VerifyExport {
                export_path,
                policy_version,
                disproof,
                challenge_path,
                nanoda_bin,
                con_leche_bin,
                con_ron_bin,
                inspect_only,
                allow_uncompared_nanoda,
            })
        }
        "spec-wall" => parse_spec_wall_args(rest),
        "mutate-spec" => parse_mutate_spec_args(rest),
        other => Err(format!("unknown subcommand `{other}`\n\n{USAGE}")),
    }
}

fn parse_spec_wall_args(rest: &[String]) -> Result<CliCommand, String> {
    let mut statement_path: Option<PathBuf> = None;
    let mut witness_path: Option<PathBuf> = None;
    let mut comparator_path: Option<PathBuf> = None;
    let mut json = false;
    let mut i = 0usize;
    while i < rest.len() {
        let arg = rest[i].as_str();
        if arg == "--statement" || arg.starts_with("--statement=") {
            statement_path = Some(PathBuf::from(take_flag_value(rest, &mut i, "--statement")?));
        } else if arg == "--witness" || arg.starts_with("--witness=") {
            witness_path = Some(PathBuf::from(take_flag_value(rest, &mut i, "--witness")?));
        } else if arg == "--comparator" || arg.starts_with("--comparator=") {
            comparator_path = Some(PathBuf::from(take_flag_value(
                rest,
                &mut i,
                "--comparator",
            )?));
        } else if arg == "--json" {
            json = true;
            i += 1;
        } else {
            return Err(format!(
                "unexpected argument `{arg}` for `spec-wall`\n\n{USAGE}"
            ));
        }
    }
    let statement_path = statement_path
        .ok_or_else(|| "missing required `--statement <Statement.lean>`".to_string())?;
    Ok(CliCommand::SpecWall {
        statement_path,
        witness_path,
        comparator_path,
        json,
    })
}

fn parse_mutate_spec_args(rest: &[String]) -> Result<CliCommand, String> {
    let mut statement_path: Option<PathBuf> = None;
    let mut json = false;
    let mut i = 0usize;
    while i < rest.len() {
        let arg = rest[i].as_str();
        if arg == "--statement" || arg.starts_with("--statement=") {
            statement_path = Some(PathBuf::from(take_flag_value(rest, &mut i, "--statement")?));
        } else if arg == "--json" {
            json = true;
            i += 1;
        } else {
            return Err(format!(
                "unexpected argument `{arg}` for `mutate-spec`\n\n{USAGE}"
            ));
        }
    }
    let statement_path = statement_path
        .ok_or_else(|| "missing required `--statement <Statement.lean>`".to_string())?;
    Ok(CliCommand::MutateSpec {
        statement_path,
        json,
    })
}

fn json_bytes(val: &Value) -> Result<Vec<u8>, String> {
    let mut s =
        serde_json::to_string_pretty(val).map_err(|e| format!("failed to format JSON: {e}"))?;
    s.push('\n');
    Ok(s.into_bytes())
}

fn run_precheck(
    statement_path: &Path,
    proof_path: &Path,
    policy_version: u32,
) -> Result<CommandOutcome, String> {
    let policy = load_policy_fields(policy_version)?;
    let statement = std::fs::read_to_string(statement_path).map_err(|e| {
        format!(
            "failed to read statement file {}: {e}",
            statement_path.display()
        )
    })?;
    let proof = std::fs::read_to_string(proof_path)
        .map_err(|e| format!("failed to read proof file {}: {e}", proof_path.display()))?;

    let allows_disproof = statement_allows_disproof(&statement);
    let metrics = compute_proof_metrics(&proof);
    let req = CheckRequest {
        statement,
        proof,
        statement_def: policy.statement_def,
        entry_theorem: policy.entry_theorem,
        axiom_allowlist: policy.axiom_allowlist,
        max_build_secs: policy.max_build_secs,
        max_build_mem_mb: policy.max_build_mem_mb,
        mode: policy.mode,
        import_allowlist: policy.import_allowlist,
    };

    match precheck_two_stage(&req) {
        TwoStagePreCheck::Proceed(plan) => {
            let body = json!({
                "verdict": "proceed",
                "passed": true,
                "policy_version": policy.version,
                "mode": policy.mode,
                "allows_disproof": allows_disproof,
                "expected_disproof": plan.expected_disproof,
                "submission_line_delta": plan.submission_line_delta,
                "metrics": metrics,
            });
            Ok(CommandOutcome {
                passed: true,
                stdout_bytes: json_bytes(&body)?,
            })
        }
        TwoStagePreCheck::Fail { detail } => {
            let body = json!({
                "verdict": "fail",
                "passed": false,
                "policy_version": policy.version,
                "mode": policy.mode,
                "allows_disproof": allows_disproof,
                "detail": detail,
                "metrics": metrics,
            });
            Ok(CommandOutcome {
                passed: false,
                stdout_bytes: json_bytes(&body)?,
            })
        }
        TwoStagePreCheck::StatementRejected { detail } => {
            let body = json!({
                "verdict": "statement_rejected",
                "passed": false,
                "policy_version": policy.version,
                "mode": policy.mode,
                "allows_disproof": allows_disproof,
                "detail": detail,
                "metrics": metrics,
            });
            Ok(CommandOutcome {
                passed: false,
                stdout_bytes: json_bytes(&body)?,
            })
        }
    }
}

const ZSTD_MAGIC: [u8; 4] = [0x28, 0xB5, 0x2F, 0xFD];

fn is_zstd_file(path: &Path) -> Result<bool, String> {
    use std::io::Read;
    let mut file = File::open(path)
        .map_err(|e| format!("failed to open export file {}: {e}", path.display()))?;
    let mut magic = [0u8; 4];
    let n = file
        .read(&mut magic)
        .map_err(|e| format!("failed to read header of {}: {e}", path.display()))?;
    Ok(n == 4 && magic == ZSTD_MAGIC)
}

fn materialize_plain_ndjson(
    path: &Path,
    prefix: &str,
) -> Result<(PathBuf, Option<TempFileGuard>), String> {
    if !is_zstd_file(path)? {
        return Ok((path.to_path_buf(), None));
    }
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let out_path = std::env::temp_dir().join(format!(
        "lean-verify-local-{prefix}-{}-{seq}.ndjson",
        std::process::id()
    ));
    let out_file = File::create(&out_path).map_err(|e| {
        format!(
            "failed to create decompressed temp file {}: {e}",
            out_path.display()
        )
    })?;
    let output = Command::new("zstd")
        .args(["-dc", "--"])
        .arg(path)
        .stdout(std::process::Stdio::from(out_file))
        .output()
        .map_err(|e| {
            format!(
                "failed to spawn `zstd -dc` to decompress {}: {e} (install `zstd` or pass an uncompressed .ndjson file)",
                path.display()
            )
        })?;
    if !output.status.success() {
        let _ = std::fs::remove_file(&out_path);
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "zstd decompression failed for {}: {}",
            path.display(),
            stderr.trim()
        ));
    }
    Ok((out_path.clone(), Some(TempFileGuard { path: out_path })))
}

fn inspect_export_file(
    export_path: &Path,
    allowlist: &[String],
    disproof: bool,
) -> Result<ExportInspection, String> {
    if is_zstd_file(export_path)? {
        let mut child = Command::new("zstd")
            .args(["-dc", "--"])
            .arg(export_path)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .map_err(|e| {
                format!(
                    "failed to spawn `zstd -dc` for {}: {e} (install `zstd` or pass an uncompressed .ndjson file)",
                    export_path.display()
                )
            })?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "zstd stdout pipe unavailable".to_string())?;
        let result =
            inspect_lean4export_reader_with_polarity(BufReader::new(stdout), allowlist, disproof);
        let status = child
            .wait_with_output()
            .map_err(|e| format!("failed waiting for zstd decompression: {e}"))?;
        let inspection = result?;
        if !status.status.success() {
            let stderr = String::from_utf8_lossy(&status.stderr);
            return Err(format!(
                "zstd stream for {} ended with error: {}",
                export_path.display(),
                stderr.trim()
            ));
        }
        return Ok(inspection);
    }

    let file = File::open(export_path)
        .map_err(|e| format!("failed to open export file {}: {e}", export_path.display()))?;
    let reader = BufReader::new(file);
    inspect_lean4export_reader_with_polarity(reader, allowlist, disproof)
}

fn run_inspect_export(
    export_path: &Path,
    policy_version: u32,
    disproof: bool,
) -> Result<CommandOutcome, String> {
    let policy = load_policy_fields(policy_version)?;
    let allows_swarm_proofs = policy.import_allowlist.iter().any(|r| r == "SwarmProofs");
    let inspected = inspect_export_file(export_path, &policy.axiom_allowlist, disproof).and_then(
        |inspection| {
            if !allows_swarm_proofs {
                validate_used_swarm_proofs(&inspection.used_swarm_proofs, &[])?;
            }
            Ok(inspection)
        },
    );
    match inspected {
        Ok(inspection) => {
            let body = json!({
                "passed": true,
                "policy_version": policy.version,
                "expected_disproof": disproof,
                "guard_is_disproof": inspection.guard_is_disproof,
                "declaration_count": inspection.declaration_count,
                "has_guard_theorem": inspection.has_guard_theorem,
                "has_target_prop": inspection.has_target_prop,
                "axioms": inspection.axioms,
                "used_swarm_proofs": inspection.used_swarm_proofs,
            });
            Ok(CommandOutcome {
                passed: true,
                stdout_bytes: json_bytes(&body)?,
            })
        }
        Err(detail) => {
            let body = json!({
                "passed": false,
                "policy_version": policy.version,
                "expected_disproof": disproof,
                "detail": detail,
            });
            Ok(CommandOutcome {
                passed: false,
                stdout_bytes: json_bytes(&body)?,
            })
        }
    }
}

fn invoke_nanoda(
    nanoda_bin: &Path,
    export_path: &Path,
    allowlist: &[String],
) -> (Result<usize, String>, u64) {
    let start = Instant::now();
    let export_str = export_path.to_string_lossy().into_owned();
    let config = NanodaConfig::strict(export_str, allowlist);
    let cfg_guard = match TempFileGuard::write_json("nanoda", &config) {
        Ok(g) => g,
        Err(e) => return (Err(e), duration_ms(start)),
    };
    let output = match Command::new(nanoda_bin).arg(&cfg_guard.path).output() {
        Ok(out) => out,
        Err(e) => {
            return (
                Err(format!(
                    "failed to spawn nanoda binary {}: {e}",
                    nanoda_bin.display()
                )),
                duration_ms(start),
            );
        }
    };
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let combined = match (stdout.trim().is_empty(), stderr.trim().is_empty()) {
        (false, false) => format!("{stdout}\n{stderr}"),
        (false, true) => stdout.into_owned(),
        (true, false) => stderr.into_owned(),
        (true, true) => String::new(),
    };
    let run = LeanRun {
        timed_out: false,
        exit_ok: output.status.success(),
        output: combined,
    };
    (evaluate_nanoda_output(&run), duration_ms(start))
}

fn invoke_con_checker(
    checker_name: &str,
    checker_bin: &Path,
    export_path: &Path,
    challenge_path: &Path,
) -> KernelVerdictRecord {
    let start = Instant::now();
    let mut cmd = Command::new(checker_bin);
    cmd.arg("--compare").arg(challenge_path).arg(export_path);
    let verdict = match cmd.output() {
        Ok(output) => {
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            evaluate_con_checker_output(
                checker_name,
                output.status.code(),
                &stdout,
                &stderr,
                GUARD_THEOREM,
            )
        }
        Err(e) => ConCheckerVerdict::Error(format!(
            "failed to spawn {checker_name} binary {}: {e}",
            checker_bin.display()
        )),
    };
    KernelVerdictRecord {
        checker: checker_name.to_string(),
        verdict,
        duration_ms: duration_ms(start),
    }
}

fn duration_ms(start: Instant) -> u64 {
    u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX)
}

#[allow(clippy::too_many_arguments)]
fn run_verify_export(
    export_path: &Path,
    policy_version: u32,
    disproof: bool,
    challenge_path: Option<&Path>,
    nanoda_bin: Option<&Path>,
    con_leche_bin: Option<&Path>,
    con_ron_bin: Option<&Path>,
    inspect_only: bool,
    allow_uncompared_nanoda: bool,
) -> Result<CommandOutcome, String> {
    let policy = load_policy_fields(policy_version)?;
    let has_any_checker = nanoda_bin.is_some() || con_leche_bin.is_some() || con_ron_bin.is_some();
    let has_con_checker = con_leche_bin.is_some() || con_ron_bin.is_some();

    let reject_early = |detail: String| -> Result<CommandOutcome, String> {
        let body = json!({
            "passed": false,
            "policy_version": policy.version,
            "expected_disproof": disproof,
            "detail": detail,
            "kernel_verdicts": [],
        });
        Ok(CommandOutcome {
            passed: false,
            stdout_bytes: json_bytes(&body)?,
        })
    };

    // S05-P0-04: Never silently exit 0 with zero external kernel verifiers
    // unless the caller explicitly passes `--inspect-only`.
    if !has_any_checker && !inspect_only {
        return reject_early(
            "no external kernel verifier binary provided — failing closed (supply --challenge \
             with --con-leche / --con-ron, or pass --inspect-only for structural inspection only)"
                .to_string(),
        );
    }

    // S05-P0-04: `con-leche` / `con-ron` must ALWAYS run `--compare <challenge>`
    // so an untrusted export cannot forge `def SwarmVerifyTarget.statementProp := True`.
    if has_con_checker && challenge_path.is_none() {
        return reject_early(
            "--con-leche and --con-ron require --challenge <challenge.ndjson[.zst]> to verify \
             target statement equality — refusing uncompared export"
                .to_string(),
        );
    }

    // S05-P0-04: `nanoda_bin` checks internal kernel well-typedness only and never
    // compares against `--challenge`; refuse a nanoda-only invocation unless the
    // caller explicitly passes `--allow-uncompared-nanoda`.
    if nanoda_bin.is_some() && !has_con_checker && !allow_uncompared_nanoda {
        return reject_early(
            "nanoda_bin alone does not verify target statement equality against --challenge \
             (forged `SwarmVerifyTarget.statementProp := True` would pass) — supply --challenge \
             with --con-leche / --con-ron, or pass --allow-uncompared-nanoda only for locally \
             compiled trusted exports"
                .to_string(),
        );
    }

    let allows_swarm_proofs = policy.import_allowlist.iter().any(|r| r == "SwarmProofs");
    let inspection = match inspect_export_file(export_path, &policy.axiom_allowlist, disproof)
        .and_then(|ins| {
            if !allows_swarm_proofs {
                validate_used_swarm_proofs(&ins.used_swarm_proofs, &[])?;
            }
            Ok(ins)
        }) {
        Ok(ins) => ins,
        Err(detail) => return reject_early(detail),
    };

    let (plain_export_path, _export_temp_guard) = if has_any_checker {
        materialize_plain_ndjson(export_path, "export")?
    } else {
        (export_path.to_path_buf(), None)
    };
    let (plain_challenge_path, _challenge_temp_guard) = match (has_con_checker, challenge_path) {
        (true, Some(ch)) => {
            let (p, g) = materialize_plain_ndjson(ch, "challenge")?;
            (Some(p), g)
        }
        (_, Some(ch)) => (Some(ch.to_path_buf()), None),
        (_, None) => (None, None),
    };

    let mut checkers_invoked = 0usize;
    let mut checkers_accepted = 0usize;
    let mut compared_checkers_accepted = 0usize;
    let mut nanoda_accepted = false;
    let mut failures: Vec<String> = Vec::new();
    let mut nanoda_json = Value::Null;
    let mut kernel_verdicts: Vec<KernelVerdictRecord> = Vec::new();

    if let Some(nanoda) = nanoda_bin {
        checkers_invoked += 1;
        let (res, elapsed) = invoke_nanoda(nanoda, &plain_export_path, &policy.axiom_allowlist);
        match res {
            Ok(checked_declarations) => {
                checkers_accepted += 1;
                nanoda_accepted = true;
                nanoda_json = json!({
                    "passed": true,
                    "checked_declarations": checked_declarations,
                    "duration_ms": elapsed,
                });
            }
            Err(err) => {
                failures.push(err.clone());
                nanoda_json = json!({
                    "passed": false,
                    "detail": err,
                    "duration_ms": elapsed,
                });
            }
        }
    }

    if let Some(challenge) = plain_challenge_path.as_deref() {
        for (name, bin_opt) in [("con-leche", con_leche_bin), ("con-ron", con_ron_bin)] {
            if let Some(bin) = bin_opt {
                checkers_invoked += 1;
                let rec = invoke_con_checker(name, bin, &plain_export_path, challenge);
                match &rec.verdict {
                    ConCheckerVerdict::Accepted { .. } => {
                        checkers_accepted += 1;
                        compared_checkers_accepted += 1;
                    }
                    ConCheckerVerdict::Rejected(msg) | ConCheckerVerdict::Error(msg) => {
                        failures.push(msg.clone());
                    }
                    ConCheckerVerdict::Declined(_) => {}
                }
                kernel_verdicts.push(rec);
            }
        }
    }

    let passed = if checkers_invoked == 0 {
        inspect_only
    } else if !failures.is_empty() {
        false
    } else if compared_checkers_accepted > 0 {
        true
    } else {
        allow_uncompared_nanoda && nanoda_accepted
    };

    let detail = if passed {
        if checkers_invoked == 0 {
            format!(
                "lean4export inspection passed ({} declarations; --inspect-only, no external kernel verifier invoked)",
                inspection.declaration_count
            )
        } else if compared_checkers_accepted == 0 {
            format!(
                "verified by nanoda_bin only ({} declarations; --allow-uncompared-nanoda set — target statement equality against a challenge export was NOT verified)",
                inspection.declaration_count
            )
        } else {
            format!(
                "verified by {checkers_accepted}/{checkers_invoked} external kernel checker(s) ({compared_checkers_accepted} challenge-compared, {} declarations)",
                inspection.declaration_count
            )
        }
    } else if !failures.is_empty() {
        failures.join("; ")
    } else if nanoda_accepted && compared_checkers_accepted == 0 {
        "no --compare challenge checker accepted (all con-* checkers declined); refusing uncompared \
         nanoda-only pass without --allow-uncompared-nanoda"
            .to_string()
    } else {
        "all external kernel checkers declined — failing closed".to_string()
    };

    let body = json!({
        "passed": passed,
        "policy_version": policy.version,
        "expected_disproof": disproof,
        "guard_is_disproof": inspection.guard_is_disproof,
        "declaration_count": inspection.declaration_count,
        "axioms": inspection.axioms,
        "used_swarm_proofs": inspection.used_swarm_proofs,
        "inspect_only": inspect_only,
        "target_statement_compared": compared_checkers_accepted > 0,
        "nanoda": nanoda_json,
        "kernel_verdicts": kernel_verdicts,
        "detail": detail,
    });
    Ok(CommandOutcome {
        passed,
        stdout_bytes: json_bytes(&body)?,
    })
}

fn read_bounded_text_file(
    path: &Path,
    label: &str,
    hard_cap_bytes: usize,
) -> Result<String, String> {
    use std::io::Read as _;

    let file =
        File::open(path).map_err(|e| format!("failed to open {label} {}: {e}", path.display()))?;
    let mut buf = Vec::new();
    let limit = u64::try_from(hard_cap_bytes)
        .unwrap_or(u64::MAX)
        .saturating_add(1);
    file.take(limit)
        .read_to_end(&mut buf)
        .map_err(|e| format!("failed to read {label} {}: {e}", path.display()))?;
    if buf.len() > hard_cap_bytes {
        return Err(format!(
            "{label} {} exceeds hard I/O read cap ({hard_cap_bytes} bytes)",
            path.display()
        ));
    }
    String::from_utf8(buf)
        .map_err(|e| format!("{label} {} is not valid UTF-8: {e}", path.display()))
}

fn format_spec_wall_human(
    report: &lean_check::SpecWallReport,
    comparator_error: Option<&str>,
    comparator_passed: Option<bool>,
) -> Vec<u8> {
    let passed = report.passed && comparator_error.is_none();
    let mut out = format!(
        "SpecGuard: {} (errors={}, warnings={}, check4_probe={}, boundary_cert={})\n",
        if passed { "PASS" } else { "FAIL" },
        report.error_count,
        report.warning_count,
        report.has_check4_probe,
        report.has_boundary_cert,
    );
    for finding in &report.findings {
        let sev = match finding.severity {
            Severity::Error => "error",
            Severity::Warning => "warning",
        };
        if let Some(line) = finding.line {
            out.push_str(&format!(
                "  [{sev}] line {line} ({}): {}\n",
                finding.code, finding.message
            ));
        } else {
            out.push_str(&format!(
                "  [{sev}] ({}): {}\n",
                finding.code, finding.message
            ));
        }
    }
    if let Some(err) = comparator_error {
        out.push_str(&format!("  [error] (comparator_json): {err}\n"));
    } else if comparator_passed == Some(true) {
        out.push_str("  [ok] comparator.json validated (definition_names empty)\n");
    }
    out.into_bytes()
}

fn run_spec_wall(
    statement_path: &Path,
    witness_path: Option<&Path>,
    comparator_path: Option<&Path>,
    json: bool,
) -> Result<CommandOutcome, String> {
    let hard_cap = MAX_SPEC_SOURCE_BYTES.saturating_add(4096);
    let statement = read_bounded_text_file(statement_path, "statement file", hard_cap)?;
    let witness = match witness_path {
        Some(path) => Some(read_bounded_text_file(path, "witness file", hard_cap)?),
        None => None,
    };
    let report = audit_spec_wall(&statement, witness.as_deref());

    let (comparator_audit, comparator_error, comparator_passed) = match comparator_path {
        Some(path) => {
            let cmp_cap = MAX_COMPARATOR_JSON_BYTES.saturating_add(4096);
            let raw = read_bounded_text_file(path, "comparator file", cmp_cap)?;
            match validate_comparator_json(&raw) {
                Ok(audit) => (Some(audit), None, Some(true)),
                Err(err) => (None, Some(err.to_string()), Some(false)),
            }
        }
        None => (None, None, None),
    };

    let passed = report.passed && comparator_error.is_none();
    let stdout_bytes = if json {
        let body = json!({
            "passed": passed,
            "error_count": report.error_count,
            "warning_count": report.warning_count,
            "has_check4_probe": report.has_check4_probe,
            "has_boundary_cert": report.has_boundary_cert,
            "findings": report.findings,
            "comparator": comparator_audit,
            "comparator_error": comparator_error,
        });
        json_bytes(&body)?
    } else {
        format_spec_wall_human(&report, comparator_error.as_deref(), comparator_passed)
    };
    Ok(CommandOutcome {
        passed,
        stdout_bytes,
    })
}

fn run_mutate_spec(statement_path: &Path, json: bool) -> Result<CommandOutcome, String> {
    let hard_cap = MAX_SPEC_SOURCE_BYTES.saturating_add(4096);
    let statement = read_bounded_text_file(statement_path, "statement file", hard_cap)?;
    let mutants = generate_spec_mutations(&statement);
    let stdout_bytes = if json {
        let body = json!({
            "passed": true,
            "mutant_count": mutants.len(),
            "mutants": mutants,
        });
        json_bytes(&body)?
    } else {
        let mut out = format!("Generated {} spec mutant(s):\n", mutants.len());
        for m in &mutants {
            out.push_str(&format!(
                "--- {} [{}]: {} ---\n{}\n",
                m.id,
                m.mutation_kind,
                m.description,
                m.mutated_source.trim_end()
            ));
        }
        out.into_bytes()
    };
    Ok(CommandOutcome {
        passed: true,
        stdout_bytes,
    })
}

fn execute(cmd: CliCommand) -> Result<CommandOutcome, String> {
    match cmd {
        CliCommand::Help => Ok(CommandOutcome {
            passed: true,
            stdout_bytes: format!("{USAGE}\n").into_bytes(),
        }),
        CliCommand::Policy { version } => {
            let bytes = canonical_policy_json(version)
                .ok_or_else(|| format!("unknown policy version `{version}`"))?;
            Ok(CommandOutcome {
                passed: true,
                stdout_bytes: bytes.to_vec(),
            })
        }
        CliCommand::Precheck {
            statement_path,
            proof_path,
            policy_version,
        } => run_precheck(&statement_path, &proof_path, policy_version),
        CliCommand::InspectExport {
            export_path,
            policy_version,
            disproof,
        } => run_inspect_export(&export_path, policy_version, disproof),
        CliCommand::VerifyExport {
            export_path,
            policy_version,
            disproof,
            challenge_path,
            nanoda_bin,
            con_leche_bin,
            con_ron_bin,
            inspect_only,
            allow_uncompared_nanoda,
        } => run_verify_export(
            &export_path,
            policy_version,
            disproof,
            challenge_path.as_deref(),
            nanoda_bin.as_deref(),
            con_leche_bin.as_deref(),
            con_ron_bin.as_deref(),
            inspect_only,
            allow_uncompared_nanoda,
        ),
        CliCommand::SpecWall {
            statement_path,
            witness_path,
            comparator_path,
            json,
        } => run_spec_wall(
            &statement_path,
            witness_path.as_deref(),
            comparator_path.as_deref(),
            json,
        ),
        CliCommand::MutateSpec {
            statement_path,
            json,
        } => run_mutate_spec(&statement_path, json),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = match parse_args(&args) {
        Ok(c) => c,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::FAILURE;
        }
    };
    match execute(cmd) {
        Ok(outcome) => {
            if let Err(e) = std::io::stdout().write_all(&outcome.stdout_bytes) {
                eprintln!("error: failed writing stdout: {e}");
                return ExitCode::FAILURE;
            }
            if outcome.passed {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lean_check::{LEAN_POLICY_V5_JSON, LEAN_POLICY_V6_JSON};

    fn args(xs: &[&str]) -> Vec<String> {
        xs.iter().map(|s| (*s).to_string()).collect()
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "lean-verify-local-test-{tag}-{}-{seq}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("create temp test dir");
        dir
    }

    #[test]
    fn parse_args_handles_all_subcommands_and_errors() {
        assert_eq!(parse_args(&args(&["--help"])).unwrap(), CliCommand::Help);
        assert_eq!(
            parse_args(&args(&["policy", "5"])).unwrap(),
            CliCommand::Policy { version: 5 }
        );
        assert_eq!(
            parse_args(&args(&["policy", "6"])).unwrap(),
            CliCommand::Policy { version: 6 }
        );
        assert_eq!(
            parse_args(&args(&["policy", "7"])).unwrap(),
            CliCommand::Policy { version: 7 }
        );
        assert_eq!(
            parse_args(&args(&["policy", "8"])).unwrap(),
            CliCommand::Policy { version: 8 }
        );
        assert!(parse_args(&args(&["policy", "0"])).is_err());
        assert!(parse_args(&args(&["policy", "9"])).is_err());
        assert!(parse_args(&args(&["policy"])).is_err());

        assert_eq!(
            parse_args(&args(&[
                "precheck",
                "--statement",
                "S.lean",
                "--proof=P.lean",
                "--policy",
                "4",
            ]))
            .unwrap(),
            CliCommand::Precheck {
                statement_path: PathBuf::from("S.lean"),
                proof_path: PathBuf::from("P.lean"),
                policy_version: 4,
            }
        );
        assert_eq!(
            parse_args(&args(&[
                "precheck",
                "--statement",
                "S.lean",
                "--proof=P.lean",
                "--policy",
                "6",
            ]))
            .unwrap(),
            CliCommand::Precheck {
                statement_path: PathBuf::from("S.lean"),
                proof_path: PathBuf::from("P.lean"),
                policy_version: 6,
            }
        );
        assert_eq!(
            parse_args(&args(&[
                "precheck",
                "--statement",
                "S.lean",
                "--proof=P.lean",
                "--policy",
                "7",
            ]))
            .unwrap(),
            CliCommand::Precheck {
                statement_path: PathBuf::from("S.lean"),
                proof_path: PathBuf::from("P.lean"),
                policy_version: 7,
            }
        );
        assert!(parse_args(&args(&["precheck", "--statement", "S.lean"])).is_err());

        assert_eq!(
            parse_args(&args(&[
                "inspect-export",
                "--export=out.ndjson",
                "--policy=3",
                "--disproof",
            ]))
            .unwrap(),
            CliCommand::InspectExport {
                export_path: PathBuf::from("out.ndjson"),
                policy_version: 3,
                disproof: true,
            }
        );

        assert_eq!(
            parse_args(&args(&[
                "verify-export",
                "--export",
                "out.ndjson",
                "--policy",
                "7",
                "--disproof",
                "--challenge",
                "chal.ndjson",
                "--nanoda",
                "/bin/nanoda",
                "--con-leche=/bin/con-leche",
                "--con-ron",
                "/bin/con-ron",
            ]))
            .unwrap(),
            CliCommand::VerifyExport {
                export_path: PathBuf::from("out.ndjson"),
                policy_version: 7,
                disproof: true,
                challenge_path: Some(PathBuf::from("chal.ndjson")),
                nanoda_bin: Some(PathBuf::from("/bin/nanoda")),
                con_leche_bin: Some(PathBuf::from("/bin/con-leche")),
                con_ron_bin: Some(PathBuf::from("/bin/con-ron")),
                inspect_only: false,
                allow_uncompared_nanoda: false,
            }
        );

        assert_eq!(
            parse_args(&args(&[
                "verify-export",
                "--export",
                "out.ndjson",
                "--inspect-only",
            ]))
            .unwrap(),
            CliCommand::VerifyExport {
                export_path: PathBuf::from("out.ndjson"),
                policy_version: DEFAULT_POLICY_VERSION,
                disproof: false,
                challenge_path: None,
                nanoda_bin: None,
                con_leche_bin: None,
                con_ron_bin: None,
                inspect_only: true,
                allow_uncompared_nanoda: false,
            }
        );

        assert_eq!(
            parse_args(&args(&[
                "verify-export",
                "--export",
                "out.ndjson",
                "--nanoda",
                "/bin/nanoda",
                "--allow-uncompared-nanoda",
            ]))
            .unwrap(),
            CliCommand::VerifyExport {
                export_path: PathBuf::from("out.ndjson"),
                policy_version: DEFAULT_POLICY_VERSION,
                disproof: false,
                challenge_path: None,
                nanoda_bin: Some(PathBuf::from("/bin/nanoda")),
                con_leche_bin: None,
                con_ron_bin: None,
                inspect_only: false,
                allow_uncompared_nanoda: true,
            }
        );

        assert!(parse_args(&args(&[
            "verify-export",
            "--export",
            "out.ndjson",
            "--inspect-only",
            "--nanoda",
            "/bin/nanoda",
        ]))
        .is_err());

        assert!(parse_args(&args(&[])).is_err());
        assert!(parse_args(&args(&["bogus"])).is_err());
    }

    #[test]
    fn execute_policy_prints_exact_canonical_bytes() {
        let out = execute(CliCommand::Policy { version: 5 }).unwrap();
        assert!(out.passed);
        assert_eq!(out.stdout_bytes, LEAN_POLICY_V5_JSON);
        let parsed: Value = serde_json::from_slice(&out.stdout_bytes).unwrap();
        assert_eq!(parsed["version"], 5);
        assert_eq!(parsed["mode"], "export-kernel");

        let out_v6 = execute(CliCommand::Policy { version: 6 }).unwrap();
        assert!(out_v6.passed);
        assert_eq!(out_v6.stdout_bytes, LEAN_POLICY_V6_JSON);
        let parsed_v6: Value = serde_json::from_slice(&out_v6.stdout_bytes).unwrap();
        assert_eq!(parsed_v6["version"], 6);
        assert_eq!(parsed_v6["mode"], "export-kernel");
        assert_eq!(parsed_v6["toolchain"], "leanprover/lean4:v4.35.0");
        assert_eq!(
            parsed_v6["mathlib_rev"],
            "56a005855ea17e0b0958f73ec801ae140b0a1679"
        );
        assert_eq!(parsed_v6["max_source_archive_bytes"], 2_147_483_648u64);

        let out_v7 = execute(CliCommand::Policy { version: 7 }).unwrap();
        assert!(out_v7.passed);
        assert_eq!(out_v7.stdout_bytes, lean_check::LEAN_POLICY_V7_JSON);
        let parsed_v7: Value = serde_json::from_slice(&out_v7.stdout_bytes).unwrap();
        assert_eq!(parsed_v7["version"], 7);
        assert_eq!(parsed_v7["mode"], "export-kernel");
        assert_eq!(parsed_v7["toolchain"], "leanprover/lean4:v4.36.0");
        assert_eq!(parsed_v7["import_allowlist"], json!(["Aeneas", "Mathlib"]));

        let out_v8 = execute(CliCommand::Policy { version: 8 }).unwrap();
        assert!(out_v8.passed);
        assert_eq!(out_v8.stdout_bytes, lean_check::LEAN_POLICY_V8_JSON);
        let parsed_v8: Value = serde_json::from_slice(&out_v8.stdout_bytes).unwrap();
        assert_eq!(parsed_v8["version"], 8);
        assert_eq!(parsed_v8["mode"], "export-kernel");
        assert_eq!(parsed_v8["toolchain"], "leanprover/lean4:v4.31.0");
        assert_eq!(
            parsed_v8["mathlib_rev"],
            "fabf563a7c95a166b8d7b6efca11c8b4dc9d911f"
        );
        assert_eq!(
            parsed_v8["verity_rev"],
            "7265baa246a33adfb69164ed9c57c5ada9b369e2"
        );
        assert_eq!(parsed_v8["solc_version"], "0.8.30+commit.73712a01");
        assert_eq!(
            parsed_v8["import_allowlist"],
            json!([
                "Verity",
                "Compiler.CompilationModel",
                "Compiler.SolidityImport.EntryPointInvariants",
                "Compiler.SolidityImport.Transactions",
                "Compiler.SolidityImport.Access",
                "Compiler.SolidityImport.Coverage",
                "Compiler.SolidityImport.Report",
                "Mathlib"
            ])
        );
    }

    #[test]
    fn execute_precheck_passes_valid_and_rejects_sorry_and_bad_imports() {
        let dir = temp_dir("precheck");
        let stmt = dir.join("Statement.lean");
        let good_proof = dir.join("GoodProof.lean");
        let bad_proof = dir.join("BadProof.lean");
        let import_proof = dir.join("ImportProof.lean");

        std::fs::write(&stmt, "def statementProp : Prop := 1 + 1 = 2\n").unwrap();
        std::fs::write(&good_proof, "theorem proof : statementProp := rfl\n").unwrap();
        std::fs::write(&bad_proof, "theorem proof : statementProp := sorry\n").unwrap();
        std::fs::write(
            &import_proof,
            "import Mathlib\ntheorem proof : statementProp := rfl\n",
        )
        .unwrap();

        let ok = execute(CliCommand::Precheck {
            statement_path: stmt.clone(),
            proof_path: good_proof,
            policy_version: 1,
        })
        .unwrap();
        assert!(ok.passed);
        let ok_json: Value = serde_json::from_slice(&ok.stdout_bytes).unwrap();
        assert_eq!(ok_json["verdict"], "proceed");
        assert_eq!(ok_json["expected_disproof"], false);

        let fail_sorry = execute(CliCommand::Precheck {
            statement_path: stmt.clone(),
            proof_path: bad_proof,
            policy_version: 1,
        })
        .unwrap();
        assert!(!fail_sorry.passed);
        let fail_json: Value = serde_json::from_slice(&fail_sorry.stdout_bytes).unwrap();
        assert_eq!(fail_json["verdict"], "fail");
        assert!(fail_json["detail"].as_str().unwrap().contains("sorry"));

        // Policy v1 rejects Mathlib imports, while policy v4 and v6 allow them.
        let fail_v1_import = execute(CliCommand::Precheck {
            statement_path: stmt.clone(),
            proof_path: import_proof.clone(),
            policy_version: 1,
        })
        .unwrap();
        assert!(!fail_v1_import.passed);

        let ok_v4_import = execute(CliCommand::Precheck {
            statement_path: stmt.clone(),
            proof_path: import_proof.clone(),
            policy_version: 4,
        })
        .unwrap();
        assert!(ok_v4_import.passed);

        let ok_v6_import = execute(CliCommand::Precheck {
            statement_path: stmt,
            proof_path: import_proof,
            policy_version: 6,
        })
        .unwrap();
        assert!(ok_v6_import.passed);

        // Bidirectional disproof passes when statement opts in.
        let bidir_stmt = dir.join("BidirStatement.lean");
        let disproof = dir.join("Disproof.lean");
        std::fs::write(
            &bidir_stmt,
            "-- swarm:polarity=bidirectional\ndef statementProp : Prop := False\n",
        )
        .unwrap();
        std::fs::write(
            &disproof,
            "theorem disproof : ¬ statementProp := fun h => h\n",
        )
        .unwrap();
        let ok_disproof = execute(CliCommand::Precheck {
            statement_path: bidir_stmt,
            proof_path: disproof,
            policy_version: 4,
        })
        .unwrap();
        assert!(ok_disproof.passed);
        let disproof_json: Value = serde_json::from_slice(&ok_disproof.stdout_bytes).unwrap();
        assert_eq!(disproof_json["allows_disproof"], true);
        assert_eq!(disproof_json["expected_disproof"], true);

        let _ = std::fs::remove_dir_all(&dir);
    }

    const VALID_POSITIVE_EXPORT: &str = r#"{"meta":{"format":{"version":"3.1.0"}}}
{"in":1,"str":{"pre":0,"str":"SwarmVerifyTarget"}}
{"in":2,"str":{"pre":1,"str":"statementProp"}}
{"in":3,"str":{"pre":0,"str":"swarm_verify_guard"}}
{"ie":0,"sort":0}
{"ie":1,"const":{"name":2,"us":[]}}
{"def":{"name":2,"levelParams":[],"type":0,"value":0,"hints":{"regular":1},"safety":"safe"}}
{"thm":{"name":3,"levelParams":[],"type":1,"value":0}}
"#;

    #[test]
    fn execute_inspect_export_validates_polarity_and_axioms() {
        let dir = temp_dir("inspect");
        let export_path = dir.join("export.ndjson");
        std::fs::write(&export_path, VALID_POSITIVE_EXPORT).unwrap();

        let ok = execute(CliCommand::InspectExport {
            export_path: export_path.clone(),
            policy_version: 5,
            disproof: false,
        })
        .unwrap();
        assert!(ok.passed);
        let ok_json: Value = serde_json::from_slice(&ok.stdout_bytes).unwrap();
        assert_eq!(ok_json["declaration_count"], 2);
        assert_eq!(ok_json["guard_is_disproof"], false);

        let mismatch = execute(CliCommand::InspectExport {
            export_path,
            policy_version: 5,
            disproof: true,
        })
        .unwrap();
        assert!(!mismatch.passed);
        let mismatch_json: Value = serde_json::from_slice(&mismatch.stdout_bytes).unwrap();
        assert!(mismatch_json["detail"]
            .as_str()
            .unwrap()
            .contains("polarity mismatch"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn execute_verify_export_invokes_kernel_binaries_and_enforces_fail_closed() {
        use std::os::unix::fs::PermissionsExt;

        let dir = temp_dir("verify");
        let export_path = dir.join("export.ndjson");
        let challenge_path = dir.join("challenge.ndjson");
        std::fs::write(&export_path, VALID_POSITIVE_EXPORT).unwrap();
        std::fs::write(&challenge_path, VALID_POSITIVE_EXPORT).unwrap();

        let write_script = |name: &str, body: &str| -> PathBuf {
            let p = dir.join(name);
            std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
            let mut perms = std::fs::metadata(&p).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&p, perms).unwrap();
            p
        };

        let nanoda_ok = write_script("nanoda-ok", "echo 'Checked 2 declarations with no errors'");
        let nanoda_fail = write_script("nanoda-fail", "echo 'type error' >&2; exit 1");
        let con_leche_ok = write_script(
            "con-leche-ok",
            "[ \"$1\" = \"--compare\" ] || { echo 'missing --compare' >&2; exit 1; }\n\
             echo 'con-leche: accepted 2 declarations, 1 axioms justified by the solution'\n\
             echo 'con-leche: theorem swarm_verify_guard justified by the solution'",
        );
        let con_ron_declined = write_script(
            "con-ron-declined",
            "[ \"$1\" = \"--compare\" ] || { echo 'missing --compare' >&2; exit 1; }\n\
             echo 'con-ron: declined: handle table limit' >&2; exit 2",
        );

        // 0a. Zero kernel checkers without `--inspect-only` MUST fail closed (S05-P0-04).
        let zero_checkers_fail = execute(CliCommand::VerifyExport {
            export_path: export_path.clone(),
            policy_version: 5,
            disproof: false,
            challenge_path: None,
            nanoda_bin: None,
            con_leche_bin: None,
            con_ron_bin: None,
            inspect_only: false,
            allow_uncompared_nanoda: false,
        })
        .unwrap();
        assert!(!zero_checkers_fail.passed);
        let zero_json: Value = serde_json::from_slice(&zero_checkers_fail.stdout_bytes).unwrap();
        assert!(zero_json["detail"]
            .as_str()
            .unwrap()
            .contains("--inspect-only"));

        // 0b. Explicit `--inspect-only` succeeds on valid export with explicit flag in JSON.
        let inspect_only_ok = execute(CliCommand::VerifyExport {
            export_path: export_path.clone(),
            policy_version: 5,
            disproof: false,
            challenge_path: None,
            nanoda_bin: None,
            con_leche_bin: None,
            con_ron_bin: None,
            inspect_only: true,
            allow_uncompared_nanoda: false,
        })
        .unwrap();
        assert!(inspect_only_ok.passed);
        let inspect_json: Value = serde_json::from_slice(&inspect_only_ok.stdout_bytes).unwrap();
        assert_eq!(inspect_json["inspect_only"], true);
        assert_eq!(inspect_json["target_statement_compared"], false);

        // 0c. `--con-leche` without `--challenge` MUST fail closed (S05-P0-04).
        let con_no_challenge = execute(CliCommand::VerifyExport {
            export_path: export_path.clone(),
            policy_version: 5,
            disproof: false,
            challenge_path: None,
            nanoda_bin: None,
            con_leche_bin: Some(con_leche_ok.clone()),
            con_ron_bin: None,
            inspect_only: false,
            allow_uncompared_nanoda: false,
        })
        .unwrap();
        assert!(!con_no_challenge.passed);
        let con_no_chal_json: Value =
            serde_json::from_slice(&con_no_challenge.stdout_bytes).unwrap();
        assert!(con_no_chal_json["detail"]
            .as_str()
            .unwrap()
            .contains("--challenge"));

        // 0d. `--nanoda` alone (with or without `--challenge`, without `--allow-uncompared-nanoda`)
        //     MUST fail closed because nanoda never compares against Challenge.ndjson (S05-P0-04).
        for chal in [None, Some(challenge_path.clone())] {
            let nanoda_uncompared = execute(CliCommand::VerifyExport {
                export_path: export_path.clone(),
                policy_version: 5,
                disproof: false,
                challenge_path: chal,
                nanoda_bin: Some(nanoda_ok.clone()),
                con_leche_bin: None,
                con_ron_bin: None,
                inspect_only: false,
                allow_uncompared_nanoda: false,
            })
            .unwrap();
            assert!(!nanoda_uncompared.passed);
            let j: Value = serde_json::from_slice(&nanoda_uncompared.stdout_bytes).unwrap();
            assert!(j["detail"]
                .as_str()
                .unwrap()
                .contains("--allow-uncompared-nanoda"));
        }

        // 1. Both nanoda + con-leche with `--challenge` pass -> pass.
        let both_ok = execute(CliCommand::VerifyExport {
            export_path: export_path.clone(),
            policy_version: 5,
            disproof: false,
            challenge_path: Some(challenge_path.clone()),
            nanoda_bin: Some(nanoda_ok.clone()),
            con_leche_bin: Some(con_leche_ok.clone()),
            con_ron_bin: None,
            inspect_only: false,
            allow_uncompared_nanoda: false,
        })
        .unwrap();
        assert!(both_ok.passed);
        let both_json: Value = serde_json::from_slice(&both_ok.stdout_bytes).unwrap();
        assert_eq!(both_json["nanoda"]["checked_declarations"], 2);
        assert_eq!(both_json["kernel_verdicts"][0]["checker"], "con-leche");
        assert_eq!(both_json["target_statement_compared"], true);

        // 2. Failing nanoda rejects even if con-leche --compare accepts.
        let nanoda_rejected = execute(CliCommand::VerifyExport {
            export_path: export_path.clone(),
            policy_version: 5,
            disproof: false,
            challenge_path: Some(challenge_path.clone()),
            nanoda_bin: Some(nanoda_fail),
            con_leche_bin: Some(con_leche_ok),
            con_ron_bin: None,
            inspect_only: false,
            allow_uncompared_nanoda: false,
        })
        .unwrap();
        assert!(!nanoda_rejected.passed);

        // 3. Lone declined con-ron fails closed; declined con-ron + passing nanoda ALSO fails
        //    closed unless `--allow-uncompared-nanoda` is explicitly opted in (S05-P0-04).
        let lone_declined = execute(CliCommand::VerifyExport {
            export_path: export_path.clone(),
            policy_version: 5,
            disproof: false,
            challenge_path: Some(challenge_path.clone()),
            nanoda_bin: None,
            con_leche_bin: None,
            con_ron_bin: Some(con_ron_declined.clone()),
            inspect_only: false,
            allow_uncompared_nanoda: false,
        })
        .unwrap();
        assert!(!lone_declined.passed);

        let declined_plus_nanoda_fail = execute(CliCommand::VerifyExport {
            export_path: export_path.clone(),
            policy_version: 5,
            disproof: false,
            challenge_path: Some(challenge_path.clone()),
            nanoda_bin: Some(nanoda_ok.clone()),
            con_leche_bin: None,
            con_ron_bin: Some(con_ron_declined.clone()),
            inspect_only: false,
            allow_uncompared_nanoda: false,
        })
        .unwrap();
        assert!(!declined_plus_nanoda_fail.passed);
        let dec_json: Value =
            serde_json::from_slice(&declined_plus_nanoda_fail.stdout_bytes).unwrap();
        assert!(dec_json["detail"]
            .as_str()
            .unwrap()
            .contains("--allow-uncompared-nanoda"));

        let fallback_opt_in_ok = execute(CliCommand::VerifyExport {
            export_path,
            policy_version: 5,
            disproof: false,
            challenge_path: Some(challenge_path),
            nanoda_bin: Some(nanoda_ok),
            con_leche_bin: None,
            con_ron_bin: Some(con_ron_declined),
            inspect_only: false,
            allow_uncompared_nanoda: true,
        })
        .unwrap();
        assert!(fallback_opt_in_ok.passed);
        let opt_in_json: Value = serde_json::from_slice(&fallback_opt_in_ok.stdout_bytes).unwrap();
        assert_eq!(opt_in_json["target_statement_compared"], false);
        assert!(opt_in_json["detail"]
            .as_str()
            .unwrap()
            .contains("NOT verified"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_args_handles_spec_wall_and_mutate_spec() {
        assert_eq!(
            parse_args(&args(&[
                "spec-wall",
                "--statement",
                "Stmt.lean",
                "--witness=SpecTest.lean",
                "--comparator",
                "comparator.json",
                "--json",
            ]))
            .unwrap(),
            CliCommand::SpecWall {
                statement_path: PathBuf::from("Stmt.lean"),
                witness_path: Some(PathBuf::from("SpecTest.lean")),
                comparator_path: Some(PathBuf::from("comparator.json")),
                json: true,
            }
        );
        assert_eq!(
            parse_args(&args(&["spec-wall", "--statement=Stmt.lean"])).unwrap(),
            CliCommand::SpecWall {
                statement_path: PathBuf::from("Stmt.lean"),
                witness_path: None,
                comparator_path: None,
                json: false,
            }
        );
        assert!(parse_args(&args(&["spec-wall", "--json"])).is_err());
        assert!(parse_args(&args(&["spec-wall", "--statement", "S.lean", "--bogus"])).is_err());

        assert_eq!(
            parse_args(&args(&[
                "mutate-spec",
                "--statement",
                "Stmt.lean",
                "--json"
            ]))
            .unwrap(),
            CliCommand::MutateSpec {
                statement_path: PathBuf::from("Stmt.lean"),
                json: true,
            }
        );
        assert_eq!(
            parse_args(&args(&["mutate-spec", "--statement=Stmt.lean"])).unwrap(),
            CliCommand::MutateSpec {
                statement_path: PathBuf::from("Stmt.lean"),
                json: false,
            }
        );
        assert!(parse_args(&args(&["mutate-spec"])).is_err());
        assert!(parse_args(&args(&["mutate-spec", "--statement", "S.lean", "--bad"])).is_err());
    }

    #[test]
    fn execute_spec_wall_and_mutate_spec_verify_pass_and_exploit_modes() {
        let dir = temp_dir("spec-wall");
        let clean_stmt = dir.join("CleanStmt.lean");
        let bad_stmt = dir.join("BadContDiff.lean");
        let clean_wit = dir.join("CleanWitness.lean");
        let bad_wit = dir.join("BadWitness.lean");
        let good_cmp = dir.join("good_comparator.json");
        let bad_cmp = dir.join("bad_comparator.json");

        std::fs::write(
            &clean_stmt,
            "import Mathlib.Data.Nat.Basic\ndef statementProp (n : ℕ) [NeZero n] : Prop := 0 < n\n",
        )
        .unwrap();
        std::fs::write(
            &bad_stmt,
            "import Mathlib.Analysis.Calculus.ContDiff.Basic\ndef statementProp (f : ℝ → ℝ) : Prop := ContDiff ℝ ⊤ f\n",
        )
        .unwrap();
        std::fs::write(
            &clean_wit,
            "def nonvac : NonVacuityCert statementProp := Nat.zero_lt_one\nexample : True := by fail_if_success (have _ : statementProp 1 := by simp); trivial\n",
        )
        .unwrap();
        std::fs::write(
            &bad_wit,
            "def w : NonVacuityCert statementProp := rfl\ndef b : BoundaryFailureCert (fun _ => True) := trivial\n",
        )
        .unwrap();
        std::fs::write(
            &good_cmp,
            r#"{"theorem_names":["swarm_verify_guard"],"definition_names":[],"permitted_axioms":["propext"]}"#,
        )
        .unwrap();
        std::fs::write(
            &bad_cmp,
            r#"{"theorem_names":["swarm_verify_guard"],"definition_names":["trivialAllModel"]}"#,
        )
        .unwrap();

        let ok_json_res = execute(CliCommand::SpecWall {
            statement_path: clean_stmt.clone(),
            witness_path: Some(clean_wit.clone()),
            comparator_path: Some(good_cmp.clone()),
            json: true,
        })
        .unwrap();
        assert!(ok_json_res.passed);
        let ok_json: Value = serde_json::from_slice(&ok_json_res.stdout_bytes).unwrap();
        assert_eq!(ok_json["passed"], true);
        assert_eq!(ok_json["has_check4_probe"], true);
        assert_eq!(ok_json["error_count"], 0);
        assert_eq!(
            ok_json["comparator"]["theorem_names"][0],
            "swarm_verify_guard"
        );

        let ok_human_res = execute(CliCommand::SpecWall {
            statement_path: clean_stmt.clone(),
            witness_path: Some(clean_wit.clone()),
            comparator_path: Some(good_cmp),
            json: false,
        })
        .unwrap();
        assert!(ok_human_res.passed);
        let ok_human = String::from_utf8(ok_human_res.stdout_bytes).unwrap();
        assert!(ok_human.contains("SpecGuard: PASS"));

        // ContDiff ℝ ⊤ fails
        let fail_top = execute(CliCommand::SpecWall {
            statement_path: bad_stmt,
            witness_path: None,
            comparator_path: None,
            json: true,
        })
        .unwrap();
        assert!(!fail_top.passed);
        let fail_top_json: Value = serde_json::from_slice(&fail_top.stdout_bytes).unwrap();
        assert_eq!(
            fail_top_json["findings"][0]["code"],
            "contdiff_analytic_top"
        );

        // Degenerate BoundaryFailureCert fails
        let fail_wit = execute(CliCommand::SpecWall {
            statement_path: clean_stmt.clone(),
            witness_path: Some(bad_wit),
            comparator_path: None,
            json: true,
        })
        .unwrap();
        assert!(!fail_wit.passed);
        let fail_wit_json: Value = serde_json::from_slice(&fail_wit.stdout_bytes).unwrap();
        assert_eq!(
            fail_wit_json["findings"][0]["code"],
            "degenerate_boundary_cert"
        );

        // Non-empty definition_names fails
        let fail_cmp = execute(CliCommand::SpecWall {
            statement_path: clean_stmt.clone(),
            witness_path: Some(clean_wit),
            comparator_path: Some(bad_cmp),
            json: true,
        })
        .unwrap();
        assert!(!fail_cmp.passed);
        let fail_cmp_json: Value = serde_json::from_slice(&fail_cmp.stdout_bytes).unwrap();
        assert!(fail_cmp_json["comparator_error"]
            .as_str()
            .unwrap()
            .contains("definition_names"));

        // mutate-spec emits JSON and human outputs
        let mut_json_res = execute(CliCommand::MutateSpec {
            statement_path: clean_stmt.clone(),
            json: true,
        })
        .unwrap();
        assert!(mut_json_res.passed);
        let mut_json: Value = serde_json::from_slice(&mut_json_res.stdout_bytes).unwrap();
        assert_eq!(mut_json["passed"], true);
        assert!(mut_json["mutant_count"].as_u64().unwrap() >= 3);

        let mut_human_res = execute(CliCommand::MutateSpec {
            statement_path: clean_stmt,
            json: false,
        })
        .unwrap();
        assert!(mut_human_res.passed);
        let mut_human = String::from_utf8(mut_human_res.stdout_bytes).unwrap();
        assert!(mut_human.contains("inject_true_conclusion"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
