use super::req;
use crate::*;

#[test]
fn check_request_envelope_flattens_wire_format_with_optional_stage_b_timeout() {
    let base = req(
        "def statementProp : Prop := True",
        "theorem proof : statementProp := trivial",
        CheckMode::SelfContained,
    );
    // Plain CheckRequest JSON (no stage_b_timeout_secs) deserializes as CheckRequestEnvelope with None:
    let raw_plain = serde_json::to_string(&base).expect("serialize CheckRequest");
    let parsed_plain: CheckRequestEnvelope =
        serde_json::from_str(&raw_plain).expect("deserialize plain CheckRequest into envelope");
    assert_eq!(parsed_plain.stage_b_timeout_secs, None);
    assert_eq!(parsed_plain.request.statement, base.statement);

    // Envelope with stage_b_timeout_secs serializes flat JSON and round-trips:
    let env = CheckRequestEnvelope {
        request: base,
        stage_b_timeout_secs: Some(60),
    };
    let val = serde_json::to_value(&env).expect("serialize envelope");
    assert_eq!(val["stage_b_timeout_secs"], serde_json::json!(60));
    assert_eq!(val["statement_def"], serde_json::json!("statementProp"));
    let roundtrip: CheckRequestEnvelope = serde_json::from_value(val).expect("roundtrip envelope");
    assert_eq!(roundtrip.stage_b_timeout_secs, Some(60));
}

#[test]
fn proof_compression_limits_enforce_lines_bytes_width_and_comment_fairness() {
    let stmt = "\
-- swarm:max_proof_lines=3
-- swarm:max_proof_bytes=200
def statementProp : Prop := ∀ n : Nat, n = n";
    let limits = parse_proof_limits(stmt).expect("valid compression directives");
    assert_eq!(limits.max_proof_lines, Some(3));
    assert_eq!(limits.max_proof_bytes, Some(200));
    // Auto-enforces 120-char line width to prevent single-line minification.
    assert_eq!(
        limits.max_line_width,
        Some(DEFAULT_COMPRESSION_MAX_LINE_WIDTH)
    );
    assert!(check_statement_source(stmt, 1).is_ok());

    // Helpful comments do NOT count against code_lines / code_bytes.
    let commented_proof = "\
-- Human-readable explanation line 1
/- Block comment
   spanning multiple lines -/
theorem proof : statementProp := by
  intro n
  rfl
";
    let metrics = compute_proof_metrics(commented_proof);
    assert_eq!(metrics.code_lines, 3);
    assert!(metrics.total_lines >= 6);
    assert!(check_proof_source(stmt, 1, commented_proof).is_ok());

    // 4 code lines -> rejected with exact excess message.
    let too_many_lines = "\
def helper (n : Nat) : Nat := n
theorem proof : statementProp := by
  intro n
  rfl
";
    let err = check_proof_source(stmt, 1, too_many_lines)
        .expect_err("4 code lines must exceed max_proof_lines=3");
    assert!(err.contains("4 code lines"), "unexpected err: {err}");
    assert!(err.contains("max allowed: 3"), "unexpected err: {err}");

    // Single-line semicolon stuffing (>120 chars) -> rejected by max_line_width.
    let minified = format!(
        "theorem proof : statementProp := by intro n; {}",
        "have h := rfl; ".repeat(10) + "rfl"
    );
    let width_err = check_proof_source(stmt, 1, &minified)
        .expect_err("minified single-line proof >120 chars must be rejected");
    assert!(
        width_err.contains("max line width: 120"),
        "unexpected width_err: {width_err}"
    );

    // Malformed directive in statement -> StatementRejected.
    let bad_stmt = "-- swarm:max_proof_lines=0\ndef statementProp : Prop := True";
    assert!(parse_proof_limits(bad_stmt).is_err());
    assert!(check_statement_source(bad_stmt, 1).is_err());
}

#[test]
fn phase2_and_3_wire_types_serde_roundtrip_and_backwards_compat() {
    // CheckMode serde round-trip including new variants:
    assert_eq!(
        serde_json::to_string(&CheckMode::LakeProject).unwrap(),
        "\"lake_project\""
    );
    assert_eq!(
        serde_json::to_string(&CheckMode::ExportKernel).unwrap(),
        "\"export_kernel\""
    );
    assert_eq!(
        serde_json::from_str::<CheckMode>("\"lake_project\"").unwrap(),
        CheckMode::LakeProject
    );
    assert_eq!(
        serde_json::from_str::<CheckMode>("\"export_kernel\"").unwrap(),
        CheckMode::ExportKernel
    );
    assert_eq!(
        serde_json::from_str::<CheckMode>("\"composable\"").unwrap(),
        CheckMode::Composable
    );

    // Policy v5 resolves to ExportKernel with composable allowlist:
    let (mode_v5, imports_v5) = policy_mode_and_imports(5).expect("policy 5 valid");
    assert_eq!(mode_v5, CheckMode::ExportKernel);
    assert!(imports_v5.contains(&"Mathlib".to_string()));
    assert!(imports_v5.contains(&"SwarmProofs".to_string()));

    // Policy v6 resolves to ExportKernel with Mathlib-only allowlist:
    let (mode_v6, imports_v6) = policy_mode_and_imports(6).expect("policy 6 valid");
    assert_eq!(mode_v6, CheckMode::ExportKernel);
    assert_eq!(imports_v6, vec!["Mathlib".to_string()]);

    // Policy v7 resolves to ExportKernel with Aeneas + Mathlib allowlist:
    let (mode_v7, imports_v7) = policy_mode_and_imports(7).expect("policy 7 valid");
    assert_eq!(mode_v7, CheckMode::ExportKernel);
    assert_eq!(
        imports_v7,
        vec!["Aeneas".to_string(), "Mathlib".to_string()]
    );

    // Policy v8 resolves to ExportKernel with Verity pure-model + Mathlib allowlist:
    let (mode_v8, imports_v8) = policy_mode_and_imports(8).expect("policy 8 valid");
    assert_eq!(mode_v8, CheckMode::ExportKernel);
    assert_eq!(
        imports_v8,
        vec![
            "Verity".to_string(),
            "Compiler.CompilationModel".to_string(),
            "Compiler.SolidityImport.EntryPointInvariants".to_string(),
            "Compiler.SolidityImport.Transactions".to_string(),
            "Compiler.SolidityImport.Access".to_string(),
            "Compiler.SolidityImport.Coverage".to_string(),
            "Compiler.SolidityImport.Report".to_string(),
            "Mathlib".to_string(),
        ]
    );
    assert!(policy_mode_and_imports(9).is_err());

    // JobSpec deserializes minimal JSON with sensible defaults:
    let minimal_json = serde_json::json!({
        "job_mode": "export_kernel",
        "statement_lean": "def statementProp : Prop := True",
        "policy_version": 5,
        "axiom_allowlist": ["propext", "Classical.choice", "Quot.sound"],
        "input_path": "/tmp/export.ndjson.zst",
        "expected_sha256": "deadbeef"
    });
    let spec: JobSpec = serde_json::from_value(minimal_json).expect("deserialize JobSpec");
    assert_eq!(spec.job_mode, JobMode::ExportKernel);
    assert_eq!(spec.statement_def, "statementProp");
    assert_eq!(spec.entry_theorem, "proof");
    assert!(!spec.expected_disproof);
    assert_eq!(spec.expected_sha256.as_deref(), Some("deadbeef"));
    assert!(spec.max_build_secs > 0);
    assert!(spec.max_uncompressed_bytes > 0);

    // JobResult round-trips cleanly:
    let res = JobResult::pass(
        vec!["propext".to_string()],
        42,
        vec![KernelVerdictRecord {
            checker: "con-leche".to_string(),
            verdict: ConCheckerVerdict::Accepted {
                declarations: 42,
                justified_count: 1,
            },
            duration_ms: 1200,
        }],
        1500,
        "dual-verified",
    );
    let raw = serde_json::to_string(&res).expect("serialize JobResult");
    let back: JobResult = serde_json::from_str(&raw).expect("deserialize JobResult");
    assert_eq!(back, res);
}
